//! The ZX Spectrum in a browser.
//!
//! Binds the generic [`emu198x_web`] host layer to the Spectrum runtime and
//! exposes it to JavaScript. Published to npm as `@emu198x/zx-spectrum`.
//!
//! Everything machine-independent lives in `emu198x-web`; this crate supplies
//! the runtime, the model, the firmware id, and the Spectrum's own names for
//! the keys a browser cannot express generically.

use emu198x_common_sinclair_zx_spectrum::snapshot::Snapshot;
use emu198x_runtime_sinclair_zx_spectrum::{
    DEFAULT_TAPE_AUTOLOAD_SLOT, LoadBasicError, Model, SpectrumLiveAccess, SpectrumRuntimeKind,
    SpectrumSessionQueryProvider, autoload_basic_tape, load_basic_program_on_model_with_writer,
    tap_key,
};
use emu198x_shell::{
    ControlCommand, FamilyRuntime, FirmwareImage, FirmwareSet, MachineTime, MediaTransportAction,
    MediaTransportCommand, ResetKind, SessionDriver, SessionError,
};
use emu198x_web::WebMachine;

#[cfg(target_arch = "wasm32")]
mod browser;
#[cfg(target_arch = "wasm32")]
mod source_debug;

#[cfg(target_arch = "wasm32")]
pub use browser::{Spectrum, SpectrumReplayCheckpoint};

/// The Sinclair 48K ROM, embedded at build time.
///
/// Present only under the `bundled-rom` feature, which only the npm publish
/// step, the shared web player's build and the Mac app's build enable. The image is read from
/// `EMU198X_SPECTRUM_48K_ROM` at compile time, so it never enters this
/// repository — see `decisions/test-rom-policy.md`
/// § Firmware in a published browser build for why that distinction matters.
///
/// Redistributed under Amstrad's permission for emulator authors (Cliff
/// Lawson, Amstrad plc, comp.sys.sinclair, 31 August 1999). Two conditions
/// ride on that and are easy to break by accident: the image must not be
/// patched, because the permission turns on its copyright messages being
/// unaltered, and no charge may be made for the ROM itself. The
/// acknowledgement it asks for ships in this crate's README, which wasm-pack
/// includes in the published package.
#[cfg(feature = "bundled-rom")]
pub const BUNDLED_ROM: &[u8] = include_bytes!(env!("EMU198X_SPECTRUM_48K_ROM"));

/// The browser's Spectrum: the generic host layer over the family runtime,
/// answering the Spectrum's own query paths (`boot.detected` among them).
pub type SpectrumWebMachine = WebMachine<SpectrumRuntimeKind, SpectrumSessionQueryProvider>;

/// The models a page can build, by the id it names them with.
///
/// The ids are the native application's own `--model` ids. The 48K is the
/// Issue 3 board the package has always built.
pub const MODELS: [Model; 7] = [
    Model::SpectrumIssue3Ram48kPal,
    Model::Spectrum128KPal,
    Model::SpectrumPlus2,
    Model::SpectrumPlus2A,
    Model::SpectrumPlus2B,
    Model::SpectrumPlus3,
    Model::Pentagon128,
];

/// One ROM page.
const ROM_PAGE: usize = 0x4000;

/// Builds the model `id` names from `rom`: its 16 KB ROM pages in order,
/// joined into one image. That is one page for the 48K, two for the 128K and
/// +2, and four for the +2A, +2B and +3. The Pentagon has two, and takes a
/// TR-DOS ROM as an optional third.
///
/// # Errors
///
/// Returns a message for an id not in [`MODELS`] or an image of the wrong size.
pub fn build_model(id: &str, rom: &[u8]) -> Result<(Model, SpectrumRuntimeKind), String> {
    let model = MODELS
        .into_iter()
        .find(|model| model.variant_id() == id)
        .ok_or_else(|| {
            let known = MODELS.map(Model::variant_id).join(", ");
            format!("unknown model {id:?}; expected one of {known}")
        })?;
    let sources = model.firmware_sources();
    let full = sources.len() * ROM_PAGE;
    let least = sources.iter().filter(|source| !source.optional).count() * ROM_PAGE;
    if rom.len() != full && rom.len() != least {
        return Err(format!(
            "{} needs a {least}-byte ROM image, its 16 KB pages in order; got {} bytes",
            model.display_name(),
            rom.len()
        ));
    }
    let mut firmware = FirmwareSet::new();
    for (source, page) in sources.iter().zip(rom.chunks(ROM_PAGE)) {
        firmware.push(FirmwareImage::new(source.id, page));
    }
    let runtime = SpectrumRuntimeKind::from_firmware(model, &firmware)
        .map_err(|error| format!("building the {}: {error}", model.display_name()))?;
    Ok((model, runtime))
}

