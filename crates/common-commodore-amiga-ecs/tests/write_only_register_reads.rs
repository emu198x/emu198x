//! What a program gets, and what it does, when it reads a write-only register.
//!
//! "Reading a write-only register will trash the register" (*Amiga Hardware
//! Reference Manual*, 1989). The register takes the word last moved on the chip
//! bus, and so does the CPU. A photograph of an A500 running vAmigaTS
//! `CPU/Timing/MOVE1/MOVE1W` shows COLOR00 turn $37C when the next opcode,
//! $337C, is the last word fetched.

#[allow(dead_code)]
mod support;
#[allow(unused_imports)]
use support::*;

const CHIP_PROGRAM: u32 = 0x1000;
const BRA_SELF: u16 = 0x60FE;

/// Seed COLOR00 with $0123 and COLOR01 with $0ABC, then run `code` with
/// `a0` = COLOR00, in chip RAM or in ROM.
fn run(code: &[u16], in_rom: bool, prepare: impl Fn(&mut AmigaEcs)) -> AmigaEcs {
    let mut program: Vec<u16> = vec![
        0x13FC, 0x0003, 0x00BF, 0xE201, // MOVE.B #3,$BFE201
        0x13FC, 0x0002, 0x00BF, 0xE001, // MOVE.B #2,$BFE001: OVL off
        0x41F9, 0x00DF, 0xF180, // LEA $DFF180,A0
        0x30BC, 0x0123, // MOVE.W #$0123,(A0)
        0x317C, 0x0ABC, 0x0002, // MOVE.W #$0ABC,2(A0)
    ];
    if in_rom {
        program.extend(code);
    } else {
        program.extend([0x4EF8, CHIP_PROGRAM as u16]); // JMP $1000.W
    }
    let mut rom = vec![0u8; 512 * 1024];
    rom[0..4].copy_from_slice(&0x0000_4000u32.to_be_bytes());
    rom[4..8].copy_from_slice(&0x00F8_0008u32.to_be_bytes());
    for (index, word) in program.iter().enumerate() {
        rom[8 + index * 2..10 + index * 2].copy_from_slice(&word.to_be_bytes());
    }
    let mut amiga = AmigaEcs::new(rom);
    for (index, word) in code.iter().enumerate() {
        amiga.poke_word(CHIP_PROGRAM + index as u32 * 2, *word);
    }
    prepare(&mut amiga);
    // Into the second frame, so that the Copper has restarted.
    for _ in 0..200_000 {
        amiga.tick();
    }
    assert!(!amiga.memory().overlay());
    amiga
}

#[test]
fn a_program_in_chip_ram_reads_its_own_prefetch() {
    // MOVE.W (A0),D0
    let amiga = run(&[0x3010, BRA_SELF], false, |_| {});
    assert_eq!(amiga.cpu().regs.d[0] & 0xFFFF, u32::from(BRA_SELF));
    assert_eq!(amiga.color(0), BRA_SELF & 0x0FFF);
    assert_eq!(amiga.color(1), 0x0ABC);
}

#[test]
fn a_byte_read_still_writes_the_whole_word() {
    // MOVE.B (A0),D0 and MOVE.B 1(A0),D0
    for (code, lane) in [
        (&[0x1010, BRA_SELF][..], 0x60),
        (&[0x1028, 0x0001, BRA_SELF][..], 0xFE),
    ] {
        let amiga = run(code, false, |_| {});
        assert_eq!(amiga.cpu().regs.d[0] & 0xFF, lane, "{code:04X?}");
        assert_eq!(amiga.color(0), BRA_SELF & 0x0FFF, "{code:04X?}");
    }
}

#[test]
fn a_program_in_rom_reads_the_last_chip_bus_word() {
    // The ROM's own words never reach the chip bus, so this is the last write.
    let amiga = run(&[0x3010, BRA_SELF], true, |_| {});
    assert_eq!(amiga.cpu().regs.d[0] & 0xFFFF, 0x0ABC);
    assert_eq!(amiga.color(0), 0x0ABC);
}

#[test]
fn a_program_in_rom_reads_what_dma_fetched() {
    // Read COLOR00 for ever. The Copper fetches a WAIT at the top of the frame.
    let amiga = run(&[0x3010, 0x60FC], true, |amiga| {
        amiga.poke_word(0x2000, 0xFFFF);
        amiga.poke_word(0x2002, 0xF5F4);
        amiga.poke_word(0x00DF_F080, 0);
        amiga.poke_word(0x00DF_F082, 0x2000);
        amiga.poke_word(0x00DF_F088, 0);
        amiga.poke_word(0x00DF_F096, 0x8280);
    });
    assert_eq!(amiga.cpu().regs.d[0] & 0xFFFF, 0xF5F4);
    assert_eq!(amiga.color(0), 0x05F4);
}
