//! Clocks per instruction when the code is in the instruction cache.

use motorola_68000::bus::{BusStatus, DataPortSize};
use motorola_68000::cpu::State;
use motorola_68020::Cpu68020;

const PC: u32 = 0x1000;
const LOOPS: u16 = 4;
// Memory answers in time for the third clock of each cycle.

/// Clocks for one pass of a cached `DBF` loop holding `body`.
fn pass(body: &[u16]) -> u32 {
    let mut code = body.to_vec();
    code.extend([0x51CF, (-(body.len() as i16 * 2) - 2) as u16]); // DBF D7
    assert!(code.len() <= 120, "the loop must fit the 256-byte cache");
    let word = |addr: u32| {
        let index = addr.wrapping_sub(PC) as usize / 2;
        code.get(index).copied().unwrap_or(0x4E71)
    };
    let mut cpu = Cpu68020::new();
    cpu.regs.sr |= 0x2000;
    cpu.regs.cacr = 1;
    cpu.regs.d[7] = u32::from(LOOPS);
    cpu.regs.a[0] = 0x2000;
    cpu.regs.pc = PC + 4;
    cpu.setup_prefetch(word(PC), word(PC + 2));
    let (mut clocks, mut at) = (0, Vec::new());
    for _ in 0..200_000 {
        cpu.bus_status = match &cpu.state {
            State::BusCycle {
                addr, cycle_count, ..
            } if *cycle_count >= 2 => BusStatus::ReadySized {
                data: u32::from(word(*addr & !3)) << 16 | u32::from(word((*addr & !3) + 2)),
                port: DataPortSize::Long,
            },
            _ => BusStatus::Wait,
        };
        let count = cpu.regs.d[7];
        cpu.tick();
        clocks += 1;
        if cpu.regs.d[7] != count {
            at.push(clocks);
            if at.len() == usize::from(LOOPS) {
                let n = at.len();
                return at[n - 1] - at[n - 2];
            }
        }
    }
    panic!("the loop did not finish");
}

/// Clocks one instruction adds to a cached loop.
fn clocks(instruction: &[u16]) -> f32 {
    let copies = |n: usize| instruction.repeat(n);
    (pass(&copies(16)) - pass(&copies(8))) as f32 / 8.0
}

