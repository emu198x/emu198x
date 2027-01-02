//! `--ulaplus` reaches the machine through `--script` and `--mcp`, and a
//! machine without the flag is as it was.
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
            std::env::temp_dir().join(format!("spectrum-ulaplus-{name}-{}", std::process::id()));
        fs::create_dir(&path).expect("fixture directory");
        // DI; JR to itself.
        let mut rom = vec![0; 16384];
        rom[..3].copy_from_slice(&[0xF3, 0x18, 0xFE]);
        fs::write(path.join("48.rom"), rom).expect("synthetic ROM");
        Self(path)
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
        stdin.write_all(input.as_bytes()).expect("input");
        drop(stdin);
        let deadline = Instant::now() + Duration::from_secs(15);
        while child.try_wait().expect("poll Spectrum").is_none() {
            if Instant::now() >= deadline {
                child.kill().expect("kill timed out Spectrum");
                let _ = child.wait();
                panic!("Spectrum exceeded 15 seconds");
            }
            thread::sleep(Duration::from_millis(10));
        }
        child.wait_with_output().expect("output")
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Turns the palette on, then makes the border's colour green.
const WRITES: [(u16, u8); 4] = [(0xBF3B, 0x40), (0xFF3B, 1), (0xBF3B, 8), (0xFF3B, 0xE0)];

#[test]
fn a_script_gets_one_only_with_the_flag() {
    let run = |name: &str, flags: &[&str]| {
        let fixture = Fixture::new(name);
        let mut steps: Vec<Value> = WRITES
            .iter()
            .map(|(port, value)| json!({"action":"port_write","port":port,"value":value}))
            .collect();
        steps.push(json!({"action":"port_read","port":0xFF3B}));
        steps.push(json!({"action":"run_frames","frames":3}));
        steps.push(json!({"action":"save_screenshot","path":"shot.png"}));
        let steps = serde_json::to_vec(&steps).expect("script");
        fs::write(fixture.0.join("steps.json"), steps).expect("script");
        let output = fixture.run(&[flags, &["--script", "steps.json"]].concat(), "");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: Value = serde_json::from_slice(&output.stdout).expect("report");
        let read = report["observations"]
            .as_array()
            .expect("observations")
            .iter()
            .find(|seen| seen["kind"] == "port_read")
            .expect("the port read")["value"]
            .clone();
        (read, fs::read(fixture.0.join("shot.png")).expect("shot"))
    };
    let (with, green) = run("with", &["--ulaplus"]);
    let (without, plain) = run("without", &[]);
    assert_eq!(with, json!(0xE0));
    assert_ne!(without, with);
    assert_ne!(green, plain, "the chosen colour reaches the screenshot");
}

#[test]
fn an_mcp_session_gets_one_only_with_the_flag() {
    for (name, flags, fitted) in [
        ("mcp-with", &["--mcp", "--ulaplus"][..], true),
        ("mcp-without", &["--mcp"][..], false),
    ] {
        let fixture = Fixture::new(name);
        let call = |id: usize, tool: &str, arguments: Value| {
            json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
                   "params":{"name":tool,"arguments":arguments}})
            .to_string()
        };
        let mut requests: Vec<String> = WRITES
            .iter()
            .enumerate()
            .map(|(id, (port, value))| call(id, "port_write", json!({"port":port,"value":value})))
            .collect();
        requests.push(call(4, "port_read", json!({"port":0xFF3B})));
        let output = fixture.run(flags, &(requests.join("\n") + "\n"));
        assert!(output.status.success());
        let replies: Vec<Value> = String::from_utf8(output.stdout)
            .expect("UTF-8")
            .lines()
            .map(|line| serde_json::from_str(line).expect("JSON"))
            .collect();
        let text = replies[4]["result"]["content"][0]["text"]
            .as_str()
            .expect("text");
        let read: Value = serde_json::from_str(text).expect("tool JSON");
        assert_eq!(read["value"] == json!(0xE0), fitted, "{name}: {read}");
    }
}

#[test]
fn a_machine_that_hosts_none_says_so() {
    let fixture = Fixture::new("refused");
    fs::write(fixture.0.join("steps.json"), "[]").expect("script");
    let output = fixture.run(
        &[
            "--machine",
            "timex_tc2048",
            "--ulaplus",
            "--script",
            "steps.json",
        ],
        "",
    );
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("--ulaplus: this machine"), "{error}");
}
