//! Runs the stock TR-DOS SAVE on the Pentagon and Scorpion.
//!
//! The Pentagon's optional ROM resolves at `~/.emu198x/roms/pentagon-128/trdos.rom`.
//! Set `EMU198X_PENTAGON_TRDOS_ROM` to supply an alternate location.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

const CODE: usize = 0x8000;
const LENGTH: usize = 600;
/// Where the saved program leaves `$A5` when it runs.
const RAN: usize = 0x9000;

struct FixtureDir(PathBuf);

impl Drop for FixtureDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn press(steps: &mut Vec<Value>, keys: &[&str]) {
    steps.push(json!({"action":"press_keys","keys":keys,"hold_frames":4}));
    steps.push(json!({"action":"run_frames","frames":4}));
}

/// Types a TR-DOS command on a file of code: the keyword's key, the name in
/// quotes, `CODE`, then anything after it.
fn command(steps: &mut Vec<Value>, keyword: &str, name: &str, rest: &[&[&str]]) {
    press(steps, &[keyword]);
    press(steps, &["symbol", "p"]);
    for letter in name.to_lowercase().chars() {
        press(steps, &["caps", &letter.to_string()]);
    }
    press(steps, &["symbol", "p"]);
    press(steps, &["caps", "symbol"]);
    press(steps, &["i"]);
    for keys in rest {
        press(steps, keys);
    }
    press(steps, &["enter"]);
    steps.push(json!({"action":"run_frames","frames":500}));
    steps.push(json!({"action":"query","path":"screen.text.lines"}));
}

fn read_memory(steps: &mut Vec<Value>) {
    for (addr, len) in [(CODE, 256), (CODE + 256, 256), (CODE + 512, 88), (RAN, 1)] {
        steps.push(json!({"action":"memory_read","addr":addr,"len":len}));
    }
}

/// `LD A,$A5: LD ($9000),A: RET`, then a pattern no two sectors share.
fn program() -> Vec<u8> {
    let mut code = vec![0x3e, 0xa5, 0x32, 0x00, 0x90, 0xc9];
    code.extend((code.len()..LENGTH).map(|index| (index % 251) as u8 ^ (index >> 8) as u8));
    code
}

/// A disk with the program as MARKER, and as many zeros as ZEROES.
fn source_disk() -> Vec<u8> {
    let mut disk = vec![0; 655_360];
    disk[..16].copy_from_slice(b"MARKER  C\x00\x80\x58\x02\x03\x0f\x03");
    disk[16..32].copy_from_slice(b"ZEROES  C\x00\x80\x58\x02\x03\x02\x04");
    disk[0x8e1..0x8e8].copy_from_slice(&[5, 4, 0x16, 2, 0xbb, 0x09, 0x10]);
    disk[0x8ea..0x8f3].fill(b' ');
    disk[0x8f5..0x8fd].copy_from_slice(b"REPLAY  ");
    disk[63 * 256..][..LENGTH].copy_from_slice(&program());
    disk
}

