//! Reading the cylinders past the 80 that AmigaDOS formats.
//!
//! The drive's head goes on past cylinder 79, and disks were written there.
//! These tests step the head through CIA-B and read by disk DMA, as software
//! on the machine would.

#[allow(dead_code)]
mod support;
use emu198x_peripheral_commodore_amiga_floppy::mfm::decode_mfm_track;
use emu198x_peripheral_commodore_amiga_floppy::{Adf, DD, DD_82};
#[allow(unused_imports)]
use support::*;

const BUFFER: u32 = 0x0001_0000;

fn halt_rom() -> Vec<u8> {
    let mut rom = vec![0u8; 512 * 1024];
    rom[0..4].copy_from_slice(&0x0008_0000u32.to_be_bytes());
    rom[4..8].copy_from_slice(&0x00F8_0008u32.to_be_bytes());
    rom[8] = 0x60; // BRA.S to itself
    rom[9] = 0xFE;
    rom
}

/// Step an inserted disk to `cylinder`, and read `words` words by disk DMA.
/// Returns them, or `None` if the read never finished.
fn read_cylinder(disk: Vec<u8>, cylinder: u32, words: u16) -> Option<Vec<u16>> {
    let mut amiga = AmigaOcs::new(halt_rom());
    // Clear OVL, so that chip RAM is at the bottom of memory.
    amiga.poke_byte(0x00BF_E201, 0x03);
    amiga.poke_byte(0x00BF_E001, 0x00);
    amiga.insert_adf(Adf::from_bytes(disk).expect("valid ADF"));

    // Motor on, DF0 selected, lower head, stepping inward.
    amiga.poke_byte(0x00BF_D100, 0x75);
    amiga.poke_byte(0x00BF_D300, 0xFF);
    for _ in 0..cylinder {
        amiga.poke_byte(0x00BF_D100, 0x74);
        amiga.poke_byte(0x00BF_D100, 0x75);
    }
    assert_eq!(amiga.drive().cylinder(), cylinder);
    for _ in 0..40_000_000u32 {
        if amiga.drive().read_data_available() {
            break;
        }
        amiga.tick();
    }
    assert!(amiga.drive().read_data_available(), "the motor spins up");

    amiga.poke_word(0x00DF_F09C, 0x0002);
    amiga.poke_word(0x00DF_F020, (BUFFER >> 16) as u16);
    amiga.poke_word(0x00DF_F022, BUFFER as u16);
    amiga.poke_word(0x00DF_F096, 0x8000 | 0x0200 | 0x0010);
    amiga.poke_word(0x00DF_F024, 0x8000 | words);
    amiga.poke_word(0x00DF_F024, 0x8000 | words);
    for _ in 0..20_000_000u32 {
        if amiga.intreq() & 0x0002 != 0 {
            return Some(
                (0..u32::from(words))
                    .map(|n| amiga.memory().read_chip_ram_word(BUFFER + n * 2))
                    .collect(),
            );
        }
        amiga.tick();
    }
    None
}

#[test]
fn the_last_cylinder_of_an_82_cylinder_disk_can_be_read() {
    let mut disk = vec![0; DD_82.len()];
    disk[DD.len()..].fill(0xA7);
    let words = read_cylinder(disk, 81, 12_000).expect("the read finishes");
    let sectors = decode_mfm_track(&words);
    assert!(!sectors.is_empty());
    for sector in &sectors {
        assert_eq!(sector.track, 81 * 2);
        assert!(sector.data.iter().all(|&b| b == 0xA7));
    }
}

#[test]
fn a_read_past_the_end_of_an_ordinary_disk_finishes_without_sectors() {
    let words = read_cylinder(vec![0; DD.len()], 81, 12_000).expect("the read finishes");
    assert!(decode_mfm_track(&words).is_empty());
}
