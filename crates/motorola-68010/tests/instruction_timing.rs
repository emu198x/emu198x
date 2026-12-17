//! How long each MC68010 instruction takes, and how many bus cycles it makes.
//!
//! The expected costs are printed in Motorola, *M68000 8-/16-/32-Bit
//! Microprocessors User's Manual*, ninth edition, section 9, and agree with
//! *MC68010/MC68012 16-/32-Bit Virtual Memory Microprocessors* (Advance
//! Information, 1985), section 7.2. Where the table gives an operation and an
//! address separately, the figure here is their sum.
//!
//! Photographs of an MC68010 in an Amiga 500, published with Dirk W.
//! Hoffmann's vAmigaTS, overrule the manual in these places. Each shows a
//! colour change whose position depends on the instruction's length, and the
//! printed time would move it by two pixels or more.
//!
//! | Instruction | Manual | Here | Photographs |
//! |---|---|---|---|
//! | `ADDQ.W`, `SUBQ.W` to An | 4 | 8 | ADDQ3w |
//! | `ADDA.L`, `SUBA.L` from a register or immediate | 6, 14 | 8, 16 | ADDA1l, ADDA2l |
//! | `CMP.L` from memory | 6+ | 4+ | CMP1l, CMP2l |
//! | `MOVE.L Rn,-(An)` | 14 | 12 | MOVE4L |
//! | `DIVS.W` | at most 122 | 118, or 120 if the dividend is negative | DIVS1 |
//!
//! No photograph covers a negative dividend. That figure, and the 8 and 16
//! clocks of a DIVU and DIVS that overflow, are from Moira, the processor core
//! of vAmiga, which matches the photographs everywhere else.
//!
//! The shorter MC68000 list below runs through the same code, so that a
//! mistake in the measurement cannot hide in the new numbers.

use std::collections::HashMap;

use motorola_68000::Cpu68000;
use motorola_68000::bus::BusStatus;
use motorola_68000::cpu::State;
use motorola_68010::Cpu68010;

const CODE: u32 = 0x4000;
const STACK: u32 = 0x8000;
const DATA: u32 = 0x2000;
const NOP: u16 = 0x4E71;

/// Run one instruction and return its cost as the manual prints it.
fn cost(mut cpu: Cpu68000, sr: u16, setup: fn(&mut Cpu68000), code: &[u16]) -> String {
    let mut mem: HashMap<u32, u16> = HashMap::new();
    mem.insert(CODE, NOP);
    for (i, &word) in code.iter().enumerate() {
        mem.insert(CODE + 2 + i as u32 * 2, word);
    }
    for a in 0..32 {
        mem.insert(DATA - 32 + a * 2, 0);
    }
    for a in 0..16 {
        mem.insert(STACK + a * 2, if a % 2 == 0 { 0 } else { 0x5000 });
    }
    for (i, word) in [0x2000, 0, 0x5000, 0].into_iter().enumerate() {
        mem.insert(STACK + 0x40 + i as u32 * 2, word);
    }
    cpu.regs.sr = sr;
    cpu.regs.ssp = STACK;
    cpu.regs.usp = 0x6000;
    cpu.regs.set_a(0, DATA);
    cpu.regs.set_a(1, DATA);
    setup(&mut cpu);
    cpu.regs.pc = CODE + 4;
    cpu.setup_prefetch(NOP, code[0]);
    // The NOPs on each side do nothing but prefetch, so the instruction runs
    // from the end of the first one's bus cycle to the start of the second's.
    let (mut began, mut next) = (None, None);
    let (mut reads, mut writes) = (0, 0);
    for clock in 0..400 {
        cpu.bus_status = BusStatus::Wait;
        let mut fetched = None;
        if let State::BusCycle {
            addr,
            is_read,
            data,
            cycle_count,
            ..
        } = cpu.state
            && cycle_count >= 3
        {
            if is_read {
                reads += 1;
                fetched = Some(addr);
            } else {
                writes += 1;
            }
            cpu.bus_status = BusStatus::Ready(if is_read {
                *mem.get(&addr).unwrap_or(&NOP)
            } else {
                mem.insert(addr, data.unwrap_or(0));
                0
            });
        }
        let start = cpu.instr_start_pc;
        cpu.tick();
        if start == CODE + 2 && cpu.instr_start_pc != start {
            next = Some(cpu.instr_start_pc);
        }
        match (began, fetched) {
            (None, Some(_)) => {
                began = Some(clock);
                (reads, writes) = (0, 0);
            }
            (Some(began), Some(addr)) if next.is_some_and(|next| addr == next + 4) => {
                return format!("{}({}/{writes})", clock - 4 - began, reads - 1);
            }
            _ => {}
        }
    }
    "never ended".to_string()
}

