//! The consoles with the licence check, through the runtime.

mod common;

use emu198x_shell::{FirmwareOverrides, MachineCore, ResetKind, build_replacement, build_variant};
use runtime_sega_mega_drive::{MegaDriveRuntime, Model, TMSS_FIRMWARE_ID, blank, with_cartridge};
use std::path::{Path, PathBuf};

/// A boot ROM, of `len` bytes, that does nothing but stay where it is.
fn boot_rom(len: usize) -> Vec<u8> {
    let mut rom = vec![0; len];
    rom[1..4].copy_from_slice(&[0xFF, 0xFE, 0x00]);
    rom[6] = 0x02;
    rom[0x200..0x202].copy_from_slice(&[0x60, 0xFE]); // BRA.S to itself
    rom
}

struct File(PathBuf);
impl File {
    fn new(name: &str, bytes: &[u8]) -> Self {
        let name = format!("emu198x-tmss-{}-{name}.bin", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, bytes).expect("write");
        Self(path)
    }
}
impl Drop for File {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn with_rom(model: Model, path: &Path) -> Result<MegaDriveRuntime, String> {
    let mut firmware = FirmwareOverrides::none();
    firmware.pin(TMSS_FIRMWARE_ID, path);
    build_variant::<MegaDriveRuntime>(model, &firmware).map_err(|err| err.to_string())
}

fn run(runtime: &mut MegaDriveRuntime, frames: usize) {
    for _ in 0..frames {
        runtime.machine_mut().expect("machine").run_frame();
    }
}

fn pc(runtime: &MegaDriveRuntime) -> u32 {
    runtime.machine().expect("machine").cpu().regs.pc
}

/// The player's own choice of console: nothing else has the check.
#[test]
fn only_the_consoles_asked_for_by_name_have_the_check() {
    for model in Model::ALL {
        let runtime = with_cartridge(model, common::cartridge());
        let fitted = runtime.machine().expect("machine").tmss().is_some();
        assert_eq!(fitted, model.variant_id().ends_with("-tmss"));
        assert_eq!(model.firmware_sources().len(), usize::from(fitted));
    }
}

#[test]
fn a_boot_rom_must_be_the_length_of_the_chips() {
    let file = File::new("whole", &boot_rom(0x800));
    let mut runtime = with_rom(Model::GenesisTmss, &file.0).expect("boot ROM");
    runtime.insert_cartridge(common::cartridge());
    let chip = runtime.machine().expect("machine").tmss().expect("chip");
    assert_eq!(chip.boot_rom().map(<[u8]>::len), Some(0x800));
    for (name, len) in [("short", 0x400), ("long", 0x4000)] {
        let file = File::new(name, &boot_rom(len));
        assert!(with_rom(Model::GenesisTmss, &file.0).is_err(), "{name}");
    }
}

/// The boot ROM stays through a reset, goes into a save, and is not on a
/// console without the check.
#[test]
fn the_boot_rom_is_saved_and_kept() {
    let file = File::new("kept", &boot_rom(0x800));
    let mut runtime = with_rom(Model::MegaDriveEuropeTmss, &file.0).expect("boot ROM");
    runtime.insert_cartridge(common::cartridge());
    run(&mut runtime, 2);
    assert!((0x200..0x208).contains(&pc(&runtime)));
    let save = runtime.snapshot().expect("save");
    assert_eq!(save[0], 12, "older releases must refuse it");

    let mut restored = blank(Model::MegaDriveEuropeTmss);
    restored.restore(&save).expect("restore");
    assert_eq!(restored.snapshot().expect("again"), save);
    for runtime in [&mut runtime, &mut restored] {
        runtime.reset(ResetKind::Hard);
        let chip = runtime.machine().expect("machine").tmss().expect("chip");
        assert!(chip.boot_rom().is_some());
        run(runtime, 2);
        assert!((0x200..0x208).contains(&pc(runtime)));
    }
    assert!(blank(Model::MegaDriveEurope).restore(&save).is_err());

    let plain = build_replacement(&runtime, Model::MegaDriveEurope, &FirmwareOverrides::none())
        .expect("switch");
    assert!(plain.machine().expect("machine").tmss().is_none());
    assert_eq!(plain.snapshot().expect("save")[0], 11);
}

/// The test cartridge with Sega in its header, and the check Sega asked for:
/// if the version register's low nibble is not zero, write the key.
fn licensed_cartridge() -> Vec<u8> {
    let mut rom = common::cartridge();
    rom[0x100..0x110].copy_from_slice(b"SEGA GENESIS    ");
    rom[4..8].copy_from_slice(&0x400u32.to_be_bytes());
    let check: [u16; 14] = [
        0x1039, 0x00A1, 0x0001, // MOVE.B $A10001,D0
        0x0200, 0x000F, // ANDI.B #$F,D0
        0x670A, // BEQ.S past the write
        0x23FC, 0x5345, 0x4741, 0x00A1, 0x4000, // MOVE.L #"SEGA",$A14000
        0x4EF9, 0x0000, 0x0200, // JMP $200
    ];
    for (i, word) in check.iter().enumerate() {
        rom[0x400 + 2 * i..][..2].copy_from_slice(&word.to_be_bytes());
    }
    rom
}

/// Sega's own ROM, from `EMU198X_TMSS_ROM`, shows its message in front of a
/// cartridge that names Sega, then locks the VDP again and starts it. The
/// cartridge has to write the key itself.
#[test]
#[ignore = "FIXTURE: needs Sega's TMSS boot ROM, in EMU198X_TMSS_ROM"]
fn segas_boot_rom_shows_its_message_and_starts_the_cartridge() {
    let path = std::env::var_os("EMU198X_TMSS_ROM").expect("EMU198X_TMSS_ROM");
    let mut plain = common::cartridge();
    plain[0x100..0x110].copy_from_slice(b"SEGA GENESIS    ");
    for (rom, runs) in [(licensed_cartridge(), true), (plain, false)] {
        let mut runtime = with_rom(Model::GenesisTmss, Path::new(&path)).expect("boot ROM");
        runtime.insert_cartridge(rom);
        run(&mut runtime, 60);
        let machine = runtime.machine().expect("machine");
        let colours: std::collections::BTreeSet<u32> =
            machine.framebuffer().iter().copied().collect();
        assert!(colours.len() >= 2, "a message is on the screen");
        assert_eq!(common::ram_word(machine.ram(), common::RAM + 2), 0);

        run(&mut runtime, 400);
        let machine = runtime.machine().expect("machine");
        assert_eq!(machine.tmss().expect("chip").tripped(), !runs);
        let frames = common::ram_word(machine.ram(), common::RAM + 2);
        assert_eq!(frames > 0, runs, "{frames}");
    }
}
