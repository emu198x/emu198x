//! `--zx-printer` and `--printer-output` reach the machine through `--script`
//! and `--mcp`, and what it prints reaches a PNG.
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("spectrum-printer-{name}-{}", std::process::id()));
        fs::create_dir(&path).expect("fixture directory");
        // DI; LD A,$80; OUT ($FB),A; JR to itself. It prints black rows for as
        // long as it runs.
        let mut rom = vec![0; 16384];
        rom[..7].copy_from_slice(&[0xF3, 0x3E, 0x80, 0xD3, 0xFB, 0x18, 0xFE]);
        fs::write(path.join("48.rom"), rom).expect("synthetic ROM");
        Self(path)
    }
    fn script(&self, steps: &Value) {
        fs::write(self.0.join("steps.json"), steps.to_string()).expect("script");
    }
    fn run(&self, flags: &[&str], input: &str) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_emu198x-spectrum"))
            .args(["--machine", "spectrum_issue3_48k", "--rom"])
            .arg(self.0.join("48.rom"))
            .args(flags)
            .current_dir(&self.0)
            .env("HOME", &self.0)
            .env_remove("EMU198X_SPECTRUM_ROM_DIR")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start Spectrum");
        let mut stdin = child.stdin.take().expect("stdin");
        // A program that refuses its flags doesn't read its input.
        let _ = stdin.write_all(input.as_bytes());
        drop(stdin);
        let deadline = Instant::now() + Duration::from_secs(60);
        while child.try_wait().expect("poll Spectrum").is_none() {
            if Instant::now() >= deadline {
                child.kill().expect("kill timed out Spectrum");
                let _ = child.wait();
                panic!("Spectrum exceeded 60 seconds");
            }
            thread::sleep(Duration::from_millis(10));
        }
        child.wait_with_output().expect("output")
    }
    fn png(&self, name: &str) -> Option<Vec<u8>> {
        fs::read(self.0.join(name)).ok()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The width and height in a PNG's header.
fn size(png: &[u8]) -> (u32, u32) {
    assert!(png.starts_with(b"\x89PNG"));
    let word = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().expect("four bytes"));
    (word(16), word(20))
}

fn errors(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Exports the printout part-way through a run.
fn run_and_export() -> Value {
    json!([
        {"action": "run_frames", "frames": 20},
        {"action": "export_media", "slot": "printer", "format": "png", "path": "part.png"},
        {"action": "run_frames", "frames": 20},
    ])
}

#[test]
fn a_script_keeps_the_printout_on_request_and_at_the_end() {
    let fixture = Fixture::new("script");
    fixture.script(&run_and_export());
    let output = fixture.run(
        &["--printer-output", "page.png", "--script", "steps.json"],
        "",
    );
    assert!(output.status.success(), "{}", errors(&output));
    let (width, part) = size(&fixture.png("part.png").expect("the export"));
    let (_, whole) = size(&fixture.png("page.png").expect("the printout"));
    assert_eq!(width, 256);
    assert!(part > 4 && whole > part, "{part} {whole}");
}

#[test]
fn without_the_flag_there_is_no_printer() {
    let fixture = Fixture::new("none");
    fixture.script(&run_and_export());
    let output = fixture.run(&["--script", "steps.json"], "");
    assert!(!output.status.success());
    assert_eq!(fixture.png("part.png"), None);
}

#[test]
fn it_never_replaces_a_file() {
    let fixture = Fixture::new("replace");
    fixture.script(&json!([{"action": "run_frames", "frames": 20}]));
    fs::write(fixture.0.join("page.png"), "keep me").expect("write");
    for mode in [&["--script", "steps.json"][..], &["--mcp"]] {
        let output = fixture.run(&[&["--printer-output", "page.png"], mode].concat(), "");
        assert!(!output.status.success());
        assert!(
            errors(&output).contains("exists already"),
            "{}",
            errors(&output)
        );
        assert_eq!(fixture.png("page.png").as_deref(), Some(&b"keep me"[..]));
    }
}

#[test]
fn a_script_that_prints_nothing_says_so() {
    let fixture = Fixture::new("blank");
    fixture.script(&json!([]));
    let output = fixture.run(
        &["--printer-output", "page.png", "--script", "steps.json"],
        "",
    );
    assert!(!output.status.success());
    let errors = errors(&output);
    assert!(errors.contains("nothing was printed"), "{errors}");
    assert_eq!(fixture.png("page.png"), None);
}

#[test]
fn an_mcp_session_keeps_the_printout() {
    let fixture = Fixture::new("mcp");
    let call = |id: usize, tool: &str, arguments: Value| {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
               "params": {"name": tool, "arguments": arguments}})
        .to_string()
    };
    let requests = [
        call(1, "run_frames", json!({"frames": 20})),
        call(
            2,
            "export_media",
            json!({"slot": "printer", "format": "png", "path": "part.png"}),
        ),
    ];
    let output = fixture.run(
        &["--mcp", "--printer-output", "page.png"],
        &(requests.join("\n") + "\n"),
    );
    assert!(output.status.success(), "{}", errors(&output));
    let part = fixture.png("part.png").expect("the export");
    assert_eq!(size(&part).0, 256);
    assert_eq!(fixture.png("page.png"), Some(part));
}

#[test]
fn a_machine_that_hosts_none_says_so() {
    let fixture = Fixture::new("refused");
    fixture.script(&json!([]));
    let output = fixture.run(
        &[
            "--machine",
            "timex_tc2048",
            "--zx-printer",
            "--script",
            "steps.json",
        ],
        "",
    );
    assert!(!output.status.success());
    let errors = errors(&output);
    assert!(errors.contains("--zx-printer: this machine"), "{errors}");
}