/// Reads `length` bytes from `address` in a 16 KB RAM bank, whether or not
/// the bank is paged in.
///
/// # Errors
///
/// Returns a message on a machine without banks, for a bank it does not have,
/// or for a range that runs past the end of the bank.
pub fn read_bank(
    machine: &SpectrumWebMachine,
    bank: u8,
    address: u32,
    length: u32,
) -> Result<Vec<u8>, String> {
    if address > 0x4000 || length > 0x4000 - address {
        return Err("The range must fit within one bank, 0..16384.".to_owned());
    }
    let read = |offset| machine.runtime().read_ram_bank(bank, offset);
    if read(0).is_none() {
        return Err(format!("This machine has no RAM bank {bank}."));
    }
    Ok((address..address + length)
        .filter_map(|offset| read(offset as u16))
        .collect())
}

/// Installs a tokenised BASIC program in the editor `model` starts from.
///
/// # Errors
///
/// Returns the loader's boot and prompt errors.
pub fn install_basic(
    machine: &mut SpectrumWebMachine,
    model: Model,
    program: &format198x_sinclair_zx_spectrum_bas::BasicProgram,
    run: bool,
) -> Result<(), LoadBasicError> {
    load_basic_program_on_model_with_writer(
        machine,
        model,
        program,
        run,
        400,
        |host, addr, byte| host.runtime_mut().write_basic_byte(addr, byte),
    )
    .map(drop)
}

/// Types RUN, without ENTER: one key on the 48K, the whole word on the
/// machines whose editor spells keywords out.
///
/// # Errors
///
/// Returns the machine's error if it cannot run.
pub fn type_run(machine: &mut SpectrumWebMachine, model: Model) -> Result<(), SessionError> {
    let keys: &[&str] = if model.has_native_editor() {
        &["r", "u", "n"]
    } else {
        &["r"]
    };
    for key in keys {
        tap_key(machine, key)?;
    }
    Ok(())
}

/// Loads the tape in `tape-1` the way a person would from power-on: boot,
/// type `LOAD ""`, press play. Returns the frames spent waiting for boot.
///
/// A machine that has already run is reset first, keeping the tape in the
/// deck (#1569). The autoload waits for the copyright banner before it types,
/// and on a machine that has been used the banner is gone: a learner who
/// started the player and typed a line got "boot was not detected" until they
/// pressed Restart. A machine that has not run yet is left alone, so a page
/// that loads a tape straight after creating the machine boots it once.
///
/// # Errors
///
/// Returns the autoload's message if no tape is loaded, the machine does not
/// boot within `max_boot_frames`, or the editor prompt never becomes ready.
pub fn autoload_tape(
    machine: &mut SpectrumWebMachine,
    max_boot_frames: u32,
) -> Result<u32, String> {
    if machine.time() != MachineTime::default() {
        machine.reset(ResetKind::Hard);
    }
    autoload_basic_tape(machine, DEFAULT_TAPE_AUTOLOAD_SLOT, max_boot_frames)
        .map(|result| result.boot.frames)
        .map_err(|error| error.to_string())
}

/// Presses the tape deck's PLAY (`playing`) or STOP key.
///
/// STOP leaves the tape where it is, and PLAY carries on from there, so a
/// page can do what a 48K owner did with a real recorder: `MERGE ""` a
/// loader, stop the tape at `0 OK`, add a line, `RUN`, and play the rest
/// (#1794). PLAY on a tape that has run to its end does nothing; the page
/// sees that in `tape.progress`.
///
/// # Errors
///
/// Returns the machine's message for a slot that is not a tape deck.
pub fn tape_transport(
    machine: &mut SpectrumWebMachine,
    slot: &str,
    playing: bool,
) -> Result<(), String> {
    let action = if playing {
        MediaTransportAction::Start
    } else {
        MediaTransportAction::Stop
    };
    machine
        .command(&ControlCommand::MediaTransport(MediaTransportCommand::new(
            slot.to_owned(),
            action,
        )))
        .map_err(|error| error.to_string())
}

