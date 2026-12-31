//! What an A500 reads from expansion memory that is not there.
//!
//! vAmigaTS `Memory/Ram/uninit` reads `$200000` onwards with no Fast RAM
//! fitted. Photographs of an A500 show the program's own prefetch: colour $180
//! in `uninit1`, whose prefetch is $0180, and $3A3C in `uninit2`. The first two tests run the reads those
//! programs make.

#[allow(dead_code)]
mod support;
#[allow(unused_imports)]
use support::*;

use common_commodore_amiga_ocs::{Configuration, CpuModel, OcsCore, RamConfig};

const CHIP_PROGRAM: u32 = 0x1000;
const BRA_SELF: u16 = 0x60FE;

/// A machine whose ROM turns the overlay off and jumps to `code` in chip RAM,
/// or holds `code` itself.
fn machine<C: Configuration>(code: &[u16], in_rom: bool, ram: RamConfig) -> OcsCore<C> {
    let mut program: Vec<u16> = vec![
        0x13FC, 0x0003, 0x00BF, 0xE201, // MOVE.B #3,$BFE201
        0x13FC, 0x0002, 0x00BF, 0xE001, // MOVE.B #2,$BFE001: OVL off
        0x43F9, 0x00DF, 0xF000, // LEA $DFF000,A1
        0x45F9, 0x0020, 0x0000, // LEA $200000,A2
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
    let mut amiga = OcsCore::<C>::with_ram_config(rom, ram);
    for (index, word) in code.iter().enumerate() {
        amiga.poke_word(CHIP_PROGRAM + index as u32 * 2, *word);
    }
    amiga
}

fn settle<C: Configuration>(amiga: &mut OcsCore<C>) {
    for _ in 0..4_000 {
        amiga.tick();
    }
    assert!(!amiga.memory().overlay());
}

/// D0 after an A500 rev 6A runs `code` from chip RAM.
fn d0(code: &[u16]) -> u32 {
    let mut amiga = machine::<FatPal>(code, false, RamConfig::bare());
    settle(&mut amiga);
    amiga.cpu().regs.d[0]
}

#[test]
fn uninit1_copies_its_own_extension_word_to_color00() {
    // MOVE.W (A2)+,$180(A1), from the first word to the last the photograph
    // covers.
    let code = [
        0x363C, 0x0DAC, // MOVE.W #3500,D3
        0x335A, 0x0180, // MOVE.W (A2)+,$180(A1)
        0x51CB, 0xFFFA, // DBRA D3
        BRA_SELF,
    ];
    let mut amiga = machine::<FatPal>(&code, false, RamConfig::bare());
    settle(&mut amiga);
    assert_eq!(amiga.color(0), 0x0180);
    for _ in 0..500_000 {
        amiga.tick();
        assert_eq!(amiga.color(0), 0x0180);
    }
    assert_eq!(amiga.cpu().regs.a[2], 0x0020_0000 + 3501 * 2);
}

#[test]
fn uninit2_reads_the_opcode_after_the_read() {
    // MOVE.W $200000,D0 and MOVE.W #$FF0,D5
    let code = [0x3039, 0x0020, 0x0000, 0x3A3C, 0x0FF0, BRA_SELF];
    assert_eq!(d0(&code) & 0xFFFF, 0x3A3C);
}

#[test]
fn byte_reads_take_their_own_half_and_a_longword_repeats_the_word() {
    // MOVE.B (A2),D0
    assert_eq!(d0(&[0x7000, 0x1012, 0x3A3C, 0x0FF0, BRA_SELF]), 0x3A);
    // MOVE.B 1(A2),D0
    assert_eq!(
        d0(&[0x7000, 0x102A, 0x0001, 0x3A3C, 0x0FF0, BRA_SELF]),
        0x3C
    );
    // MOVE.L (A2),D0
    assert_eq!(d0(&[0x2012, 0x3A3C, 0x0FF0, BRA_SELF]), 0x3A3C_3A3C);
}

/// `MOVE.W addr,D0`, `MOVE.W #$FF0,D5`.
fn read_code(addr: u32) -> [u16; 6] {
    [
        0x3039,
        (addr >> 16) as u16,
        addr as u16,
        0x3A3C,
        0x0FF0,
        BRA_SELF,
    ]
}

#[test]
fn only_empty_expansion_memory_returns_the_prefetch() {
    for (addr, expected) in [
        (0x0020_0000, 0x3A3C),
        (0x009F_FFFE, 0x3A3C),
        (0x00D8_0000, 0xFFFF),
        (0x00E8_0000, 0xFFFF),
        (0x00F0_0000, 0xFFFF),
        // Chip RAM and its image above the fitted 512K.
        (0x0000_1006, 0x3A3C),
        (0x0010_0000, 0x0000),
    ] {
        assert_eq!(d0(&read_code(addr)) & 0xFFFF, expected, "{addr:06X}");
    }
}

#[test]
fn dma_on_the_chip_bus_does_not_change_the_word() {
    // Fetch bitplanes full of $5AA5 throughout, and read for ever.
    // MOVE.W (A2),D0; CMP.W #$B07C,D0; BEQ back; count the others in D1.
    let code = [
        0x7200, // MOVEQ #0,D1
        0x3012, // MOVE.W (A2),D0
        0xB07C, 0xB07C, // CMP.W #$B07C,D0
        0x67F8, // BEQ back to the read
        0x5281, // ADDQ.L #1,D1
        0x60F4, // BRA back to the read
    ];
    let mut amiga = machine::<FatPal>(&code, false, RamConfig::bare());
    for addr in (0x8000..0x4_0000).step_by(2) {
        amiga.poke_word(addr, 0x5AA5);
    }
    for (register, value) in [
        (0x0E0, 0),
        (0x0E2, 0x8000),
        (0x0E4, 0),
        (0x0E6, 0x8000),
        (0x092, 0x0038),
        (0x094, 0x00D0),
        (0x08E, 0x2C81),
        (0x090, 0x2CC1),
        (0x100, 0x2200),
        (0x096, 0x8300),
    ] {
        amiga.poke_word(0x00DF_F000 + register, value);
    }
    settle(&mut amiga);
    let mut fetched = false;
    for _ in 0..200_000 {
        amiga.tick();
        fetched |= amiga.memory().last_bus_value() == 0x5AA5;
    }
    assert!(fetched, "the bitplanes must use the chip bus");
    assert_eq!(amiga.cpu().regs.d[0] & 0xFFFF, 0xB07C);
    assert_eq!(amiga.cpu().regs.d[1], 0, "reads that saw something else");
}

#[test]
fn configurations_without_evidence_still_read_all_ones() {
    fn read<C: Configuration>(in_rom: bool, cpu: CpuModel) -> u32 {
        let mut amiga = machine::<C>(&read_code(0x0020_0000), in_rom, RamConfig::bare());
        if cpu == CpuModel::M68010 {
            amiga.fit_mc68010();
        }
        settle(&mut amiga);
        amiga.cpu().regs.d[0] & 0xFFFF
    }
    assert_eq!(read::<FatPal>(false, CpuModel::M68000), 0x3A3C);
    assert_eq!(read::<Pal>(false, CpuModel::M68000), 0x3A3C);
    assert_eq!(read::<FatPal>(true, CpuModel::M68000), 0xFFFF, "ROM");
    assert_eq!(read::<FatPal>(false, CpuModel::M68010), 0xFFFF, "68010");
    assert_eq!(read::<A2000Pal>(false, CpuModel::M68000), 0xFFFF, "A2000");
}

#[test]
fn fitted_fast_ram_answers_only_where_it_was_mapped() {
    // Configure a 64K board at $200000, write to it, and read it and the
    // empty space after it.
    let code = [
        0x33FC, 0x0000, 0x00E8, 0x004A, // MOVE.W #0,$E8004A
        0x33FC, 0x2000, 0x00E8, 0x0048, // MOVE.W #$2000,$E80048
        0x34BC, 0x1234, // MOVE.W #$1234,(A2)
        0x3012, // MOVE.W (A2),D0
        0x3239, 0x0021, 0x0000, // MOVE.W $210000,D1
        0x3A3C, 0x0FF0, BRA_SELF,
    ];
    let ram = RamConfig {
        fast_kb: 64,
        ..RamConfig::bare()
    };
    let mut amiga = machine::<FatPal>(&code, false, ram);
    settle(&mut amiga);
    assert_eq!(amiga.cpu().regs.d[0] & 0xFFFF, 0x1234);
    assert_eq!(amiga.cpu().regs.d[1] & 0xFFFF, 0x3A3C);
}

#[test]
fn a_debugger_peek_changes_nothing() {
    let mut amiga = machine::<FatPal>(&[0x3012, 0x60FC], false, RamConfig::bare());
    settle(&mut amiga);
    let before = postcard::to_allocvec(&amiga.snapshot_state()).expect("save");
    assert_eq!(amiga.read_word(0x0020_0000), 0xFFFF);
    assert_eq!(amiga.read_long(0x0020_0000), 0xFFFF_FFFF);
    let after = postcard::to_allocvec(&amiga.snapshot_state()).expect("save");
    assert!(before == after, "peeking must not change the machine");
}

#[test]
fn a_restored_save_and_a_reset_read_the_same_word() {
    // CLR.W D0, MOVE.W (A2),D0 and branch back, for ever.
    let code = [0x4240, 0x3012, 0x60FA];
    let mut amiga = machine::<FatPal>(&code, false, RamConfig::bare());
    settle(&mut amiga);
    // Save at every point of the loop, including during the read.
    for _ in 0..60 {
        amiga.tick();
        let saved = postcard::to_allocvec(&amiga.snapshot_state()).expect("save");
        let mut restored = machine::<FatPal>(&code, false, RamConfig::bare());
        restored
            .restore_snapshot_state(postcard::from_bytes(&saved).expect("load"))
            .expect("restore");
        let mut original =
            OcsCore::<FatPal>::with_ram_config(vec![0; 512 * 1024], RamConfig::bare());
        original
            .restore_snapshot_state(amiga.snapshot_state())
            .expect("restore");
        let mut seen = false;
        for _ in 0..80 {
            restored.tick();
            original.tick();
            assert_eq!(restored.cpu().regs.d[0], original.cpu().regs.d[0]);
            seen |= restored.cpu().regs.d[0] & 0xFFFF == 0x60FA;
        }
        assert!(seen, "the restored machine must read the prefetch");
    }

    // RESET, with its delay, then the read.
    let after_reset = [0x4E70, 0x3012, BRA_SELF];
    let mut amiga = machine::<FatPal>(&after_reset, false, RamConfig::bare());
    for _ in 0..4_000 {
        amiga.tick();
    }
    // RESET brings the overlay back, and with it the ROM over $200000. The
    // ROM is not empty expansion memory.
    assert!(amiga.memory().overlay());
    assert_ne!(amiga.cpu().regs.d[0] & 0xFFFF, u32::from(BRA_SELF));
}
