//! A program typed, saved to tape and loaded back by a Spectrum that has just
//! been switched on (#2608), through the same `WebMachine` the page drives.
//!
//! ```text
//! cargo test -p emu198x-spectrum-web --test saved_tape -- --ignored
//! ```

use std::path::PathBuf;

use emu198x_runtime_sinclair_zx_spectrum::{
    DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES, Model, SpectrumRuntimeKind, SpectrumSessionQueryProvider,
    tap_key, tap_symbol_combo,
};
use emu198x_shell::{
    FamilyRuntime, FirmwareImage, FirmwareSet, MediaKind, ResetKind, SessionDriver,
};
use emu198x_spectrum_web::{SpectrumWebMachine, autoload_tape, clear_saved_tape, saved_tape};
use emu198x_web::WebMachine;
use format198x_sinclair_zx_spectrum_tap::{Header, HeaderKind, decode};

fn switched_on() -> SpectrumWebMachine {
    let path = std::env::var_os("EMU198X_SPECTRUM_48K_ROM").map_or_else(
        || {
            PathBuf::from(std::env::var_os("HOME").expect("HOME"))
                .join(".emu198x/roms/sinclair-zx-spectrum-48k/48.rom")
        },
        PathBuf::from,
    );
    let rom = std::fs::read(path).expect("needs the 48K ROM");
    let mut firmware = FirmwareSet::new();
    firmware.push(FirmwareImage::new("sinclair-zx-spectrum-48k-rom", &rom));
    let runtime = SpectrumRuntimeKind::from_firmware(Model::SpectrumIssue3Ram48kPal, &firmware)
        .expect("the 48K builds from its ROM");
    WebMachine::new_with_query_provider(runtime, SpectrumSessionQueryProvider)
}

fn run_until_screen_shows(machine: &mut SpectrumWebMachine, text: &str, frames: u32) {
    for _ in 0..frames {
        let lines = machine.query("screen.text.lines").expect("screen").value;
        if lines
            .as_array()
            .expect("lines")
            .iter()
            .any(|line| line.as_str().is_some_and(|line| line.contains(text)))
        {
            return;
        }
        machine.run_one_frame().expect("frame");
    }
    panic!("{text:?} never appeared");
}

/// Types keys as they are printed on the Spectrum; `"` is SYMBOL SHIFT and P.
fn type_keys(machine: &mut SpectrumWebMachine, keys: &[&'static str]) {
    for key in keys {
        if *key == "\"" {
            tap_symbol_combo(machine, "p").expect("quote");
        } else {
            tap_key(machine, key).expect("key");
        }
    }
}

#[test]
#[ignore = "FIXTURE: needs the 48K Spectrum ROM — run with --ignored"]
fn a_saved_program_loads_into_a_spectrum_just_switched_on() {
    let mut machine = switched_on();
    run_until_screen_shows(&mut machine, "1982", 400);
    assert!(
        saved_tape(&machine).expect("tape").is_empty(),
        "nothing has been saved yet"
    );

    // P is PRINT after a line number, and S is SAVE at the prompt.
    type_keys(
        &mut machine,
        &["1", "0", "p", "\"", "h", "i", "\"", "enter"],
    );
    machine.run_frames(20).expect("listing");
    type_keys(
        &mut machine,
        &["s", "\"", "c", "a", "r", "d", "\"", "enter"],
    );
    run_until_screen_shows(&mut machine, "Start tape, then press any key", 100);
    assert!(
        saved_tape(&machine).expect("tape").is_empty(),
        "the ROM has not started the tape yet"
    );
    type_keys(&mut machine, &["a"]);

    // Six seconds in, the header is down and the program is not.
    machine.run_frames(300).expect("header");
    assert_eq!(
        decode(&saved_tape(&machine).expect("tape"))
            .expect("valid TAP")
            .len(),
        1,
        "only the header is finished"
    );

    run_until_screen_shows(&mut machine, "0 OK, 0:1", 1_000);
    let tape = saved_tape(&machine).expect("tape");
    let blocks = decode(&tape).expect("valid TAP");
    assert_eq!(blocks.len(), 2, "a header and a program");
    assert!(blocks.iter().all(|block| block.parity_ok()));
    let header = Header::from_payload(&blocks[0].data).expect("header");
    assert_eq!(header.kind, HeaderKind::Program);
    assert_eq!(header.name.trim_end(), "card");
    assert_eq!(usize::from(header.length), blocks[1].data.len());

    // The recording outlives a reset, as a cassette outlives its computer.
    machine.reset(ResetKind::Hard);
    assert_eq!(saved_tape(&machine).expect("tape"), tape);
    clear_saved_tape(&mut machine);
    assert!(saved_tape(&machine).expect("tape").is_empty());

    let mut other = switched_on();
    other
        .load_media_bytes("tape-1", MediaKind::Tape, &tape)
        .expect("the tape inserts");
    autoload_tape(&mut other, DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES).expect("LOAD \"\" and play");
    run_until_screen_shows(&mut other, "Program: card", 1_000);
    run_until_screen_shows(&mut other, "0 OK, 0:1", 1_000);
    type_keys(&mut other, &["r", "enter"]);
    run_until_screen_shows(&mut other, "0 OK, 10:1", 100);
    let lines = other.query("screen.text.lines").expect("screen").value;
    assert_eq!(lines[0].as_str().map(str::trim_end), Some("hi"));
}