/// Presses the tape deck's REWIND: back to the start, stopped.
///
/// A page that loads a tape types `LOAD ""` and plays it at once, and the
/// ROM has the first block in well under a second. Rewind is how a reader
/// gets back to the start to `MERGE ""` the loader instead (#1796).
///
/// # Errors
///
/// Returns a message for a slot that is not the tape deck.
pub fn tape_rewind(machine: &mut SpectrumWebMachine, slot: &str) -> Result<(), String> {
    if slot != DEFAULT_TAPE_AUTOLOAD_SLOT {
        return Err(format!(
            "unknown media slot {slot:?}; the tape deck is {DEFAULT_TAPE_AUTOLOAD_SLOT:?}"
        ));
    }
    machine.runtime_mut().tape_rewind();
    Ok(())
}

/// Searches the tape for the previous or next block, as block search on a
/// deck would: by the gaps between blocks. Returns whether it moved; a
/// playing tape plays on from the new place.
///
/// Previous goes to the start of the block playing once the tape has moved
/// into it, and to the block before when it is already at a start (#1796).
///
/// # Errors
///
/// Returns a message for a slot that is not the tape deck.
pub fn tape_seek_block(
    machine: &mut SpectrumWebMachine,
    slot: &str,
    direction: emu198x_runtime_sinclair_zx_spectrum::BlockSeek,
) -> Result<bool, String> {
    if slot != DEFAULT_TAPE_AUTOLOAD_SLOT {
        return Err(format!(
            "unknown media slot {slot:?}; the tape deck is {DEFAULT_TAPE_AUTOLOAD_SLOT:?}"
        ));
    }
    Ok(machine.runtime_mut().tape_seek_block(direction))
}

/// What `SAVE` has written since power-on or the last clear, as a `.tap`
/// image. Empty if nothing has been saved.
///
/// The Spectrum records a `SAVE` whatever tape is in the deck, and a reset
/// does not wipe it, as it does not wipe a real cassette. The recording is
/// decoded from the MIC line as it stands, so a block the ROM is still
/// writing is incomplete: its checksum has not been written. Such a block is
/// left out, and a page asking too early gets the header alone or nothing.
/// Ask once the ROM has reported `0 OK` (#2608).
///
/// # Errors
///
/// Returns a message if a recorded block is too long for a `.tap` file, or the
/// recording does not decode as `.tap` blocks.
pub fn saved_tape(machine: &SpectrumWebMachine) -> Result<Vec<u8>, String> {
    machine
        .runtime()
        .flush_tape_image()?
        .map_or_else(|| Ok(Vec::new()), |recorded| whole_blocks(&recorded))
}

/// A `.tap` image without a last block that stops short of its checksum.
fn whole_blocks(recorded: &[u8]) -> Result<Vec<u8>, String> {
    use format198x_sinclair_zx_spectrum_tap::{decode, encode};
    let mut blocks = decode(recorded).map_err(|error| error.to_string())?;
    if blocks.last().is_some_and(|block| !block.parity_ok()) {
        blocks.pop();
    }
    encode(&blocks).map_err(|error| error.to_string())
}

/// Forgets what `SAVE` has written, as putting a blank tape in would.
pub fn clear_saved_tape(machine: &mut SpectrumWebMachine) {
    machine.runtime_mut().clear_tape_recording();
}

/// The 48K ROM's tape loader: LD-BYTES (`0556`) to the end of LD-EDGE-1, which
/// stops just short of SAVE-ETC at `0605` (Logan and O'Hara, *The Complete
/// Spectrum ROM Disassembly*). The loader runs with interrupts off, so while
/// it is reading a block, or waiting between blocks for the next pilot tone,
/// the program counter stays inside this range.
const ROM_TAPE_LOADER: std::ops::Range<u16> = 0x0556..0x0605;

/// Whether the page should run the machine ahead of the clock.
///
/// Only while the tape is playing *and* the ROM is reading it. Running ahead
/// whenever the tape played made a load take a second rather than seventeen,
/// but it also played the rest of the tape in a blink once the ROM had
/// stopped listening: after `MERGE ""` reached `0 OK`, the next block had gone
/// within 83 ms, before anyone could press STOP (#1794). Now the ROM's work
/// is fast and the gap after it runs in real time, as it did on a 48K.
///
/// A game with its own loader is not in this range, so it loads at real
/// speed.
#[must_use]
pub fn tape_turbo(machine: &SpectrumWebMachine) -> bool {
    let runtime = machine.runtime();
    runtime.tape_is_playing() && ROM_TAPE_LOADER.contains(&runtime.z80_registers().pc)
}

