//! Stopping and restarting the tape in the browser (#1794), through the same
//! `WebMachine` the page drives.
//!
//! The workflow is the one a magazine POKE asked for: load a game's BASIC
//! loader without running it, stop the tape, add a line, `RUN`, and play the
//! rest of the tape.
//!
//! ```text
//! cargo test -p emu198x-spectrum-web --test tape_transport -- --ignored
//! ```

use std::path::PathBuf;

use emu198x_runtime_sinclair_zx_spectrum::BlockSeek;
use emu198x_runtime_sinclair_zx_spectrum::{
    DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES, Model, SpectrumRuntimeKind, SpectrumSessionQueryProvider,
    tap_key, tap_symbol_combo,
};
use emu198x_shell::{FamilyRuntime, FirmwareImage, FirmwareSet, MediaKind, SessionDriver};
use emu198x_spectrum_web::{
    SpectrumWebMachine, autoload_tape, tape_rewind, tape_seek_block, tape_transport, tape_turbo,
};
use emu198x_web::WebMachine;
use format198x_sinclair_zx_spectrum_tap::{Header, HeaderKind, TapBlock, encode};

/// A header parameter of 32768 or more means "no auto-run" for a program, and
/// "no second parameter" for code.
const NO_AUTORUN: u16 = 32768;
const CODE_AT: u16 = 40000;
const CODE_BYTE: u8 = 42;

fn rom_path() -> PathBuf {
    std::env::var_os("EMU198X_SPECTRUM_48K_ROM").map_or_else(
        || {
            PathBuf::from(std::env::var_os("HOME").expect("HOME"))
                .join(".emu198x/roms/sinclair-zx-spectrum-48k/48.rom")
        },
        PathBuf::from,
    )
}

fn machine() -> SpectrumWebMachine {
    let rom = std::fs::read(rom_path()).expect("needs the 48K ROM");
    let mut firmware = FirmwareSet::new();
    firmware.push(FirmwareImage::new("sinclair-zx-spectrum-48k-rom", &rom));
    let runtime = SpectrumRuntimeKind::from_firmware(Model::SpectrumIssue3Ram48kPal, &firmware)
        .expect("the 48K builds from its ROM");
    WebMachine::new_with_query_provider(runtime, SpectrumSessionQueryProvider)
}

/// A game tape in miniature: a loader that does not run itself, then a code
/// block the loader fetches.
fn loader_and_code_tape() -> Vec<u8> {
    let loader = format198x_sinclair_zx_spectrum_bas::tokenise_listing(&format!(
        "10 LOAD \"\"CODE\n30 PRINT PEEK {CODE_AT}"
    ))
    .expect("loader tokenises")
    .bytes;
    let length = u16::try_from(loader.len()).expect("small loader");
    encode(&[
        Header::new(HeaderKind::Program, "loader", length, NO_AUTORUN, length).block(),
        TapBlock::data(loader),
        Header::new(HeaderKind::Code, "code", 1, CODE_AT, NO_AUTORUN).block(),
        TapBlock::data(vec![CODE_BYTE]),
    ])
    .expect("fits")
}

fn screen_lines(machine: &SpectrumWebMachine) -> Vec<String> {
    machine
        .query("screen.text.lines")
        .expect("screen text")
        .value
        .as_array()
        .expect("lines")
        .iter()
        .filter_map(|line| line.as_str().map(|text| text.trim_end().to_owned()))
        .collect()
}

fn screen_shows(machine: &SpectrumWebMachine, text: &str) -> bool {
    screen_lines(machine).iter().any(|line| line.contains(text))
}

fn run_until_screen_shows(machine: &mut SpectrumWebMachine, text: &str, frames: u32) -> bool {
    for _ in 0..frames {
        if screen_shows(machine, text) {
            return true;
        }
        machine.run_one_frame().expect("frame");
    }
    screen_shows(machine, text)
}

fn tape_playing(machine: &SpectrumWebMachine) -> bool {
    machine
        .query("tape.playing")
        .expect("tape.playing")
        .value
        .as_bool()
        .expect("bool")
}

fn tape_position(machine: &SpectrumWebMachine) -> u64 {
    machine
        .query("tape.span_index")
        .expect("tape.span_index")
        .value
        .as_u64()
        .expect("index")
}

