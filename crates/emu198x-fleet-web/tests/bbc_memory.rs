//! A BBC BASIC program placed in memory, run and read back through `Fleet`,
//! as a lesson's check does it in the page.
//!
//! Needs the Model B's MOS and BASIC ROMs, from `EMU198X_BBC_ROM_DIR` or
//! `~/.emu198x/roms/acorn-bbc-micro/`. Skips without them.

use std::path::PathBuf;

use emu198x_fleet_web::Fleet;

/// `10 PRINT "IT RAN"` and `20 n%=1234`, as BASIC II stores them.
const PROGRAM: &[u8] = b"\r\x00\x0a\x0e \xf1 \"IT RAN\"\r\x00\x14\x0c n%=1234\r\xff";
/// Where a program starts on a Model B with no disc system.
const PAGE: u32 = 0x0E00;
/// BASIC II's workspace: LOMEM, VARTOP and TOP, low byte first.
const LOMEM: u32 = 0x00;
const VARTOP: u32 = 0x02;
const TOP: u32 = 0x12;
/// The MODE 7 screen.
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

fn step(fleet: &mut Fleet, frames: u32) {
    for _ in 0..frames {
        fleet.step().expect("step");
    }
}

fn screen(fleet: &Fleet) -> String {
    let bytes = fleet.read_memory(SCREEN, SCREEN_BYTES).expect("screen");
    bytes.iter().map(|b| char::from(b & 0x7F)).collect()
}

#[test]
fn a_program_placed_in_memory_runs_and_its_results_read_back() {
    let Some(dir) = rom_dir() else {
        emu198x_test_skip::skip!("BBC Micro MOS and BASIC ROMs not found");
    };
    let mut fleet = Fleet::new("acorn-bbc-micro", "acorn-bbc-micro-b").expect("variant");
    for (id, file) in [
        ("acorn-bbc-mos", "os.rom"),
        ("acorn-bbc-basic", "basic.rom"),
    ] {
        let bytes = std::fs::read(dir.join(file)).expect("ROM");
        fleet.firmware(id, &bytes).expect("firmware");
    }
    fleet.boot().expect("boot");
    step(&mut fleet, 150);
    assert!(screen(&fleet).contains("BBC Computer 32K"));
    assert!(!screen(&fleet).contains("IT RAN"));

    let top = u16::try_from(PAGE).expect("small") + u16::try_from(PROGRAM.len()).expect("small");
    fleet.write_memory(PAGE, PROGRAM).expect("program");
    for pointer in [LOMEM, VARTOP, TOP] {
        fleet
            .write_memory(pointer, &top.to_le_bytes())
            .expect("pointer");
    }
    for key in ["r", "u", "n", "enter"] {
        fleet.key(key, true).expect("key");
        step(&mut fleet, 3);
        fleet.key(key, false).expect("key");
        step(&mut fleet, 3);
    }
    step(&mut fleet, 50);

    assert!(screen(&fleet).contains("IT RAN"), "{}", screen(&fleet));
    // Variables starting with n hang off a pointer at &0400 + 2 * 'n'. An
    // entry is a link, the rest of the name, a zero, then the value.
    let head = fleet
        .read_memory(0x0400 + 2 * u32::from(b'n'), 2)
        .expect("pointer");
    let entry = u32::from(u16::from_le_bytes([head[0], head[1]]));
    assert_eq!(
        fleet.read_memory(entry + 2, 6).expect("entry"),
        [b'%', 0, 0xD2, 0x04, 0, 0]
    );
    // ROM reads as paged in, and a write leaves it alone.
    let mos = std::fs::read(dir.join("os.rom")).expect("ROM");
    fleet.write_memory(0xC000, &[!mos[0]]).expect("ignored");
    assert_eq!(fleet.read_memory(0xC000, 256).expect("MOS"), mos[..256]);
}