/// Parses a portable Spectrum snapshot from bytes.
///
/// The curriculum's capture pipeline builds `.sna` files, so a lesson embed
/// has to load one — and the browser has no path to hand to the binary's
/// `parse_portable_snapshot_at`, which reads from disk. This is the same
/// parse, from bytes.
///
/// `format` is `sna` or `z80`, taken from the caller rather than sniffed:
/// the page knows what it fetched, and the two formats share no magic number
/// that would make guessing safe.
///
/// # Errors
///
/// Returns a message naming the format when it is unrecognised, or the
/// parser's own error when the bytes do not parse.
pub fn parse_snapshot(bytes: &[u8], format: &str) -> Result<Snapshot, String> {
    match format {
        "sna" => emu198x_common_sinclair_zx_spectrum::sna::parse_sna(bytes),
        "z80" => emu198x_common_sinclair_zx_spectrum::z80::parse_z80(bytes),
        other => Err(format!(
            "unknown snapshot format {other:?}; expected sna or z80"
        )),
    }
}

/// The variant a portable snapshot was made on. The Issue 3 board stands for
/// every 16K and 48K, which a snapshot does not tell apart.
///
/// # Errors
///
/// As [`parse_snapshot`].
pub fn snapshot_variant(bytes: &[u8], format: &str) -> Result<&'static str, String> {
    use emu198x_common_sinclair_zx_spectrum::snapshot::SnapshotModel;
    Ok(match parse_snapshot(bytes, format)?.model {
        SnapshotModel::Spectrum16K => "spectrum_issue3_16k",
        SnapshotModel::Spectrum48K => "spectrum_issue3_48k",
        SnapshotModel::Spectrum128K => "spectrum_128k",
        SnapshotModel::SpectrumPlus2 => "spectrum_plus2",
        SnapshotModel::SpectrumPlus2A => "spectrum_plus2a",
        SnapshotModel::SpectrumPlus3 => "spectrum_plus3",
        SnapshotModel::Pentagon128 => "pentagon_128",
        SnapshotModel::Scorpion256 => "scorpion_zs256",
    })
}

