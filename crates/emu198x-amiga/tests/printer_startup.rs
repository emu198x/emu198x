//! `--printer-output` and `--printer-pages` reach the machine through `--script`
//! and `--mcp`, and what it prints reaches the files.

#[allow(dead_code)]
#[path = "../../common-commodore-amiga-ocs/tests/support/parallel_guest.rs"]
mod parallel_guest;

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use parallel_guest::{SENT, rom};
use serde_json::json;

/// Two pages, the second still in the printer at the end.
const TEXT: &[u8] = b"one\x0Ctwo";

struct Fixture(PathBuf);

impl Fixture {
    /// A folder with a ROM that prints `text`.
    fn new(name: &str, text: &[u8]) -> Self {
        let path =
            std::env::temp_dir().join(format!("amiga-printer-{name}-{}", std::process::id()));
        fs::create_dir(&path).expect("fixture directory");
        let mut rom = rom();
        let at = rom
            .windows(SENT.len())
            .position(|bytes| bytes == SENT)
            .expect("what the ROM sends");
        rom[at..][..SENT.len()].copy_from_slice(text);
        fs::write(path.join("kick.rom"), rom).expect("synthetic ROM");
        let script = json!([{"action": "run_frames", "frames": 3}]).to_string();
        fs::write(path.join("steps.json"), script).expect("script");
        Self(path)
    }

    fn run(&self, flags: &[&str], input: &str) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_emu198x-amiga"))
            .args(["--kickstart", "kick.rom"])
            .args(flags)
            .current_dir(&self.0)
            .env("HOME", &self.0)
            .env_remove("EMU198X_AMIGA_ROM_DIR")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start the Amiga");
        let mut stdin = child.stdin.take().expect("stdin");
        // A program that refuses its flags doesn't read its input.
        let _ = stdin.write_all(input.as_bytes());
        drop(stdin);
        let deadline = Instant::now() + Duration::from_secs(60);
        while child.try_wait().expect("poll the Amiga").is_none() {
            if Instant::now() >= deadline {
                child.kill().expect("kill the Amiga");
                let _ = child.wait();
                panic!("the Amiga exceeded 60 seconds");
            }
            thread::sleep(Duration::from_millis(10));
        }
        child.wait_with_output().expect("output")
    }

    fn script(&self, flags: &[&str]) -> Output {
        self.run(&[&["--script", "steps.json"], flags].concat(), "")
    }

    fn file(&self, name: &str) -> Option<Vec<u8>> {
        fs::read(self.0.join(name)).ok()
    }

    fn is_page(&self, name: &str) -> bool {
        self.file(name)
            .is_some_and(|file| file.starts_with(b"\x89PNG"))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn errors(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn a_script_saves_every_page_beside_the_bytes() {
    let fixture = Fixture::new("script", TEXT);
    let output = fixture.script(&["--printer-pages", "page.png", "--printer-output", "raw"]);
    assert!(output.status.success(), "{}", errors(&output));
    assert!(fixture.is_page("page.png") && fixture.is_page("page-2.png"));
    assert_ne!(fixture.file("page.png"), fixture.file("page-2.png"));
    assert_eq!(fixture.file("raw").as_deref(), Some(TEXT));
    assert!(errors(&output).contains("printer: saved page-2.png"));
    serde_json::from_slice::<serde_json::Value>(&output.stdout).expect("only the report");
}

#[test]
fn either_file_can_be_asked_for_alone() {
    let fixture = Fixture::new("alone", TEXT);
    let output = fixture.script(&["--printer-output", "raw"]);
    assert!(output.status.success(), "{}", errors(&output));
    assert_eq!(fixture.file("raw").as_deref(), Some(TEXT));
    assert!(!fixture.is_page("page.png"));
    let output = fixture.script(&["--printer-pages", "page.png"]);
    assert!(output.status.success(), "{}", errors(&output));
    assert!(fixture.is_page("page.png") && fixture.is_page("page-2.png"));
}

#[test]
fn an_mcp_session_saves_the_last_page_when_it_ends() {
    let fixture = Fixture::new("mcp", TEXT);
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "run_frames", "arguments": {"frames": 3}}});
    let output = fixture.run(
        &["--mcp", "--printer-pages", "page.png"],
        &format!("{call}\n"),
    );
    assert!(output.status.success(), "{}", errors(&output));
    assert!(fixture.is_page("page.png") && fixture.is_page("page-2.png"));
    let replies = String::from_utf8_lossy(&output.stdout);
    assert!(!replies.contains("saved"), "{replies}");
}

#[test]
fn it_never_replaces_a_file() {
    let fixture = Fixture::new("replace", TEXT);
    fs::write(fixture.0.join("page.png"), "keep me").expect("write");
    for mode in [&["--script", "steps.json"][..], &["--mcp"]] {
        let flags = ["--printer-pages", "page.png", "--printer-output", "raw"];
        let output = fixture.run(&[mode, &flags].concat(), "");
        assert!(!output.status.success());
        let errors = errors(&output);
        assert!(errors.contains("exists already"), "{errors}");
        assert_eq!(fixture.file("page.png").as_deref(), Some(&b"keep me"[..]));
        assert_eq!(fixture.file("raw"), None, "refused before it is made");
    }
}

#[test]
fn a_script_that_prints_nothing_says_so() {
    let fixture = Fixture::new("blank", &[0; 7]);
    let output = fixture.script(&["--printer-pages", "page.png"]);
    assert!(!output.status.success());
    let errors = errors(&output);
    assert!(errors.contains("nothing was printed"), "{errors}");
    assert_eq!(fixture.file("page.png"), None);
}
