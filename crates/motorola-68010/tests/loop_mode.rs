//! How long each pass of an MC68010 loop takes, in loop mode and as it ends.
//!
//! A `DBcc` that branches back to a one-word instruction before it puts the
//! 68010 in loop mode, which fetches no instructions until the loop ends. The
//! expected costs are Motorola's, *MC68010/MC68012 16-/32-Bit Virtual Memory
//! Microprocessors* (Advance Information, 1985), Tables 7-6, 7-8, 7-10, 7-14,
//! 7-16 and 7-20. Each covers a whole pass, the looped instruction and the
//! `DBcc` together, in three cases: the loop continues, the condition ends it,
//! or the count runs out.
//!
//! Each loop here runs five passes. The first is an ordinary pass. Its `DBcc`
//! fetches the looped instruction and the `DBcc` again, which enters loop
//! mode, so the second pass includes one more fetch. The third and fourth
//! continue in loop mode; the fifth ends it.
//!
//! A pass is timed from the start of the looped instruction, and the last one
//! ends with the refill: the two words after the loop. Outside loop mode the looped
//! instruction's start also fetches the word after it, which the data sheet
//! counts in the pass before, so there a pass reads 4(1/0) more than the
//! manual's sum.

use std::collections::HashMap;

use motorola_68000::Cpu68000;
use motorola_68000::bus::BusStatus;
use motorola_68000::cpu::State;
use motorola_68010::Cpu68010;

const CODE: u32 = 0x4000;
const LOOP: u32 = CODE + 2;
const AFTER: u32 = LOOP + 6;
const DATA: u32 = 0x2000;
const NOP: u16 = 0x4E71;
/// `DBF D0`: the count alone ends the loop.
const DBF: u16 = 0x51C8;
/// `DBNE D0`: the loop also ends when the looped instruction clears Z.
const DBNE: u16 = 0x56C8;
/// `DBEQ D0`.
const DBEQ: u16 = 0x57C8;

/// The cost of each pass, as the data sheet prints it.
#[derive(Debug, PartialEq, Eq)]
struct Passes {
    /// Passes three and four: the loop continues in loop mode.
    continued: Vec<String>,
    /// Pass five, to the end of the refill after the loop.
    last: String,
}

/// Run `looped` in a five-pass loop closed by `dbcc`.
fn passes(mut cpu: Cpu68000, looped: u16, dbcc: u16, setup: &dyn Fn(&mut Cpu68000)) -> Passes {
    passes_in(&mut cpu, &mut HashMap::new(), looped, dbcc, setup)
}

fn passes_in(
    cpu: &mut Cpu68000,
    mem: &mut HashMap<u32, u16>,
    looped: u16,
    dbcc: u16,
    setup: &dyn Fn(&mut Cpu68000),
) -> Passes {
    let code = [NOP, looped, dbcc, 0xFFFC, NOP, NOP, NOP];
    for (i, word) in code.into_iter().enumerate() {
        mem.insert(CODE + i as u32 * 2, word);
    }
    cpu.regs.sr = 0x2700;
    cpu.regs.ssp = 0x8000;
    cpu.regs.d[0] = 4;
    cpu.regs.set_a(4, DATA);
    cpu.regs.set_a(5, DATA + 0x100);
    setup(cpu);
    cpu.regs.pc = CODE + 4;
    cpu.setup_prefetch(NOP, looped);

    let mut starts = Vec::new();
    let (mut reads, mut writes) = (0u32, 0u32);
    for clock in 0u64..2000 {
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
                *mem.get(&addr).unwrap_or(&0)
            } else {
                mem.insert(addr, data.unwrap_or(0));
                0
            });
        }
        let before = cpu.instr_start_pc;
        cpu.tick();
        if cpu.instr_start_pc == LOOP && before != LOOP {
            starts.push((clock, reads, writes));
        }
        if fetched == Some(AFTER + 2) {
            let cost = |from: (u64, u32, u32), to: (u64, u32, u32)| {
                format!("{}({}/{})", to.0 - from.0, to.1 - from.1, to.2 - from.2)
            };
            assert_eq!(starts.len(), 5, "five passes");
            return Passes {
                continued: vec![cost(starts[2], starts[3]), cost(starts[3], starts[4])],
                last: cost(starts[4], (clock + 1, reads, writes)),
            };
        }
    }
    panic!("the loop never ended");
}

