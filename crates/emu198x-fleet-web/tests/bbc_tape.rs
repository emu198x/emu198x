//! A BBC BASIC program saved to tape through `Fleet`, and loaded back by a
//! BBC that has just been switched on.
//!
//! Needs the Model B's MOS and BASIC ROMs, from `EMU198X_BBC_ROM_DIR` or
//! `~/.emu198x/roms/acorn-bbc-micro/`. Skips without them.

use std::path::{Path, PathBuf};

use emu198x_fleet_web::Fleet;

const SCREEN: u32 = 0x7C00;
const SCREEN_BYTES: u32 = 1000;

fn rom_dir() -> Option<PathBuf> {
    let dir = std::env::var("EMU198X_BBC_ROM_DIR")
        .map(PathBuf::from)
        .or_else(|_| {
            std::env::var("HOME")
                .map(|home| PathBuf::from(home).join(".emu198x/roms/acorn-bbc-micro"))
        })
        .ok()?;
    (dir.join("os.rom").exists() && dir.join("basic.rom").exists()).then_some(dir)
}

/// A Model B at its prompt, with `tape` in the recorder if there is one.
fn booted(dir: &Path, tape: Option<&[u8]>) -> Fleet {
    let mut fleet = Fleet::new("acorn-bbc-micro", "acorn-bbc-micro-b").expect("variant");
    for (id, file) in [
        ("acorn-bbc-mos", "os.rom"),
        ("acorn-bbc-basic", "basic.rom"),
    ] {
        let bytes = std::fs::read(dir.join(file)).expect("ROM");
        fleet.firmware(id, &bytes).expect("firmware");
    }
    if let Some(bytes) = tape {
        fleet.load("tape-1", bytes).expect("tape");
    }
    fleet.boot().expect("boot");
    wait_for(&mut fleet, "BASIC", 1, 200);
    step(&mut fleet, 10);
    fleet
}

fn step(fleet: &mut Fleet, frames: u32) {
    for _ in 0..frames {
        fleet.step().expect("step");
    }
}

fn screen(fleet: &Fleet) -> String {
    let bytes = fleet.read_memory(SCREEN, SCREEN_BYTES).expect("screen");
    bytes.iter().map(|b| char::from(b & 0x7F)).collect()
}

/// Steps until `text` is on the screen `count` times.
fn wait_for(fleet: &mut Fleet, text: &str, count: usize, max_frames: u32) {
    for _ in 0..max_frames {
        if screen(fleet).matches(text).count() >= count {
            return;
        }
        fleet.step().expect("step");
    }
    panic!("{text:?} not within {max_frames} frames: {}", screen(fleet));
}

/// Types a line of capitals, figures, spaces and quotation marks, then RETURN.
fn type_line(fleet: &mut Fleet, line: &str) {
    for ch in line.chars().chain(['\n']) {
        let key = match ch {
            '\n' => "enter".to_owned(),
            ' ' => "space".to_owned(),
            '"' => "2".to_owned(),
            '+' => "semicolon".to_owned(),
            other => other.to_lowercase().to_string(),
        };
        let shifted = matches!(ch, '"' | '+');
        for pressed in [true, false] {
            if shifted {
                fleet.key("shift", pressed).expect("key");
            }
            fleet.key(&key, pressed).expect("key");
            step(fleet, 3);
        }
    }
}

/// The program prints a word its listing doesn't hold, so seeing the word
/// proves the loaded program ran.
#[test]
fn a_saved_program_loads_in_a_bbc_just_switched_on() {
    let Some(dir) = rom_dir() else {
        emu198x_test_skip::skip!("BBC Micro MOS and BASIC ROMs not found");
    };
    let mut fleet = booted(&dir, None);
    type_line(&mut fleet, "10 PRINT \"ROUND\"+\"TRIP\"");
    assert!(fleet.export_media("tape-1").is_err(), "nothing saved yet");
    type_line(&mut fleet, "SAVE \"RT\"");
    wait_for(&mut fleet, "RECORD then RETURN", 1, 100);
    type_line(&mut fleet, "");
    step(&mut fleet, 300);
    assert!(fleet.export_media("tape-1").is_err(), "still saving");
    step(&mut fleet, 400);
    let saved = fleet.export_media("tape-1").expect("a recording");
    assert!(saved.starts_with(b"UEF File!\0"), "a UEF image");

    let mut fresh = booted(&dir, Some(&saved));
    type_line(&mut fresh, "CHAIN \"RT\"");
    wait_for(&mut fresh, "ROUNDTRIP", 1, 1_500);
}