fn none(_: &mut Cpu68000) {}

type Row = (&'static str, u16, fn(&mut Cpu68000), Vec<u16>, &'static str);

/// Check every row, and report all the failures together.
fn check(new: fn() -> Cpu68000, rows: Vec<(String, Row)>) {
    let mut wrong = Vec::new();
    for (name, (_, sr, setup, mut code, want)) in rows {
        code.extend([NOP, NOP]);
        let got = cost(new(), sr, setup, &code);
        if got != want {
            wrong.push(format!("{name}: {got}, expected {want}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn named(rows: Vec<Row>) -> Vec<(String, Row)> {
    rows.into_iter()
        .map(|row| (row.0.to_string(), row))
        .collect()
}

#[test]
fn mc68010_instructions_take_the_documented_time() {
    let s = 0x2000;
    let z = 0x2004;
    let d16 = 0x10;
    let ix = 0x1000; // D1.W, displacement 0
    let w = DATA as u16;
    let rows: Vec<Row> = vec![
        ("Bcc.B not taken", z, none, vec![0x6602], "6(1/0)"),
        ("Bcc.W not taken", z, none, vec![0x6600, 2], "10(2/0)"),
        ("Bcc.B taken", s, none, vec![0x6602], "10(2/0)"),
        ("Bcc.W taken", s, none, vec![0x6600, 4], "10(2/0)"),
        ("BSR.B", s, none, vec![0x6102], "18(2/2)"),
        ("BSR.W", s, none, vec![0x6100, 4], "18(2/2)"),
        ("DBcc cc true", z, none, vec![0x57C8, 4], "10(2/0)"),
        (
            "DBcc taken",
            s,
            |c| c.regs.d[0] = 5,
            vec![0x51C8, 4],
            "10(2/0)",
        ),
        (
            "DBcc expired",
            s,
            |c| c.regs.d[0] = 0,
            vec![0x51C8, 4],
            "16(3/0)",
        ),
        ("ANDI CCR", s, none, vec![0x023C, 0], "16(2/0)"),
        ("ANDI SR", s, none, vec![0x027C, 0x2000], "16(2/0)"),
        ("ORI CCR", s, none, vec![0x003C, 0], "16(2/0)"),
        ("ORI SR", s, none, vec![0x007C, 0x2000], "16(2/0)"),
        ("EORI CCR", s, none, vec![0x0A3C, 0], "16(2/0)"),
        ("EORI SR", s, none, vec![0x0A7C, 0], "16(2/0)"),
        ("CHK D1,D0", s, |c| c.regs.d[1] = 5, vec![0x4181], "8(1/0)"),
        ("EXG", s, none, vec![0xC141], "6(1/0)"),
        ("EXT.W", s, none, vec![0x4880], "4(1/0)"),
        ("EXT.L", s, none, vec![0x48C0], "4(1/0)"),
        ("LINK", s, none, vec![0x4E50, 0], "16(2/2)"),
        ("UNLK", s, none, vec![0x4E58], "12(3/0)"),
        ("MOVE CCR,Dn", s, none, vec![0x42C0], "4(1/0)"),
        ("MOVE SR,Dn", s, none, vec![0x40C0], "4(1/0)"),
        ("MOVE Dn,CCR", s, none, vec![0x44C0], "12(2/0)"),
        (
            "MOVE Dn,SR",
            s,
            |c| c.regs.d[0] = 0x2000,
            vec![0x46C0],
            "12(2/0)",
        ),
        ("MOVE USP,A0", s, none, vec![0x4E68], "6(1/0)"),
        ("MOVE A0,USP", s, none, vec![0x4E60], "6(1/0)"),
        ("MOVEC VBR,D0", s, none, vec![0x4E7A, 0x0801], "12(2/0)"),
        ("MOVEC D0,VBR", s, none, vec![0x4E7B, 0x0801], "10(2/0)"),
        ("MOVEP.W r-m", s, none, vec![0x0188, 0], "16(2/2)"),
        ("MOVEP.L r-m", s, none, vec![0x01C8, 0], "24(2/4)"),
        ("MOVEP.W m-r", s, none, vec![0x0108, 0], "16(4/0)"),
        ("MOVEP.L m-r", s, none, vec![0x0148, 0], "24(6/0)"),
        ("RTD", s, none, vec![0x4E74, 0], "16(4/0)"),
        (
            "RTE short",
            s,
            |c| c.regs.ssp = STACK + 0x40,
            vec![0x4E73],
            "24(6/0)",
        ),
        (
            "RTR",
            s,
            |c| c.regs.ssp = STACK + 0x40,
            vec![0x4E77],
            "20(5/0)",
        ),
        ("RTS", s, none, vec![0x4E75], "16(4/0)"),
        ("SWAP", s, none, vec![0x4840], "4(1/0)"),
        ("TRAPV none", s, none, vec![0x4E76], "4(1/0)"),
        ("RESET", s, none, vec![0x4E70], "130(1/0)"),
        (
            "DIVU max",
            s,
            |c| {
                c.regs.d[0] = 0xFFFE_0001;
                c.regs.d[1] = 0xFFFF;
            },
            vec![0x80C1],
            "108(1/0)",
        ),
        (
            "DIVU zero",
            s,
            |c| {
                c.regs.d[0] = 0;
                c.regs.d[1] = 1;
            },
            vec![0x80C1],
            "108(1/0)",
        ),
        (
            "DIVS",
            s,
            |c| {
                c.regs.d[0] = 100;
                c.regs.d[1] = 7;
            },
            vec![0x81C1],
            "118(1/0)",
        ),
        (
            "DIVS neg",
            s,
            |c| {
                c.regs.d[0] = -100i32 as u32;
                c.regs.d[1] = 7;
            },
            vec![0x81C1],
            "120(1/0)",
        ),
        (
            "MULU max",
            s,
            |c| c.regs.d[1] = 0xFFFF,
            vec![0xC0C1],
            "40(1/0)",
        ),
        ("MULU zero", s, none, vec![0xC0C1], "40(1/0)"),
        (
            "MULS negative",
            s,
            |c| c.regs.d[1] = 0xFFFF,
            vec![0xC1C1],
            "42(1/0)",
        ),
        ("ADD.L D1,D0", s, none, vec![0xD081], "6(1/0)"),
        ("ADD.W D1,D0", s, none, vec![0xD041], "4(1/0)"),
        ("ADDA.W D1,A0", s, none, vec![0xD0C1], "8(1/0)"),
        ("ADDA.L D1,A0", s, none, vec![0xD1C1], "8(1/0)"),
        ("AND.L D1,D0", s, none, vec![0xC081], "6(1/0)"),
        ("OR.L D1,D0", s, none, vec![0x8081], "6(1/0)"),
        ("EOR.L D1,D0", s, none, vec![0xB380], "6(1/0)"),
        ("CMP.L D1,D0", s, none, vec![0xB081], "6(1/0)"),
        ("CMPA.W D1,A0", s, none, vec![0xB0C1], "6(1/0)"),
        ("SUB.L D1,D0", s, none, vec![0x9081], "6(1/0)"),
        ("ADD.L (A1),D0", s, none, vec![0xD091], "14(3/0)"),
        ("ADDA.L (A1),A0", s, none, vec![0xD1D1], "14(3/0)"),
        ("ADD.L D0,(A1)", s, none, vec![0xD191], "20(3/2)"),
        ("ADD.L #,D0", s, none, vec![0xD0BC, 0, 1], "14(3/0)"),
        ("ADDA.L #,A0", s, none, vec![0xD1FC, 0, 1], "16(3/0)"),
        ("ADDI.W D0", s, none, vec![0x0640, 1], "8(2/0)"),
        ("ADDI.L D0", s, none, vec![0x0680, 0, 1], "14(3/0)"),
        ("ANDI.L D0", s, none, vec![0x0280, 0, 1], "14(3/0)"),
        ("ORI.L D0", s, none, vec![0x0080, 0, 1], "14(3/0)"),
        ("EORI.L D0", s, none, vec![0x0A80, 0, 1], "14(3/0)"),
        ("SUBI.L D0", s, none, vec![0x0480, 0, 1], "14(3/0)"),
        ("CMPI.L D0", s, none, vec![0x0C80, 0, 1], "12(3/0)"),
        ("ADDI.L (A0)", s, none, vec![0x0690, 0, 1], "28(5/2)"),
        ("CMPI.L (A0)", s, none, vec![0x0C90, 0, 1], "20(5/0)"),
        ("ADDQ.W D0", s, none, vec![0x5240], "4(1/0)"),
        ("ADDQ.L D0", s, none, vec![0x5280], "8(1/0)"),
        ("ADDQ.W A0", s, none, vec![0x5248], "8(1/0)"),
        ("ADDQ.L A0", s, none, vec![0x5288], "8(1/0)"),
        ("SUBQ.W A0", s, none, vec![0x5348], "8(1/0)"),
        ("MOVEQ", s, none, vec![0x7000], "4(1/0)"),
        ("NBCD D0", s, none, vec![0x4800], "6(1/0)"),
        ("NBCD (A0)", s, none, vec![0x4810], "12(2/1)"),
        ("NEG.L D0", s, none, vec![0x4480], "6(1/0)"),
        ("NOT.L D0", s, none, vec![0x4680], "6(1/0)"),
        ("NEGX.L D0", s, none, vec![0x4080], "6(1/0)"),
        ("NEG.W (A0)", s, none, vec![0x4450], "12(2/1)"),
        ("TST.W D0", s, none, vec![0x4A40], "4(1/0)"),
        ("TST.L (A0)", s, none, vec![0x4A90], "12(3/0)"),
        ("ST D0", s, none, vec![0x50C0], "4(1/0)"),
        ("SF D0", s, none, vec![0x51C0], "4(1/0)"),
        ("TAS D0", s, none, vec![0x4AC0], "4(1/0)"),
        ("LSL.W #1,D0", s, none, vec![0xE348], "8(1/0)"),
        ("LSL.L #1,D0", s, none, vec![0xE388], "10(1/0)"),
        ("LSL.W (A0)", s, none, vec![0xE3D0], "12(2/1)"),
        (
            "BCHG D1,D0 hi",
            s,
            |c| c.regs.d[1] = 20,
            vec![0x0340],
            "8(1/0)",
        ),
        (
            "BCLR D1,D0 hi",
            s,
            |c| c.regs.d[1] = 20,
            vec![0x0380],
            "10(1/0)",
        ),
        (
            "BSET D1,D0 hi",
            s,
            |c| c.regs.d[1] = 20,
            vec![0x03C0],
            "8(1/0)",
        ),
        ("BTST D1,D0", s, none, vec![0x0300], "6(1/0)"),
        ("BCHG #20,D0", s, none, vec![0x0840, 20], "12(2/0)"),
        ("BCLR #20,D0", s, none, vec![0x0880, 20], "14(2/0)"),
        ("BTST #,D0", s, none, vec![0x0800, 1], "10(2/0)"),
        ("BCHG D1,(A0)", s, none, vec![0x0350], "12(2/1)"),
        ("BCLR D1,(A0)", s, none, vec![0x0390], "14(2/1)"),
        ("BSET D1,(A0)", s, none, vec![0x03D0], "12(2/1)"),
        ("BTST D1,(A0)", s, none, vec![0x0310], "8(2/0)"),
        ("BCHG #,(A0)", s, none, vec![0x0850, 1], "16(3/1)"),
        ("BCLR #,(A0)", s, none, vec![0x0890, 1], "18(3/1)"),
        ("BTST #,(A0)", s, none, vec![0x0810, 1], "12(3/0)"),
        ("ADDX.W", s, none, vec![0xD141], "4(1/0)"),
        ("ADDX.L", s, none, vec![0xD181], "6(1/0)"),
        ("ADDX.W m", s, none, vec![0xD149], "18(3/1)"),
        ("ADDX.L m", s, none, vec![0xD189], "30(5/2)"),
        ("CMPM.W", s, none, vec![0xB149], "12(3/0)"),
        ("CMPM.L", s, none, vec![0xB189], "20(5/0)"),
        ("ABCD", s, none, vec![0xC101], "6(1/0)"),
        ("ABCD m", s, none, vec![0xC109], "18(3/1)"),
        ("MOVE.L D0,-(A0)", s, none, vec![0x2100], "12(1/2)"),
        ("MOVE.L (A1),-(A0)", s, none, vec![0x2111], "20(3/2)"),
        ("MOVE.W D0,-(A0)", s, none, vec![0x3100], "8(1/1)"),
        ("MOVE.L (A1),(A0)", s, none, vec![0x2091], "20(3/2)"),
    ];
    // Memory operands: the operation's own time plus the address's.
    let modes: [(&str, u16, Vec<u16>); 7] = [
        ("(A0)", 0o20, vec![]),
        ("(A0)+", 0o30, vec![]),
        ("-(A0)", 0o40, vec![]),
        ("d16(A0)", 0o50, vec![d16]),
        ("d8(A0,D1)", 0o60, vec![ix]),
        ("abs.W", 0o70, vec![w]),
        ("abs.L", 0o71, vec![0, w]),
    ];
    let per: &[(&str, u16, &[u16], [&'static str; 7])] = &[
        (
            "CLR.W",
            0x4240,
            &[],
            [
                "8(1/1)", "8(1/1)", "10(1/1)", "12(2/1)", "16(2/1)", "12(2/1)", "16(3/1)",
            ],
        ),
        (
            "CLR.L",
            0x4280,
            &[],
            [
                "12(1/2)", "12(1/2)", "14(1/2)", "16(2/2)", "20(2/2)", "16(2/2)", "20(3/2)",
            ],
        ),
        (
            "ST",
            0x50C0,
            &[],
            [
                "10(1/1)", "12(1/1)", "12(1/1)", "12(2/1)", "16(2/1)", "12(2/1)", "16(3/1)",
            ],
        ),
        (
            "SF",
            0x51C0,
            &[],
            [
                "10(1/1)", "12(1/1)", "12(1/1)", "12(2/1)", "16(2/1)", "12(2/1)", "16(3/1)",
            ],
        ),
        (
            "TAS",
            0x4AC0,
            &[],
            [
                "16(2/1)", "18(2/1)", "18(2/1)", "18(3/1)", "22(3/1)", "18(3/1)", "22(4/1)",
            ],
        ),
        (
            "MOVE SR",
            0x40C0,
            &[],
            [
                "10(1/1)", "12(1/1)", "12(1/1)", "12(2/1)", "16(2/1)", "12(2/1)", "16(3/1)",
            ],
        ),
        (
            "MOVE CCR",
            0x42C0,
            &[],
            [
                "10(1/1)", "12(1/1)", "12(1/1)", "12(2/1)", "16(2/1)", "12(2/1)", "16(3/1)",
            ],
        ),
        (
            "MOVES.W m-r",
            0x0E40,
            &[0],
            [
                "18(3/0)", "20(3/0)", "20(3/0)", "20(4/0)", "24(4/0)", "20(4/0)", "24(5/0)",
            ],
        ),
        (
            "MOVES.L m-r",
            0x0E80,
            &[0],
            [
                "22(4/0)", "24(4/0)", "24(4/0)", "24(5/0)", "28(5/0)", "24(5/0)", "28(6/0)",
            ],
        ),
        (
            "MOVES.W r-m",
            0x0E40,
            &[0x800],
            [
                "18(2/1)", "20(2/1)", "20(2/1)", "20(3/1)", "24(3/1)", "20(3/1)", "24(4/1)",
            ],
        ),
        (
            "MOVES.L r-m",
            0x0E80,
            &[0x800],
            [
                "22(2/2)", "24(2/2)", "24(2/2)", "24(3/2)", "28(3/2)", "24(3/2)", "28(4/2)",
            ],
        ),
        (
            "ADD.W ea,D0",
            0xD040,
            &[],
            [
                "8(2/0)", "8(2/0)", "10(2/0)", "12(3/0)", "14(3/0)", "12(3/0)", "16(4/0)",
            ],
        ),
        (
            "CMP.L ea,D0",
            0xB080,
            &[],
            [
                "12(3/0)", "12(3/0)", "14(3/0)", "16(4/0)", "18(4/0)", "16(4/0)", "20(5/0)",
            ],
        ),
        (
            "CMPA.L ea,A1",
            0xB3C0,
            &[],
            [
                "14(3/0)", "14(3/0)", "16(3/0)", "18(4/0)", "20(4/0)", "18(4/0)", "22(5/0)",
            ],
        ),
        (
            "JMP",
            0x4EC0,
            &[],
            [
                "8(2/0)", "-", "-", "10(2/0)", "14(2/0)", "10(2/0)", "12(3/0)",
            ],
        ),
        (
            "JSR",
            0x4E80,
            &[],
            [
                "16(2/2)", "-", "-", "18(2/2)", "22(2/2)", "18(2/2)", "20(3/2)",
            ],
        ),
        (
            "LEA",
            0x43C0,
            &[],
            ["4(1/0)", "-", "-", "8(2/0)", "12(2/0)", "8(2/0)", "12(3/0)"],
        ),
        (
            "PEA",
            0x4840,
            &[],
            [
                "12(1/2)", "-", "-", "16(2/2)", "20(2/2)", "16(2/2)", "20(3/2)",
            ],
        ),
        (
            "MOVEM.W 2 m-r",
            0x4C80,
            &[0x000C],
            [
                "20(5/0)", "20(5/0)", "-", "24(6/0)", "26(6/0)", "24(6/0)", "28(7/0)",
            ],
        ),
        (
            "MOVEM.L 2 m-r",
            0x4CC0,
            &[0x000C],
            [
                "28(7/0)", "28(7/0)", "-", "32(8/0)", "34(8/0)", "32(8/0)", "36(9/0)",
            ],
        ),
        (
            "MOVEM.W 2 r-m",
            0x4880,
            &[0x0030],
            [
                "16(2/2)", "-", "16(2/2)", "20(3/2)", "22(3/2)", "20(3/2)", "24(4/2)",
            ],
        ),
        (
            "MOVEM.L 2 r-m",
            0x48C0,
            &[0x0030],
            [
                "24(2/4)", "-", "24(2/4)", "28(3/4)", "30(3/4)", "28(3/4)", "32(4/4)",
            ],
        ),
    ];
    let mut rows = named(rows);
    for (name, op, ext, want) in per {
        for ((mode, bits, words), &want) in modes.iter().zip(want) {
            if want == "-" {
                continue;
            }
            let mut code = vec![op | bits];
            code.extend_from_slice(ext);
            code.extend_from_slice(words);
            rows.push((format!("{name} {mode}"), (name, s, none, code, want)));
        }
    }
    check(|| Cpu68010::new().into_inner(), rows);
}

/// Section 8 of the same manual, for instructions the MC68010 changed.
#[test]
fn mc68000_instructions_keep_their_own_time() {
    let (s, z) = (0x2000, 0x2004);
    check(
        Cpu68000::new,
        named(vec![
            ("Bcc.B not taken", z, none, vec![0x6602], "8(1/0)"),
            ("Bcc.W not taken", z, none, vec![0x6600, 2], "12(2/0)"),
            ("DBcc cc true", z, none, vec![0x57C8, 4], "12(2/0)"),
            ("DBcc expired", s, none, vec![0x51C8, 4], "14(3/0)"),
            ("ANDI CCR", s, none, vec![0x023C, 0], "20(3/0)"),
            ("CHK D1,D0", s, none, vec![0x4181], "10(1/0)"),
            ("MOVE SR,Dn", s, none, vec![0x40C0], "6(1/0)"),
            ("MOVE SR,(A0)", s, none, vec![0x40D0], "12(2/1)"),
            ("MOVE USP,A0", s, none, vec![0x4E68], "4(1/0)"),
            ("RESET", s, none, vec![0x4E70], "132(1/0)"),
            (
                "MULU max",
                s,
                |c| c.regs.d[1] = 0xFFFF,
                vec![0xC0C1],
                "70(1/0)",
            ),
            ("ADD.L D1,D0", s, none, vec![0xD081], "8(1/0)"),
            ("ADDI.L D0", s, none, vec![0x0680, 0, 1], "16(3/0)"),
            ("ADDX.L", s, none, vec![0xD181], "8(1/0)"),
            ("ST D0", s, none, vec![0x50C0], "6(1/0)"),
            ("ST (A0)", s, none, vec![0x50D0], "12(2/1)"),
            ("TAS (A0)", s, none, vec![0x4AD0], "14(2/1)"),
            ("BCLR D1,(A0)", s, none, vec![0x0390], "12(2/1)"),
            ("CLR.W (A0)", s, none, vec![0x4250], "12(2/1)"),
            ("CLR.L (A0)", s, none, vec![0x4290], "20(3/2)"),
            ("MOVE.L D0,-(A0)", s, none, vec![0x2100], "12(1/2)"),
        ]),
    );
}
