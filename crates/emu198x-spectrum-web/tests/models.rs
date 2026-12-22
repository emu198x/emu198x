//! The machines a page can build, and running a program on each.
//!
//! ```text
//! cargo test -p emu198x-spectrum-web --test models -- --include-ignored
//! ```

use std::path::PathBuf;

use emu198x_runtime_sinclair_zx_spectrum::{
    Model, SpectrumLiveAccess, SpectrumSessionQueryProvider, tap_key,
};
use emu198x_shell::{FirmwareSource, SessionDriver};
use emu198x_spectrum_web::{
    MODELS, SpectrumWebMachine, build_model, install_basic, read_bank, type_run,
};
use emu198x_web::WebMachine;
use format198x_sinclair_zx_spectrum_bas::tokenise_listing;

fn web_machine(id: &str, rom: &[u8]) -> (Model, SpectrumWebMachine) {
    let (model, runtime) = build_model(id, rom).expect("the model builds");
    (
        model,
        WebMachine::new_with_query_provider(runtime, SpectrumSessionQueryProvider),
    )
}

#[test]
fn every_model_builds_from_its_joined_rom_pages() {
    for model in MODELS {
        let needed = |source: &&FirmwareSource| !source.optional;
        let size = model.firmware_sources().iter().filter(needed).count() * 0x4000;
        assert_eq!(
            build_model(model.variant_id(), &vec![0; size])
                .expect("blank pages build")
                .0,
            model
        );
        let error = build_model(model.variant_id(), &vec![0; size - 1])
            .err()
            .expect("a short image is refused");
        assert!(error.contains(&size.to_string()), "{error}");
    }
    assert!(
        build_model("pentagon_128", &[0; 0xC000]).is_ok(),
        "with TR-DOS"
    );
    let error = build_model("zx82", &[]).err().expect("an unknown id");
    assert!(error.contains("spectrum_128k"), "{error}");
}

#[test]
fn a_bank_read_is_bounded() {
    let (_, machine) = web_machine("spectrum_128k", &[0; 0x8000]);
    assert_eq!(read_bank(&machine, 7, 0x3FFF, 1), Ok(vec![0]));
    assert_eq!(read_bank(&machine, 7, 0x4000, 0), Ok(vec![]));
    assert!(read_bank(&machine, 7, 0x3FFF, 2).is_err());
    assert!(read_bank(&machine, 8, 0, 1).is_err());
    let (_, machine) = web_machine("spectrum_issue3_48k", &[0; 0x4000]);
    assert!(read_bank(&machine, 0, 0, 1).is_err());
}

/// A paging exercise, run as `runCode` runs it: page bank 3 in, store a byte
/// at `$C000`, page bank 0 back, and store another.
#[test]
#[ignore = "FIXTURE: needs the 128K, +2, +2A, +2B and +3 ROMs — run with --ignored"]
fn a_paging_program_leaves_each_bank_as_it_wrote_it() {
    let roms = PathBuf::from(std::env::var_os("HOME").expect("HOME")).join(".emu198x/roms");
    for model in MODELS.into_iter().filter(|model| model.has_native_editor()) {
        let rom: Vec<u8> = model
            .firmware_sources()
            .iter()
            .flat_map(|source| {
                let path = roms.join(source.candidates[0]);
                std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
            })
            .collect();
        let (model, mut machine) = web_machine(model.variant_id(), &rom);
        let name = model.display_name();
        let code = [
            0xF3, // DI
            0x01, 0xFD, 0x7F, // LD BC,$7FFD
            0x3E, 0x13, 0xED, 0x79, // LD A,$13 / OUT (C),A
            0x3E, 0x2A, 0x32, 0x00, 0xC0, // LD A,42 / LD ($C000),A
            0x3E, 0x10, 0xED, 0x79, // LD A,$10 / OUT (C),A
            0x3E, 0x63, 0x32, 0x00, 0xC0, // LD A,99 / LD ($C000),A
            0x18, 0xFE, // JR to itself
        ];
        let program = tokenise_listing("10 CLEAR 32767: RANDOMIZE USR 32768").expect("a listing");
        install_basic(&mut machine, model, &program, false)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        for (offset, byte) in (0..).zip(code) {
            machine
                .runtime_mut()
                .write_basic_byte(0x8000 + offset, byte);
        }
        // The editor has bank 7 at $C000 here; the program will see bank 0.
        machine.runtime_mut().write_basic_byte(0xC001, 0x55);
        type_run(&mut machine, model).expect("RUN");
        tap_key(&mut machine, "enter").expect("ENTER");
        machine.run_frames(30).expect("frames");

        assert_eq!(read_bank(&machine, 3, 0, 1), Ok(vec![42]), "{name}");
        assert_eq!(read_bank(&machine, 0, 0, 1), Ok(vec![99]), "{name}");
        assert_eq!(machine.runtime().read_byte(0xC001), 0x55, "{name}");
        let latch = machine.query("paging.port_7ffd").expect("the latch").value;
        assert_eq!(latch, 0x10, "{name}");
        assert!(machine.query("ay").is_ok(), "{name} has an AY to read");
    }
}