/// The "cache case" column of the MC68020 User's Manual, section 8.2.
#[test]
fn cached_instructions_take_the_manuals_clocks() {
    assert_eq!(pass(&[]), 6, "DBF taken");
    let mut wrong = Vec::new();
    for (name, words, manual) in [
        ("NOP", &[0x4E71][..], 2.0),
        ("MOVEQ #1,D0", &[0x7001], 2.0),
        ("MOVE.L D1,D0", &[0x2001], 2.0),
        ("ADDQ.L #1,D0", &[0x5280], 2.0),
        ("ADD.L D1,D0", &[0xD081], 2.0),
        ("CMPA.L D0,A1", &[0xB3C0], 4.0),
        ("AND.L D1,D0", &[0xC081], 2.0),
        ("ADDX.L D1,D0", &[0xD181], 2.0),
        ("ABCD D1,D0", &[0xC101], 4.0),
        ("TST.L D0", &[0x4A80], 2.0),
        ("CLR.L D0", &[0x4280], 2.0),
        ("NOT.L D0", &[0x4680], 2.0),
        ("SWAP D0", &[0x4840], 4.0),
        ("EXT.L D0", &[0x48C0], 4.0),
        ("EXG D0,D1", &[0xC141], 2.0),
        ("LSR.L #1,D0", &[0xE288], 4.0),
        ("LSR.L D1,D0", &[0xE2A8], 6.0),
        ("ASL.L #1,D0", &[0xE380], 8.0),
        ("ASR.L #1,D0", &[0xE280], 6.0),
        ("ROL.L #1,D0", &[0xE398], 8.0),
        ("ROXL.L #1,D0", &[0xE390], 12.0),
        ("BTST #1,D0", &[0x0800, 1], 4.0),
        ("ADDI.L #1,D0", &[0x0680, 0, 1], 6.0),
        ("ADD.W #1,D0", &[0xD07C, 1], 4.0),
        ("LEA (A0),A1", &[0x43D0], 4.0),
        ("LEA (2,A0),A1", &[0x43E8, 2], 4.0),
        ("LEA (0,A0,D0.W),A1", &[0x43F0, 0], 6.0),
        ("MULU.W D1,D0", &[0xC0C1], 27.0),
        ("DIVU.W #3,D0", &[0x80FC, 3], 46.0),
        ("DIVS.W #3,D0", &[0x81FC, 3], 58.0),
        ("ST D0", &[0x50C0], 4.0),
        ("BRA.W next", &[0x6000, 2], 6.0),
        ("BCS.B next, not taken", &[0x6502], 4.0),
        ("ORI #0,CCR", &[0x003C, 0], 12.0),
        ("BFEXTU D0{0:8},D1", &[0xE9C0, 0x1008], 8.0),
        ("MOVE.L (A0),D0", &[0x2010], 6.0),
        ("MOVE.L (4,A0),D0", &[0x2028, 4], 7.0),
        ("MOVE.L D0,(A0)", &[0x2080], 4.0),
        ("ADD.L D0,(A0)", &[0xD190], 8.0),
        ("BTST #1,(A0)", &[0x0810, 1], 8.0),
        ("JMP (2,PC)", &[0x4EFA, 2], 8.0),
        ("JSR (2,PC)", &[0x4EBA, 2], 9.0),
        ("TRAPV, no trap", &[0x4E76], 4.0),
        ("TRAPF", &[0x51FC], 4.0),
        ("TRAPF.W #0", &[0x51FA, 0], 6.0),
        ("TRAPF.L #0", &[0x51FB, 0, 0], 8.0),
        ("MULU.L D1,D0", &[0x4C01, 0x0000], 45.0),
        ("MULU.L (A0),D0", &[0x4C10, 0x0000], 47.0),
        ("MULU.L #3,D0", &[0x4C3C, 0x0000, 0, 3], 49.0),
        ("DIVU.L #3,D0", &[0x4C7C, 0x0000, 0, 3], 84.0),
        ("DIVS.L #3,D0", &[0x4C7C, 0x0800, 0, 3], 96.0),
        ("MOVE.W #1,(A0)", &[0x30BC, 1], 6.0),
        ("MOVE.W #1,(2,A0)", &[0x317C, 1, 2], 7.0),
        ("MOVE.L (A0),(A0)", &[0x2090], 7.0),
        ("MOVE.L D1,$2000.L", &[0x23C1, 0, 0x2000], 6.0),
        ("MOVE.L $2000.W,D1", &[0x2238, 0x2000], 6.0),
        ("MOVE.L $2000.L,D1", &[0x2239, 0, 0x2000], 6.0),
        ("MOVE.L (0,A0,D0.W),D1", &[0x2230, 0], 9.0),
        ("ADDQ.L #1,(A0)", &[0x5290], 8.0),
        ("CMPI.L #1,(A0)", &[0x0C90, 0, 1], 6.0),
        ("BSET #1,(A0)", &[0x08D0, 1], 8.0),
        ("ST (A0)", &[0x50D0], 8.0),
        ("TAS (A0)", &[0x4AD0], 14.0),
        ("LSR.W (A0)", &[0xE2D0], 9.0),
        ("PEA (A0)", &[0x4850], 7.0),
        ("CHK.W #-1,D0", &[0x41BC, 0x7FFF], 10.0),
        ("CMP2.L (A0),D0", &[0x04D0, 0], 22.0),
        ("CAS.L D0,D1,(A0) fail", &[0x0ED0, 0x0040], 14.0),
        ("CMPM.L (A0)+,(A1)+", &[0xB388], 9.0),
        ("PACK D0,D1,#0", &[0x8340, 0], 6.0),
        ("UNPK D0,D1,#0", &[0x8380, 0], 8.0),
        ("NBCD D0", &[0x4800], 6.0),
        ("MOVE USP,A0", &[0x4E69], 2.0),
        ("MOVE CCR,D0", &[0x42C0], 4.0),
        ("MOVE D0,CCR", &[0x44C0], 4.0),
        ("MOVE #$2700,SR", &[0x46FC, 0x2700], 10.0),
        ("MOVEC VBR,D0", &[0x4E7A, 0x0801], 6.0),
        ("MOVEM.L (A0),D0-D3", &[0x4CD0, 0x000F], 26.0),
        ("MOVEM.L D0-D3,(A0)", &[0x48D0, 0x000F], 18.0),
        ("MOVEP.W (0,A0),D0", &[0x0108, 0], 12.0),
        ("MOVEP.L D0,(0,A0)", &[0x01C8, 0], 17.0),
        ("BFINS D1,D0{0:8}", &[0xEFC0, 0x1008], 10.0),
        ("BFFFO D0{0:8},D1", &[0xEDC0, 0x1008], 18.0),
        ("BFEXTU (A0){0:8},D1", &[0xE9D0, 0x1008], 15.0),
    ] {
        let took = clocks(words);
        if (took - manual).abs() > f32::EPSILON {
            wrong.push(format!("{name}: {took}, manual {manual}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