/// The Spectrum's names for keys no generic mapping can supply.
///
/// `emu198x-web` maps only names that mean the same thing on every machine,
/// which leaves out the modifiers: this machine calls them `CapsShift` and
/// `SymbolShift`. Shift is the obvious home for `CapsShift`; `SymbolShift`
/// takes Control and Alt because a browser gives us no better key for it and
/// both sit where a thumb expects.
pub fn spectrum_key_name(code: &str) -> Option<&'static str> {
    match code {
        "ShiftLeft" | "ShiftRight" => Some("CapsShift"),
        "ControlLeft" | "ControlRight" | "AltLeft" | "AltRight" => Some("SymbolShift"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_reaches_caps_shift_because_the_spectrum_has_no_plain_shift() {
        assert_eq!(spectrum_key_name("ShiftLeft"), Some("CapsShift"));
        assert_eq!(spectrum_key_name("ShiftRight"), Some("CapsShift"));
    }

    #[test]
    fn control_and_alt_both_reach_symbol_shift() {
        assert_eq!(spectrum_key_name("ControlLeft"), Some("SymbolShift"));
        assert_eq!(spectrum_key_name("AltRight"), Some("SymbolShift"));
    }

    #[cfg(feature = "bundled-rom")]
    #[test]
    fn the_bundled_rom_is_a_16k_image() {
        // Guards against the environment variable pointing at the wrong file:
        // a 128K ROM pair, a zip, or a snapshot would all compile fine and
        // then fail to boot in a browser with nothing to explain why.
        assert_eq!(
            BUNDLED_ROM.len(),
            16 * 1024,
            "EMU198X_SPECTRUM_48K_ROM is not a 16 KiB image"
        );
    }

    #[test]
    fn an_unknown_snapshot_format_is_named_rather_than_guessed() {
        let error = parse_snapshot(&[0u8; 49179], "tap").expect_err("tap is not a snapshot");
        assert!(
            error.contains("tap"),
            "the error should name what was asked for: {error}"
        );
    }

    #[test]
    fn a_truncated_sna_is_rejected() {
        // A short file must fail loudly rather than loading a machine whose
        // RAM is whatever happened to follow.
        assert!(parse_snapshot(&[0u8; 128], "sna").is_err());
    }

    #[test]
    fn a_full_length_sna_parses() {
        // 27-byte header plus 49152 bytes of RAM.
        let mut sna = [0u8; 49179];
        // SP at header offset 23, little-endian. The 48K format reads PC off
        // the stack, so SP has to point into RAM: 0x4000 is its first byte.
        // A zeroed SP points into ROM and makes the parser panic rather than
        // fail — see the note in the pull request.
        sna[23] = 0x00;
        sna[24] = 0x40;
        assert!(parse_snapshot(&sna, "sna").is_ok());
    }

    #[test]
    fn a_block_still_being_saved_is_left_off_the_tape() {
        use format198x_sinclair_zx_spectrum_tap::{Header, HeaderKind, Parity, TapBlock, encode};
        let header = Header::new(HeaderKind::Program, "card", 4, 10, 4).block();
        let data = TapBlock::data(vec![0, 10, 0, 1]);
        let finished = encode(&[header.clone(), data.clone()]).expect("fits");
        assert_eq!(whole_blocks(&finished).expect("valid tape"), finished);

        // Cut short, the last byte recorded is data where the checksum goes.
        let short = TapBlock::data(vec![0, 10, 0]).with_parity(Parity::Stored(1));
        let unfinished = encode(&[header.clone(), short]).expect("fits");
        assert_eq!(
            whole_blocks(&unfinished).expect("valid tape"),
            encode(&[header]).expect("fits")
        );
    }

    #[test]
    fn ordinary_keys_are_left_to_the_generic_mapping() {
        assert_eq!(spectrum_key_name("KeyA"), None);
        assert_eq!(spectrum_key_name("Enter"), None);
    }
}

/// Convert an editable numbered listing into a self-starting BASIC tape.
///
/// # Errors
/// Returns listing errors without changing the source or starting a machine.
pub fn basic_tape(source: &str, name: &str) -> Result<Vec<u8>, String> {
    use format198x_sinclair_zx_spectrum_tap::{Header, HeaderKind, TapBlock, encode};
    let program = format198x_sinclair_zx_spectrum_bas::tokenise_listing(source)
        .map_err(|error| error.to_string())?;
    let length = u16::try_from(program.bytes.len()).map_err(|_| "BASIC program too large")?;
    let start = u16::from_be_bytes([program.bytes[0], program.bytes[1]]);
    encode(&[
        Header::new(HeaderKind::Program, name, length, start, length).block(),
        TapBlock::data(program.bytes),
    ])
    .map_err(|error| error.to_string())
}

#[cfg(test)]
mod basic_tape_tests {
    use super::basic_tape;
    use format198x_sinclair_zx_spectrum_tap::{Header, HeaderKind, decode};

    #[test]
    fn tape_header_starts_at_first_sorted_line_and_has_no_variables() {
        let tape = basic_tape("20 PRINT \"two\"\n10 PRINT \"one\"", "greeting").expect("tape");
        let blocks = decode(&tape).expect("valid TAP blocks and checksums");
        assert_eq!(blocks.len(), 2);
        let header = Header::from_payload(&blocks[0].data).expect("header");
        assert_eq!(header.kind, HeaderKind::Program);
        assert_eq!(header.param1, 10);
        assert_eq!(header.param2, header.length);
        assert_eq!(usize::from(header.length), blocks[1].data.len());
        assert_eq!(&blocks[1].data[..2], &[0, 10]);
    }
}

/// BASIC launcher for a direct-to-RAM machine-code program.
///
/// # Errors
/// Rejects code outside the supported RAM area or an entry outside its bytes.
pub fn code_launcher(length: usize, origin: u32, entry: u32) -> Result<String, String> {
    let end = u32::try_from(length)
        .ok()
        .and_then(|len| origin.checked_add(len));
    if length == 0
        || origin < 0x6000
        || end.is_none_or(|end| end > 0x10000 || entry < origin || entry >= end)
    {
        return Err(
            "Code must fit in RAM at 24576 or above, with its entry point inside the program."
                .to_owned(),
        );
    }
    Ok(format!("10 CLEAR {}: RANDOMIZE USR {}", origin - 1, entry))
}

#[cfg(test)]
mod launcher_tests {
    use super::code_launcher;
    #[test]
    fn launcher_reserves_code_and_preserves_the_requested_entry() {
        assert_eq!(
            code_launcher(8, 32768, 32770).expect("valid code"),
            "10 CLEAR 32767: RANDOMIZE USR 32770"
        );
        assert!(code_launcher(1, 65535, 65535).is_ok());
        for (length, origin, entry) in [
            (0, 32768, 32768),
            (8, 0x5ccb, 0x5ccb),
            (8, 65535, 65535),
            (8, 32768, 32776),
            (8, u32::MAX, u32::MAX),
        ] {
            assert!(code_launcher(length, origin, entry).is_err());
        }
    }
}
