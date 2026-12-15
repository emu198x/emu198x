//! `--autoload-run` starts the program in headless mode, not only in the window.
//!
//! ```text
//! cargo test --release -p emu198x-c64 --test script_autoload_run -- --ignored
//! ```
//!
//! Drives the built binary because the bug this covers lived there: the
//! headless runner parsed the flag, loaded the disk and never typed `RUN`. The
//! disk is made here, so the tests that boot need only the ROMs at
//! `~/.emu198x/roms/commodore-c64/`.

use std::fs;
use std::process::{Command, Output};

/// Byte offset of a sector in a 35-track D64.
fn sector(track: usize, sector: usize) -> usize {
    let before: usize = (1..track)
        .map(|t| match t {
            1..=17 => 21,
            18..=24 => 19,
            25..=30 => 18,
            _ => 17,
        })
        .sum();
    (before + sector) * 256
}

/// A disk whose one file is `10 POKE 49152,42`, padded to `blocks` sectors so
/// the load lasts long enough to type over.
fn disk_with_marker_program(blocks: usize) -> Vec<u8> {
    let mut program = vec![0x01, 0x08]; // load address $0801
    program.extend([0x10, 0x08, 10, 0, 0x97]); // next line, line 10, POKE
    program.extend(b" 49152,42\0");
    program.extend([0, 0]); // end of program
    program.resize(blocks * 254, 0);

    let mut disk = vec![0; 174_848];
    for (index, chunk) in program.chunks(254).enumerate() {
        let (track, sec) = (1 + index / 21, index % 21);
        let at = sector(track, sec);
        if index + 1 == blocks {
            disk[at + 1] = 255;
        } else {
            let next = index + 1;
            disk[at] = u8::try_from(1 + next / 21).expect("track fits");
            disk[at + 1] = u8::try_from(next % 21).expect("sector fits");
        }
        disk[at + 2..at + 2 + chunk.len()].copy_from_slice(chunk);
    }
    let bam = sector(18, 0);
    disk[bam..bam + 3].copy_from_slice(&[18, 1, 0x41]);
    disk[bam + 0x90..bam + 0xAB].fill(0xA0);
    let entry = sector(18, 1);
    disk[entry + 1] = 0xFF;
    disk[entry + 2..entry + 5].copy_from_slice(&[0x82, 1, 0]);
    disk[entry + 5..entry + 21].fill(0xA0);
    disk[entry + 5..entry + 11].copy_from_slice(b"MARKER");
    disk[entry + 30] = u8::try_from(blocks).expect("blocks fit");
    disk
}

fn run_headless(name: &str, flags: &[&str]) -> Output {
    let dir = std::env::temp_dir().join(format!("emu198x-c64-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    let disk = dir.join("marker.d64");
    let script = dir.join("script.json");
    fs::write(&disk, disk_with_marker_program(10)).expect("write disk");
    // Long enough to finish the load when nothing waits for it.
    fs::write(
        &script,
        r#"[{"action":"run_frames","frames":1500},
            {"action":"memory_read","addr":49152,"len":1}]"#,
    )
    .expect("write script");
    let output = Command::new(env!("CARGO_BIN_EXE_emu198x-c64"))
        .args(["--headless", "--model", "pal", "--disk"])
        .arg(&disk)
        .args(flags)
        .arg("--script")
        .arg(&script)
        .output()
        .expect("run the binary");
    fs::remove_dir_all(dir).expect("remove temp dir");
    output
}

fn stdout_of(output: &Output) -> String {
    assert!(
        output.status.success(),
        "script run failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
#[ignore = "FIXTURE: needs the C64 ROMs and the 1541 ROM — run with --ignored"]
fn autoload_run_starts_the_program_headlessly() {
    let stdout = stdout_of(&run_headless(
        "autoload-run",
        &["--autoload-disk", "--autoload-run"],
    ));
    assert!(stdout.contains("[42]"), "the program never ran: {stdout}");
}

#[test]
#[ignore = "FIXTURE: needs the C64 ROMs and the 1541 ROM — run with --ignored"]
fn autoload_disk_alone_loads_without_running() {
    let stdout = stdout_of(&run_headless("autoload-disk", &["--autoload-disk"]));
    assert!(!stdout.contains("[42]"), "the program ran: {stdout}");
}

#[test]
fn autoload_run_refuses_a_trace_it_would_miss() {
    let output = run_headless(
        "autoload-run-trace",
        &["--autoload-disk", "--autoload-run", "--trace-vic-colours"],
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--autoload-run cannot be combined"),
        "{stderr}"
    );
}

#[test]
fn autoload_run_needs_autoload_disk() {
    let output = run_headless("autoload-run-alone", &["--autoload-run"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--autoload-run requires --autoload-disk"),
        "{stderr}"
    );
}