fn mc68010() -> Cpu68000 {
    Cpu68010::new().into_inner()
}

/// One loop: a name, the looped instruction, and the data sheet's continued
/// and count-expired costs.
type Row = (&'static str, u16, &'static str, &'static str);

/// Check every row with `DBF D0`, and report all the failures together.
fn check(new: fn() -> Cpu68000, rows: &[Row]) {
    let mut wrong = Vec::new();
    for &(name, opcode, continued, expired) in rows {
        let got = passes(new(), opcode, DBF, &|_| {});
        let want = Passes {
            continued: vec![continued.to_string(); 2],
            last: expired.to_string(),
        };
        if got != want {
            wrong.push(format!(
                "{name}: {:?} then {}, expected {continued} then {expired}",
                got.continued, got.last
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_measurement_gives_the_68000_times_outside_loop_mode() {
    // MOVE.W (A4)+,(A5)+ is 12(2/1); DBcc is 10(2/0) when it branches and
    // 14(3/0) when the count runs out. The last pass also reads the word after
    // the looped instruction.
    check(
        Cpu68000::new,
        &[
            ("MOVE.W (A4)+,(A5)+", 0x3ADC, "22(4/1)", "30(6/1)"),
            ("TST.W (A5)", 0x4A55, "18(4/0)", "26(6/0)"),
        ],
    );
}

#[test]
fn mc68010_loops_take_the_documented_time() {
    check(
        mc68010,
        &[
            // Table 7-6: MOVE.B and MOVE.W.
            ("MOVE.W D1,(A5)", 0x3A81, "10(0/1)", "16(2/1)"),
            ("MOVE.W D1,(A5)+", 0x3AC1, "10(0/1)", "16(2/1)"),
            ("MOVE.W A1,(A5)", 0x3A89, "10(0/1)", "16(2/1)"),
            ("MOVE.B D1,(A5)+", 0x1AC1, "10(0/1)", "16(2/1)"),
            ("MOVE.W (A4),(A5)", 0x3A94, "14(1/1)", "18(3/1)"),
            ("MOVE.W (A4)+,(A5)+", 0x3ADC, "14(1/1)", "18(3/1)"),
            ("MOVE.W (A4),-(A5)", 0x3B14, "16(1/1)", "20(3/1)"),
            ("MOVE.B (A4)+,-(A5)", 0x1B1C, "16(1/1)", "20(3/1)"),
            ("MOVE.W -(A4),(A5)", 0x3AA4, "16(1/1)", "20(3/1)"),
            ("MOVE.W -(A4),-(A5)", 0x3B24, "18(1/1)", "22(3/1)"),
            // Table 7-8: MOVE.L.
            ("MOVE.L D1,(A5)", 0x2A81, "14(0/2)", "18(2/2)"),
            ("MOVE.L A1,(A5)+", 0x2AC9, "14(0/2)", "18(2/2)"),
            ("MOVE.L (A4),(A5)", 0x2A94, "22(2/2)", "24(4/2)"),
            ("MOVE.L (A4)+,(A5)+", 0x2ADC, "22(2/2)", "24(4/2)"),
            ("MOVE.L (A4),-(A5)", 0x2B14, "24(2/2)", "26(4/2)"),
            ("MOVE.L -(A4),(A5)", 0x2AA4, "24(2/2)", "26(4/2)"),
            ("MOVE.L -(A4),-(A5)", 0x2B24, "26(2/2)", "28(4/2)"),
            // Table 7-10: op <ea>,An, op <ea>,Dn and op Dn,<ea>. A -(An)
            // operand adds two clocks.
            ("ADDA.W (A5),A1", 0xD2D5, "18(1/0)", "22(3/0)"),
            ("ADDA.L (A5)+,A1", 0xD3DD, "22(2/0)", "26(4/0)"),
            ("SUBA.W -(A5),A1", 0x92E5, "20(1/0)", "24(3/0)"),
            ("CMPA.W (A5),A1", 0xB2D5, "12(1/0)", "16(3/0)"),
            ("CMPA.L (A5)+,A1", 0xB3DD, "18(2/0)", "20(4/0)"),
            ("ADD.W (A5),D1", 0xD255, "16(1/0)", "20(3/0)"),
            ("ADD.B -(A5),D1", 0xD225, "18(1/0)", "22(3/0)"),
            ("ADD.L (A5)+,D1", 0xD29D, "22(2/0)", "26(4/0)"),
            ("AND.W (A5)+,D1", 0xC25D, "16(1/0)", "20(3/0)"),
            ("AND.L (A5),D1", 0xC295, "22(2/0)", "26(4/0)"),
            ("OR.W (A5),D1", 0x8255, "16(1/0)", "20(3/0)"),
            ("OR.L (A5),D1", 0x8295, "22(2/0)", "26(4/0)"),
            ("SUB.W (A5),D1", 0x9255, "16(1/0)", "20(3/0)"),
            ("SUB.L (A5),D1", 0x9295, "20(2/0)", "24(4/0)"),
            ("CMP.W (A5)+,D1", 0xB25D, "12(1/0)", "16(3/0)"),
            ("CMP.L (A5),D1", 0xB295, "18(2/0)", "20(4/0)"),
            ("ADD.W D1,(A5)", 0xD355, "16(1/1)", "20(3/1)"),
            ("ADD.L D1,(A5)+", 0xD39D, "24(2/2)", "28(4/2)"),
            ("AND.B D1,-(A5)", 0xC325, "18(1/1)", "22(3/1)"),
            ("EOR.W D1,(A5)", 0xB355, "16(1/1)", "20(3/1)"),
            ("EOR.L D1,(A5)", 0xB395, "24(2/2)", "28(4/2)"),
            ("OR.W D1,(A5)+", 0x835D, "16(1/1)", "20(3/1)"),
            ("SUB.L D1,(A5)", 0x9395, "24(2/2)", "28(4/2)"),
            // Table 7-14: single operand.
            ("CLR.W (A5)", 0x4255, "10(0/1)", "16(2/1)"),
            ("CLR.B -(A5)", 0x4225, "12(0/1)", "18(2/1)"),
            ("CLR.L (A5)+", 0x429D, "14(0/2)", "20(2/2)"),
            ("CLR.L -(A5)", 0x42A5, "16(0/2)", "22(2/2)"),
            ("NBCD (A5)", 0x4815, "18(1/1)", "22(3/1)"),
            ("NEG.W (A5)", 0x4455, "16(1/1)", "20(3/1)"),
            ("NEG.L (A5)+", 0x449D, "24(2/2)", "28(4/2)"),
            ("NEGX.B -(A5)", 0x4025, "18(1/1)", "22(3/1)"),
            ("NOT.W (A5)", 0x4655, "16(1/1)", "20(3/1)"),
            ("NOT.L -(A5)", 0x46A5, "26(2/2)", "30(4/2)"),
            ("TST.W (A5)", 0x4A55, "12(1/0)", "16(3/0)"),
            ("TST.B -(A5)", 0x4A25, "14(1/0)", "18(3/0)"),
            ("TST.L (A5)+", 0x4A9D, "18(2/0)", "20(4/0)"),
            ("TST.L -(A5)", 0x4AA5, "20(2/0)", "22(4/0)"),
            // Table 7-16: shift and rotate by one.
            ("ASL (A5)", 0xE1D5, "18(1/1)", "22(3/1)"),
            ("LSR (A5)+", 0xE2DD, "18(1/1)", "22(3/1)"),
            ("ROXL -(A5)", 0xE5E5, "20(1/1)", "24(3/1)"),
            ("ROR (A5)", 0xE6D5, "18(1/1)", "22(3/1)"),
            // Table 7-20: multi-precision.
            ("ADDX.W -(A4),-(A5)", 0xDB4C, "22(2/1)", "26(4/1)"),
            ("ADDX.L -(A4),-(A5)", 0xDB8C, "32(4/2)", "36(6/2)"),
            ("SUBX.B -(A4),-(A5)", 0x9B0C, "22(2/1)", "26(4/1)"),
            ("CMPM.W (A4)+,(A5)+", 0xBB4C, "14(2/0)", "18(4/0)"),
            ("CMPM.L (A4)+,(A5)+", 0xBB8C, "24(4/0)", "26(6/0)"),
            ("ABCD -(A4),-(A5)", 0xCB0C, "24(2/1)", "28(4/1)"),
            ("SBCD -(A4),-(A5)", 0x8B0C, "24(2/1)", "28(4/1)"),
        ],
    );
}

#[test]
fn a_loop_that_ends_on_its_condition_takes_the_documented_time() {
    // The data sheet's "valid count, cc true" column. The fifth word read is
    // non-zero, so the looped instruction clears Z on the fifth pass.
    let mut wrong = Vec::new();
    for (name, opcode, dbcc, want) in [
        ("MOVE.W (A4)+,(A5)+", 0x3ADC, DBNE, "20(3/1)"),
        ("MOVE.L (A4)+,(A5)+", 0x2ADC, DBNE, "28(4/2)"),
        ("TST.W (A4)+", 0x4A5C, DBNE, "18(3/0)"),
        ("TST.L (A4)+", 0x4A9C, DBNE, "24(4/0)"),
        ("ADD.W (A4)+,D1", 0xD25C, DBNE, "22(3/0)"),
        ("CMP.L (A4)+,D1", 0xB29C, DBNE, "24(4/0)"),
        ("NEG.W (A4)+", 0x445C, DBNE, "22(3/1)"),
        ("CMPM.L (A4)+,(A5)+", 0xBB8C, DBNE, "30(6/0)"),
        // MOVE from a register: D0 counts down to zero, which sets Z.
        ("MOVE.W D0,(A5)+", 0x3AC0, DBEQ, "18(2/1)"),
    ] {
        let mut cpu = mc68010();
        let mut mem = HashMap::new();
        let size = if opcode >> 12 == 2 || opcode & 0x00C0 == 0x0080 {
            4
        } else {
            2
        };
        // A4 reads 0 four times, then non-zero; A5 is all zero.
        mem.insert(DATA + 4 * size, 0x0101);
        let got = passes_in(&mut cpu, &mut mem, opcode, dbcc, &|_| {});
        if got.last != want {
            wrong.push(format!("{name}: {}, expected {want}", got.last));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What a run outside the timing tables saw.
struct Seen {
    /// Every program-space read, by address.
    fetches: Vec<u32>,
    /// The clock each pass of the looped instruction began.
    starts: Vec<u64>,
    mem: HashMap<u32, u16>,
    cpu: Cpu68000,
}

const HANDLER: u32 = 0x5000;
const RTE: u16 = 0x4E73;

/// Run `code` from `LOOP` until the CPU reaches `stop`, raising the given
/// level at the given clock until it is acknowledged.
fn run(
    new: fn() -> Cpu68000,
    code: &[u16],
    sr: u16,
    stop: u32,
    interrupt: Option<(u64, u8)>,
) -> Seen {
    run_restoring(new, code, sr, stop, interrupt, None)
}

/// As [`run`], saving the CPU and restoring it as a new 68010 at clock
/// `restore`.
fn run_restoring(
    new: fn() -> Cpu68000,
    code: &[u16],
    sr: u16,
    stop: u32,
    interrupt: Option<(u64, u8)>,
    restore: Option<u64>,
) -> Seen {
    let mut cpu = new();
    let mut mem = HashMap::new();
    mem.insert(CODE, NOP);
    for (i, &word) in code.iter().enumerate() {
        mem.insert(LOOP + i as u32 * 2, word);
    }
    // Autovectors and the trace vector all lead to an RTE.
    for vector in [9u32, 25, 26, 27, 28, 29, 30, 31] {
        mem.insert(vector * 4, (HANDLER >> 16) as u16);
        mem.insert(vector * 4 + 2, HANDLER as u16);
    }
    mem.insert(HANDLER, RTE);
    cpu.regs.sr = sr;
    cpu.regs.ssp = 0x8000;
    cpu.regs.d[0] = 20;
    cpu.regs.set_a(4, DATA);
    cpu.regs.set_a(5, DATA + 0x100);
    cpu.regs.pc = CODE + 4;
    cpu.setup_prefetch(NOP, code[0]);
    let (mut fetches, mut starts) = (Vec::new(), Vec::new());
    for clock in 0u64..20_000 {
        if let Some((raise, level)) = interrupt
            && clock == raise
        {
            cpu.ipl = level;
        }
        cpu.bus_status = BusStatus::Wait;
        if let State::BusCycle {
            addr,
            fc,
            is_read,
            data,
            cycle_count,
            ..
        } = cpu.state
            && cycle_count >= 3
        {
            let word = if fc == motorola_68000::bus::FunctionCode::InterruptAck {
                cpu.ipl = 0;
                24 + u16::from(interrupt.map_or(0, |(_, level)| level))
            } else if is_read {
                if matches!(
                    fc,
                    motorola_68000::bus::FunctionCode::UserProgram
                        | motorola_68000::bus::FunctionCode::SupervisorProgram
                ) {
                    fetches.push(addr);
                }
                *mem.get(&addr).unwrap_or(&0)
            } else {
                mem.insert(addr, data.unwrap_or(0));
                0
            };
            cpu.bus_status = BusStatus::Ready(word);
        }
        let before = cpu.instr_start_pc;
        cpu.tick();
        if cpu.instr_start_pc == LOOP && before != LOOP {
            starts.push(clock);
        }
        if restore == Some(clock) {
            let saved = serde_json::to_value(&cpu).expect("save");
            let restored: Cpu68010 =
                serde_json::from_value(serde_json::json!({ "inner": saved })).expect("restore");
            cpu = restored.into_inner();
        }
        if cpu.instr_start_pc == stop {
            return Seen {
                fetches,
                starts,
                mem,
                cpu,
            };
        }
    }
    panic!("never reached {stop:#x}");
}

/// The passes in which the looped instruction was fetched.
fn fetched_passes(seen: &Seen) -> usize {
    seen.fetches.iter().filter(|&&addr| addr == LOOP).count()
}

#[test]
fn a_loop_fetches_its_instructions_only_as_it_enters_loop_mode() {
    let seen = run(
        mc68010,
        &[0x3ADC, DBF, 0xFFFC, NOP, NOP],
        0x2700,
        AFTER,
        None,
    );
    assert_eq!(seen.starts.len(), 21);
    assert_eq!(
        fetched_passes(&seen),
        1,
        "fetched once, as the loop is entered"
    );
    assert_eq!(seen.cpu.regs.d[0] & 0xFFFF, 0xFFFF);
    assert_eq!(seen.cpu.regs.a(5), DATA + 0x100 + 21 * 2);
}

#[test]
fn instructions_that_cannot_loop_are_fetched_on_every_pass() {
    for (name, code) in [
        ("MOVEA.W (A4),A1", vec![0x3254, DBF, 0xFFFC, NOP, NOP]),
        ("ADDA.W D0,A5", vec![0xDAC0, DBF, 0xFFFC, NOP, NOP]),
        ("MOVE.W 2(A4),(A5)", vec![0x3AAC, 2, DBF, 0xFFFA, NOP, NOP]),
    ] {
        let after = LOOP + 2 * (code.len() as u32 - 2);
        let seen = run(mc68010, &code, 0x2700, after, None);
        assert_eq!(fetched_passes(&seen), 20, "{name}");
    }
    // Two instructions: DBcc branches back six bytes.
    let seen = run(
        mc68010,
        &[NOP, 0x3ADC, DBF, 0xFFFA, NOP, NOP],
        0x2700,
        LOOP + 8,
        None,
    );
    assert_eq!(fetched_passes(&seen), 20, "a two-instruction loop");
}

#[test]
fn tracing_prevents_loop_mode() {
    // Trace follows both instructions of every pass (data sheet, 7.1.3), so
    // after the first pass the looped instruction is fetched twice: by the
    // DBcc's branch, and by the RTE from the trace that follows the DBcc.
    let seen = run(
        mc68010,
        &[0x3ADC, DBF, 0xFFFC, NOP, NOP],
        0xA700,
        AFTER,
        None,
    );
    assert_eq!(
        fetched_passes(&seen),
        41,
        "twice in every pass after the first"
    );
    assert_eq!(seen.cpu.regs.a(5), DATA + 0x100 + 21 * 2);
}

/// The PC each interrupt stacked, raising `level` at each clock in turn from
/// the start of the second pass (the one that enters loop mode on a 68010)
/// to the start of the sixth. `frame` is the size of the exception frame.
fn stacked_pcs(new: fn() -> Cpu68000, frame: u32, level: u8) -> Vec<u32> {
    let code = [0x3ADC, DBF, 0xFFFC, NOP, NOP];
    let quiet = run(new, &code, 0x2200, AFTER, None);
    (quiet.starts[1]..quiet.starts[5])
        .map(|raise| {
            let seen = run(new, &code, 0x2200, AFTER, Some((raise, level)));
            // The loop still runs all 21 passes.
            assert_eq!(
                seen.cpu.regs.a(5),
                DATA + 0x100 + 21 * 2,
                "raised at {raise}"
            );
            let pc = 0x8000 - frame + 2;
            u32::from(seen.mem[&pc]) << 16 | u32::from(seen.mem[&(pc + 2)])
        })
        .collect()
}

#[test]
fn the_68000_takes_an_interrupt_before_the_dbcc_or_the_looped_instruction() {
    for level in [3, 7] {
        let pcs = stacked_pcs(Cpu68000::new, 6, level);
        assert!(pcs.contains(&LOOP), "level {level}");
        assert!(pcs.contains(&(LOOP + 2)), "level {level}");
    }
}

#[test]
fn in_loop_mode_an_interrupt_waits_for_the_dbcc() {
    // Data sheet, 7.1.3: "Interrupts are honored after each execution of the
    // DBcc instruction, but not after the execution of the looped
    // instruction." That holds from the pass that enters loop mode, for the
    // edge-triggered level 7 as well.
    for level in [3, 7] {
        let pcs = stacked_pcs(mc68010, 8, level);
        assert!(pcs.iter().all(|&pc| pc == LOOP), "level {level}: {pcs:x?}");
    }
}

#[test]
fn an_interrupt_ends_loop_mode_until_the_dbcc_branches_again() {
    let code = [0x3ADC, DBF, 0xFFFC, NOP, NOP];
    let quiet = run(mc68010, &code, 0x2200, AFTER, None);
    let seen = run(
        mc68010,
        &code,
        0x2200,
        AFTER,
        Some((quiet.starts[4] + 2, 3)),
    );
    // The RTE fetches the looped instruction, which runs once outside loop
    // mode; the DBcc's branch fetches it again and loop mode resumes.
    assert_eq!(fetched_passes(&seen), 3);
    // The interrupted pass begins again after the RTE.
    assert_eq!(seen.starts.len(), 22);
    // Later passes are loop mode again.
    let pass = |seen: &Seen, n: usize| seen.starts[n + 1] - seen.starts[n];
    assert_eq!(pass(&seen, 10), pass(&quiet, 9));
}

#[test]
fn a_save_restored_during_a_loop_finishes_the_loop() {
    // Loop mode is not saved. A CPU restored in the middle of a loop fetches
    // its instructions again and gets the same result, whichever clock the
    // save was taken on.
    for (name, code) in [
        ("MOVE.W (A4)+,(A5)+", [0x3ADC, DBF, 0xFFFC, NOP, NOP]),
        ("NOT.W (A5)+", [0x465D, DBF, 0xFFFC, NOP, NOP]),
        ("MOVE.W D1,-(A5)", [0x3B01, DBF, 0xFFFC, NOP, NOP]),
    ] {
        let quiet = run(mc68010, &code, 0x2700, AFTER, None);
        let end = *quiet.starts.last().expect("passes");
        for restore in quiet.starts[1]..end {
            let seen = run_restoring(mc68010, &code, 0x2700, AFTER, None, Some(restore));
            assert_eq!(seen.cpu.regs.d, quiet.cpu.regs.d, "{name} at {restore}");
            assert_eq!(seen.cpu.regs.a, quiet.cpu.regs.a, "{name} at {restore}");
            assert_eq!(seen.mem, quiet.mem, "{name} at {restore}");
        }
    }
}
