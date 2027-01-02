//! The licence check, with a boot ROM written for these tests.

use crate::tests::{Asm, RAM, cart, ram_word};
use crate::tmss::BOOT_ROM_LEN;
use crate::*;

const KEY: u32 = 0xA1_4000;
const SELECT: u32 = 0xA1_4101;
const HV: u32 = 0xC0_0008;

/// Counts at RAM + 4 for ever, once it has read the VDP.
fn game() -> Vec<u8> {
    let mut p = Asm::default();
    p.copy_b(HV, RAM + 2).inc_w(RAM + 4);
    p.0.push(0x60F8); // BRA.S back to the count
    cart(&p, None, &[])
}

/// A boot ROM that copies four instructions to RAM and runs them there, as
/// Sega's does to change what is on the bus under it: write the key, put the
/// cartridge on the bus, and start it.
fn boot_rom(key: u32) -> Vec<u8> {
    let mut tail = Asm::default();
    tail.move_l(key, KEY).move_b(1, SELECT);
    tail.0.extend([0x2078, 0x0004, 0x4ED0]); // MOVEA.L 4.W,A0; JMP (A0)
    let mut p = Asm::default();
    for (i, word) in tail.0.iter().enumerate() {
        p.move_w(*word, RAM + 0x100 + 2 * i as u32);
    }
    p.copy_b(0x80, RAM); // its own byte, not the cartridge's
    p.0.push(0x4EF9); // JMP
    p.long(RAM + 0x100);
    let mut rom = cart(&p, None, &[]);
    rom[0x80] = 0xB0;
    rom.truncate(BOOT_ROM_LEN);
    rom
}

fn console(region: Region, tmss: Tmss) -> MegaDriveState {
    let mut md = MegaDriveState::new_tmss(game(), region, tmss);
    md.run_frame();
    md
}

fn runs(md: &mut MegaDriveState) -> bool {
    let before = ram_word(md, RAM + 4);
    md.run_frame();
    ram_word(md, RAM + 4) != before
}

#[test]
fn the_boot_rom_runs_first_and_starts_the_cartridge() {
    let rom = boot_rom(0x5345_4741);
    let mut md = console(Region::Americas, Tmss::with_boot_rom(rom).expect("size"));
    assert_eq!(md.peek(RAM), 0xB0, "it read itself");
    assert_eq!(md.peek(0x80), 0, "the cartridge is back on the bus");
    assert!(runs(&mut md));
    // The button restarts the cartridge, which is still unlocked.
    md.poke(RAM, 0);
    md.reset();
    assert!(runs(&mut md));
    assert_eq!(md.peek(RAM), 0, "the boot ROM ran again");
}

#[test]
fn a_wrong_key_stops_the_console_at_its_first_vdp_cycle() {
    let rom = boot_rom(0x5345_4742);
    let mut md = console(Region::Americas, Tmss::with_boot_rom(rom).expect("size"));
    assert!(md.tmss.as_ref().expect("chip").tripped());
    assert!(!runs(&mut md));
    md.reset();
    assert!(!runs(&mut md), "the button does not free it");
}

#[test]
fn a_z80_cycle_to_the_vdp_trips_it_too() {
    // JR past 30 clocks; LD A,($7F08)
    let z80 = [0x06, 0x10, 0x10, 0xFE, 0x3A, 0x08, 0x7F, 0x18, 0xFE];
    let mut p = Asm::default();
    p.inc_w(RAM + 4);
    p.0.push(0x60F8);
    let rom = cart(&p, None, &[]);
    let mut md = MegaDriveState::new_tmss(rom, Region::Europe, Tmss::without_boot_rom());
    md.z80_ram[..z80.len()].copy_from_slice(&z80);
    md.z80_reset = false;
    md.run_frame();
    assert!(md.tmss.as_ref().expect("chip").tripped());
    assert!(!runs(&mut md));
}

#[test]
fn a_japanese_console_is_never_locked() {
    let mut md = console(Region::Japan, Tmss::without_boot_rom());
    assert!(runs(&mut md));
}

#[test]
fn a_console_without_the_chip_has_nothing_at_its_addresses() {
    let mut p = Asm::default();
    p.move_l(0x5345_4741, KEY).copy_b(0xA1_0001, RAM);
    p.0.push(0x33F9); // MOVE.W KEY,RAM+2
    p.long(KEY).long(RAM + 2).halt();
    let rom = cart(&p, None, &[]);
    let mut plain = MegaDriveState::new(rom.clone(), Region::Americas);
    plain.run_frame();
    assert_eq!(plain.peek(RAM), 0xA0, "version 0");
    assert_ne!(ram_word(&plain, RAM + 2), 0x5345);
    let mut fitted = MegaDriveState::new_tmss(rom, Region::Americas, Tmss::without_boot_rom());
    fitted.run_frame();
    assert_eq!(fitted.peek(RAM), 0xA1, "version 1");
    assert_eq!(ram_word(&fitted, RAM + 2), 0x5345);
}

#[test]
fn a_boot_rom_of_another_size_is_refused() {
    assert!(Tmss::with_boot_rom(vec![0; 0x4000]).is_err());
}