#[test]
#[ignore = "FIXTURE: needs the 48K Spectrum ROM — run with --ignored"]
fn a_stopped_tape_waits_while_a_line_is_added_then_plays_the_rest() {
    let mut machine = machine();
    machine
        .load_media_bytes("tape-1", MediaKind::Tape, &loader_and_code_tape())
        .expect("the tape inserts");
    autoload_tape(&mut machine, DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES).expect("LOAD \"\" and play");

    // The loader arrives without running, and the tape is stopped there.
    assert!(
        run_until_screen_shows(&mut machine, "0 OK, 0:1", 2_000),
        "the loader did not load: {:?}",
        screen_lines(&machine)
    );
    tape_transport(&mut machine, "tape-1", false).expect("STOP");
    assert!(!tape_playing(&machine), "STOP left the tape running");

    // Ten seconds of a person reading the magazine. A tape left running
    // would carry the code block past the machine in this time.
    let stopped_at = tape_position(&machine);
    machine.run_frames(500).expect("wait");
    assert_eq!(
        tape_position(&machine),
        stopped_at,
        "the tape moved while stopped"
    );

    // Add a line, RUN, and press PLAY for the rest of the tape.
    for key in ["2", "0", "p", "7", "enter"] {
        tap_key(&mut machine, key).expect("type the line");
    }
    // ENTER lists the program; a key pressed while it redraws is lost.
    machine.run_frames(20).expect("listing");
    for key in ["r", "enter"] {
        tap_key(&mut machine, key).expect("RUN");
    }
    tape_transport(&mut machine, "tape-1", true).expect("PLAY");
    assert!(tape_playing(&machine), "PLAY did not start the tape");

    assert!(
        run_until_screen_shows(&mut machine, "0 OK, 30:1", 3_000),
        "the program did not finish after PLAY: {:?}",
        screen_lines(&machine)
    );
    let lines = screen_lines(&machine);
    let shown: Vec<&str> = lines
        .iter()
        .map(String::as_str)
        .filter(|line| !line.is_empty())
        .collect();
    assert_eq!(
        shown,
        ["Bytes: code", "7", &CODE_BYTE.to_string(), "0 OK, 30:1"],
        "the code block should load after PLAY, then the added line and the loader both run"
    );
}

#[test]
#[ignore = "FIXTURE: needs the 48K Spectrum ROM — run with --ignored"]
fn transport_on_a_slot_that_is_not_a_tape_is_refused() {
    let mut machine = machine();
    let error = tape_transport(&mut machine, "drive-1", true).expect_err("not a tape deck");
    assert!(
        error.contains("drive-1"),
        "the error should name the slot: {error}"
    );
}

#[test]
#[ignore = "FIXTURE: needs the 48K Spectrum ROM — run with --ignored"]
fn the_tape_runs_fast_only_while_the_rom_is_loading_from_it() {
    let mut machine = machine();
    machine
        .load_media_bytes("tape-1", MediaKind::Tape, &loader_and_code_tape())
        .expect("the tape inserts");
    autoload_tape(&mut machine, DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES).expect("LOAD \"\" and play");
    machine.run_frames(5).expect("into the pilot tone");
    assert!(tape_turbo(&machine), "the ROM is loading: run ahead");

    // The loader is in and the ROM is back in BASIC, but the tape plays on.
    // That stretch must run in real time, or a reader cannot stop it.
    assert!(
        run_until_screen_shows(&mut machine, "0 OK, 0:1", 2_000),
        "the loader did not load"
    );
    for _ in 0..50 {
        assert!(tape_playing(&machine), "the tape should still be playing");
        assert!(
            !tape_turbo(&machine),
            "the ROM is not loading, so the tape must run in real time"
        );
        machine.run_one_frame().expect("frame");
    }
}

#[test]
#[ignore = "FIXTURE: needs the 48K Spectrum ROM — run with --ignored"]
fn a_tape_that_has_run_out_can_be_rewound_and_loaded_again() {
    let mut machine = machine();
    machine
        .load_media_bytes("tape-1", MediaKind::Tape, &loader_and_code_tape())
        .expect("the tape inserts");
    autoload_tape(&mut machine, DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES).expect("LOAD \"\" and play");
    assert!(
        run_until_screen_shows(&mut machine, "0 OK, 0:1", 2_000),
        "the loader did not load"
    );
    // The page's own LOAD "" has had the loader, and the tape runs out.
    for _ in 0..3_000 {
        if !tape_playing(&machine) {
            break;
        }
        machine.run_one_frame().expect("frame");
    }
    assert!(!tape_playing(&machine), "the tape should have run out");
    assert!(tape_position(&machine) > 0);

    tape_rewind(&mut machine, "tape-1").expect("REWIND");
    assert_eq!(tape_position(&machine), 0, "back at the start");
    assert!(!tape_playing(&machine), "a deck stops when it has rewound");

    // LOAD "" and PLAY: the loader arrives a second time.
    tap_key(&mut machine, "j").expect("LOAD");
    tap_symbol_combo(&mut machine, "p").expect("\"");
    tap_symbol_combo(&mut machine, "p").expect("\"");
    tap_key(&mut machine, "enter").expect("enter");
    tape_transport(&mut machine, "tape-1", true).expect("PLAY");
    assert!(
        run_until_screen_shows(&mut machine, "Program: loader", 2_000),
        "the rewound tape did not load again: {:?}",
        screen_lines(&machine)
    );
    assert!(
        run_until_screen_shows(&mut machine, "0 OK, 0:1", 2_000),
        "the loader did not finish loading again"
    );
}