/// Runs `steps` after TR-DOS has started, and returns the screens and the
/// memory reads.
fn replay(dir: &Path, model: &str, mount: Value, steps: &[Value]) -> (Vec<String>, Vec<Value>) {
    let mut script = vec![mount, json!({"action":"run_frames","frames":350})];
    if model == "scorpion_zs256" {
        for _ in 0..4 {
            press(&mut script, &["caps", "6"]);
        }
    }
    press(&mut script, &["enter"]);
    script.push(json!({"action":"run_frames","frames":460}));
    script.extend_from_slice(steps);
    let path = dir.join("trdos.json");
    fs::write(&path, serde_json::to_vec(&script).expect("encode")).expect("write replay");

    let mut command = Command::new(env!("CARGO_BIN_EXE_emu198x-spectrum"));
    command.args(["--machine", model]);
    if model == "pentagon_128"
        && let Ok(rom) = std::env::var("EMU198X_PENTAGON_TRDOS_ROM")
    {
        command.args(["--rom", &format!("pentagon-trdos-rom={rom}")]);
    }
    let output = command
        .arg("--script")
        .arg(&path)
        .output()
        .expect("run the stock TR-DOS replay");
    assert!(
        output.status.success(),
        "{model}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("script report");
    let observations = report["observations"].as_array().expect("observations");
    let of = |kind: &'static str| observations.iter().filter(move |o| o["kind"] == kind);
    (
        of("query")
            .map(|o| o["result"]["value"].to_string())
            .collect(),
        of("memory_read").map(|o| o["bytes"].clone()).collect(),
    )
}

fn mount(path: &Path, writable: bool) -> Value {
    json!({"action":"load_media","slot":"disk-a","kind":"disk","path":path,"writable":writable})
}

fn memory(code: &[u8], ran: u8) -> [Value; 4] {
    [
        json!(code[..256]),
        json!(code[256..512]),
        json!(code[512..]),
        json!([ran]),
    ]
}

fn saves_and_runs(model: &str) {
    let dir = FixtureDir(std::env::temp_dir().join(format!(
        "emu198x-spectrum-trdos-save-{}-{model}",
        std::process::id()
    )));
    fs::create_dir(&dir.0).expect("create fixture directory");
    let source = dir.0.join("source.trd");
    let export = dir.0.join("export.trd");
    let state = dir.0.join("saved.emu198x-state");
    let disk = source_disk();
    fs::write(&source, &disk).expect("write source disk");
    let length: [&[&str]; 9] = [
        &["3"],
        &["2"],
        &["7"],
        &["6"],
        &["8"],
        &["symbol", "n"],
        &["6"],
        &["0"],
        &["0"],
    ];

    // Load the program, save it under another name, wipe memory, and load the
    // copy. A state saved after the SAVE then brings the written disk back.
    let mut steps = Vec::new();
    command(&mut steps, "j", "MARKER", &[]);
    command(&mut steps, "s", "COPY", &length);
    steps.push(json!({"action":"save_snapshot","path":state}));
    steps.push(json!({"action":"load_media","slot":"disk-a","kind":"disk","path":source}));
    steps.push(json!({"action":"load_snapshot","path":state}));
    command(&mut steps, "j", "ZEROES", &[]);
    read_memory(&mut steps);
    command(&mut steps, "j", "COPY", &[]);
    read_memory(&mut steps);
    steps.push(json!({"action":"export_media","slot":"disk-a","format":"trd","path":export}));
    let (screens, reads) = replay(&dir.0, model, mount(&source, true), &steps);
    for screen in &screens {
        assert!(screen.contains("O.K."), "{model}: {screen}");
    }
    assert_eq!(reads[..4], memory(&[0; LENGTH], 0), "{model} wiped");
    assert_eq!(reads[4..], memory(&program(), 0), "{model} loaded the copy");
    assert_eq!(fs::read(&source).expect("source"), disk, "{model} source");

    // What TR-DOS wrote: the third entry, the free space, and three sectors.
    let written = fs::read(&export).expect("exported disk");
    assert_eq!(&written[32..48], b"COPY    C\x00\x80\x58\x02\x03\x05\x04");
    assert_eq!(
        written[0x8e1..0x8e8],
        [8, 4, 0x16, 3, 0xb8, 0x09, 0x10],
        "{model} free space"
    );
    assert_eq!(written[69 * 256..][..LENGTH], program(), "{model} payload");
    let changed: Vec<_> = (0..2560)
        .filter(|&sector| written[sector * 256..][..256] != disk[sector * 256..][..256])
        .collect();
    assert_eq!(changed, [0, 8, 69, 70, 71], "{model} sectors written");

    // The export runs in a fresh machine, and is protected there.
    let mut steps = Vec::new();
    read_memory(&mut steps);
    command(&mut steps, "r", "COPY", &[]);
    read_memory(&mut steps);
    let (_, reads) = replay(&dir.0, model, mount(&export, false), &steps);
    assert_eq!(reads[..4], memory(&[0; LENGTH], 0), "{model} fresh");
    assert_eq!(reads[4..], memory(&program(), 0xa5), "{model} ran the copy");

    let mut steps = Vec::new();
    command(&mut steps, "s", "AGAIN", &length);
    let (screens, _) = replay(&dir.0, model, mount(&export, false), &steps);
    assert!(screens[0].contains("Read Only"), "{model}: {}", screens[0]);
}

#[test]
#[ignore = "FIXTURE: needs real Pentagon BASIC and TR-DOS ROMs"]
fn stock_tr_dos_saves_a_file_on_the_pentagon() {
    saves_and_runs("pentagon_128");
}

#[test]
#[ignore = "FIXTURE: needs real Scorpion ROMs"]
fn stock_tr_dos_saves_a_file_on_the_scorpion() {
    saves_and_runs("scorpion_zs256");
}