#[test]
#[ignore = "FIXTURE: needs the 48K Spectrum ROM — run with --ignored"]
fn rewind_on_a_slot_that_is_not_the_tape_deck_is_refused() {
    let mut machine = machine();
    let error = tape_rewind(&mut machine, "drive-1").expect_err("not the tape deck");
    assert!(
        error.contains("drive-1"),
        "the error should name the slot: {error}"
    );
}

fn tape_block(machine: &SpectrumWebMachine) -> (u64, u64) {
    let read = |path| {
        machine
            .query(path)
            .expect(path)
            .value
            .as_u64()
            .expect("a count")
    };
    (read("tape.block"), read("tape.blocks"))
}

#[test]
#[ignore = "FIXTURE: needs the 48K Spectrum ROM — run with --ignored"]
fn a_missed_block_can_be_found_again_by_block_search() {
    let mut machine = machine();
    machine
        .load_media_bytes("tape-1", MediaKind::Tape, &loader_and_code_tape())
        .expect("the tape inserts");
    assert_eq!(tape_block(&machine), (0, 4), "header and data, twice");
    autoload_tape(&mut machine, DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES).expect("LOAD \"\" and play");
    assert!(
        run_until_screen_shows(&mut machine, "0 OK, 0:1", 2_000),
        "the loader did not load"
    );
    // Nobody ran the loader, so its code block plays past unheard.
    for _ in 0..3_000 {
        if !tape_playing(&machine) {
            break;
        }
        machine.run_one_frame().expect("frame");
    }
    assert_eq!(tape_block(&machine), (3, 4), "run out in the last block");

    // Back to the code block's header: the start of the last block, then
    // the one before it.
    assert!(tape_seek_block(&mut machine, "tape-1", BlockSeek::Previous).expect("search"));
    assert!(tape_seek_block(&mut machine, "tape-1", BlockSeek::Previous).expect("search"));
    assert_eq!(tape_block(&machine), (2, 4));
    assert!(
        !tape_playing(&machine),
        "searching a stopped tape leaves it stopped"
    );

    for key in ["r", "enter"] {
        tap_key(&mut machine, key).expect("RUN");
    }
    tape_transport(&mut machine, "tape-1", true).expect("PLAY");
    assert!(
        run_until_screen_shows(&mut machine, "0 OK, 30:1", 3_000),
        "the code block did not load: {:?}",
        screen_lines(&machine)
    );
    assert!(
        screen_lines(&machine)
            .iter()
            .any(|line| line == &CODE_BYTE.to_string()),
        "the loaded byte should print"
    );
    assert!(tape_seek_block(&mut machine, "drive-1", BlockSeek::Next).is_err());
}

/// The physical tape's parity must reach the ROM unchanged. A host decoder
/// must not silently repair a damaged CODE block before playing its pulses.
#[test]
#[ignore = "FIXTURE: needs the 48K Spectrum ROM — run with --ignored"]
fn damaged_tap_data_reaches_the_rom_tape_error_path() {
    for damaged in [false, true] {
        let loader = format198x_sinclair_zx_spectrum_bas::tokenise_listing(&format!(
            "10 LOAD \"\"CODE\n30 PRINT PEEK {CODE_AT}"
        ))
        .expect("loader tokenises")
        .bytes;
        let length = u16::try_from(loader.len()).expect("small loader");
        let mut tape = encode(&[
            Header::new(HeaderKind::Program, "loader", length, 10, length).block(),
            TapBlock::data(loader),
            Header::new(HeaderKind::Code, "code", 1, CODE_AT, NO_AUTORUN).block(),
            TapBlock::data(vec![CODE_BYTE]),
        ])
        .expect("fits");
        if damaged {
            // The last block is length + flag + one data byte + parity.
            let data_at = tape.len() - 2;
            tape[data_at] ^= 1;
        }
        let mut machine = machine();
        machine
            .load_media_bytes("tape-1", MediaKind::Tape, &tape)
            .expect("a damaged tape still inserts");
        autoload_tape(&mut machine, DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES).expect("LOAD and play");
        let expected = if damaged {
            "R Tape loading error"
        } else {
            "0 OK, 30:1"
        };
        assert!(
            run_until_screen_shows(&mut machine, expected, 5_000),
            "damaged={damaged}: expected {expected}, got {:?}",
            screen_lines(&machine)
        );
    }
}
