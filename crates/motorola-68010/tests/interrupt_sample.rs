//! Where the 68010 takes the interrupt level an instruction compares.
//!
//! An instruction compares the level the input synchronizer held when its
//! final prefetch began, and the 68000 does exactly that. Some 68010
//! instructions take it a set number of clocks earlier, which photographs of
//! an A500 with a 68010 running vAmigaTS's `CPU/IPL` programs show.
//!
//! Each test raises level 3 at every clock in turn and finds the last raise
//! taken straight after the instruction under test.

use std::collections::HashMap;

use motorola_68000::Cpu68000;
use motorola_68000::bus::{BusStatus, FunctionCode};
use motorola_68000::cpu::State;
use motorola_68010::Cpu68010;

const CODE: u32 = 0x4000;
const START: u32 = CODE + 2;
const HANDLER: u32 = 0x5000;
const NOP: u16 = 0x4E71;
const STACK: u32 = 0x8000;

fn mc68010() -> Cpu68000 {
    Cpu68010::new().into_inner()
}

/// One run of `code` from `START`, raising level 3 at `raise`, and saving
/// and restoring the CPU at `restore`.
struct Run {
    /// The clock each program-space read began, by address.
    fetches: Vec<(u64, u32)>,
    /// The PC the interrupt stacked, if one was taken.
    stacked: Option<u32>,
}

fn run(new: fn() -> Cpu68000, code: &[u16], raise: Option<u64>, restore: Option<u64>) -> Run {
    let mut cpu = new();
    let mut mem = HashMap::new();
    for (i, &word) in code.iter().enumerate() {
        mem.insert(START + i as u32 * 2, word);
    }
    // Level 3's autovector leads to a NOP.
    mem.insert(27 * 4, (HANDLER >> 16) as u16);
    mem.insert(27 * 4 + 2, HANDLER as u16);
    mem.insert(HANDLER, NOP);
    cpu.regs.sr = 0x2200;
    cpu.regs.ssp = STACK;
    cpu.regs.set_a(4, 0x2000);
    cpu.regs.set_a(5, 0x2100);
    cpu.regs.pc = CODE + 4;
    cpu.setup_prefetch(NOP, code[0]);
    let mut fetches = Vec::new();
    let mut in_cycle = false;
    for clock in 0u64..400 {
        if raise == Some(clock) {
            cpu.ipl = 3;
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
        {
            let program = matches!(
                fc,
                FunctionCode::UserProgram | FunctionCode::SupervisorProgram
            );
            if !in_cycle && is_read && program {
                fetches.push((clock, addr));
            }
            in_cycle = true;
            if cycle_count >= 3 {
                let word = if fc == FunctionCode::InterruptAck {
                    cpu.ipl = 0;
                    27
                } else if is_read {
                    *mem.get(&addr).unwrap_or(&NOP)
                } else {
                    mem.insert(addr, data.unwrap_or(0));
                    0
                };
                cpu.bus_status = BusStatus::Ready(word);
            }
        } else {
            in_cycle = false;
        }
        cpu.tick();
        if restore == Some(clock) {
            let saved = serde_json::to_value(&cpu).expect("save");
            let restored: Cpu68010 =
                serde_json::from_value(serde_json::json!({ "inner": saved })).expect("restore");
            cpu = restored.into_inner();
        }
        if cpu.instr_start_pc == HANDLER {
            let sp = cpu.regs.a(7) + 2;
            let stacked = u32::from(mem[&sp]) << 16 | u32::from(mem[&(sp + 2)]);
            return Run {
                fetches,
                stacked: Some(stacked),
            };
        }
    }
    Run {
        fetches,
        stacked: None,
    }
}

/// For the instruction `code` starts with, whose successor is `next` words
/// on, the last raise taken straight after it, counted from the clock its
/// final prefetch began.
fn last_raise_before_final_prefetch(new: fn() -> Cpu68000, code: &[u16], next: u32) -> Option<i64> {
    let mut program = code.to_vec();
    program.extend([NOP; 8]);
    let after = START + next * 2;
    // The final prefetch reads the word after the instruction.
    let quiet = run(new, &program, None, None);
    let (prefetch, _) = *quiet.fetches.iter().find(|&&(_, addr)| addr == after + 2)?;
    let last = (0..prefetch + 20)
        .filter(|&raise| run(new, &program, Some(raise), None).stacked == Some(after))
        .max()?;
    Some(last as i64 - prefetch as i64)
}

/// Each form, the words from its start to the next instruction, and how many
/// clocks before its final prefetch the 68010 takes its level.
const FORMS: &[(&str, &[u16], u32, i64)] = &[
    ("CMPA.W D4,A4", &[0xB8C4], 1, 2),
    ("CMPA.W (A4),A5", &[0xBAD4], 1, 2),
    ("CMP.L D4,D5", &[0xBA84], 1, 2),
    ("ADD.L D4,D5", &[0xDA84], 1, 4),
    ("ADD.W D4,D5", &[0xDA44], 1, 2),
    ("ADDA.W D4,A4", &[0xD8C4], 1, 4),
    ("ADDA.L (A4),A4", &[0xD9D4], 1, 2),
    ("AND.L D4,D5", &[0xCA84], 1, 4),
    ("ADDX.L D4,D5", &[0xDB84], 1, 4),
    ("CLR.W (A4)", &[0x4254], 1, 4),
    ("MOVE.W D4,(A5)", &[0x3A84], 1, 6),
    ("MOVE.L D4,(A5)+", &[0x2AC4], 1, 10),
    ("PEA $2000.W", &[0x4878, 0x2000], 2, 10),
    ("LINK A6,#-4", &[0x4E56, 0xFFFC], 2, 10),
    // BSR.S to the word after the next: the next instruction is its target.
    ("BSR.S +2", &[0x6102], 2, 8),
    ("NOP", &[NOP], 1, 0),
    ("MOVE.W (A4),D5", &[0x3A14], 1, 0),
];

#[test]
fn the_68000_takes_the_level_its_final_prefetch_begins_with() {
    let mut wrong = Vec::new();
    for &(name, code, next, _) in FORMS {
        let found = last_raise_before_final_prefetch(Cpu68000::new, code, next);
        // A raise reaches the synchronizer at the end of its clock and is
        // valid one clock later.
        if found != Some(-2) {
            wrong.push(format!("{name}: {found:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn some_68010_instructions_take_the_level_before_their_final_prefetch() {
    let mut wrong = Vec::new();
    for &(name, code, next, lookback) in FORMS {
        let found = last_raise_before_final_prefetch(mc68010, code, next);
        if found != Some(-2 - lookback) {
            wrong.push(format!("{name}: {found:?}, expected {}", -2 - lookback));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_save_restored_at_any_clock_takes_the_same_interrupt() {
    // A raise near the sample point, restored at every clock up to the
    // handler: the history must survive for the instruction to see it.
    let mut program = vec![0x2AC4];
    program.extend([NOP; 8]);
    for raise in 0..24 {
        let expected = run(mc68010, &program, Some(raise), None).stacked;
        for restore in 0..40 {
            assert_eq!(
                run(mc68010, &program, Some(raise), Some(restore)).stacked,
                expected,
                "raised at {raise}, restored at {restore}"
            );
        }
    }
}

/// Run `code` from `START` with level 3 raised during its first instruction
/// and level 5 raised at `raise`. Returns the clock the level 3 exception's
/// final prefetch began and whether level 5 was taken before the level 3
/// handler's first instruction.
fn nested(new: fn() -> Cpu68000, code: &[u16], raise: Option<u64>) -> (Option<u64>, bool) {
    let mut cpu = new();
    let mut mem = HashMap::new();
    for (i, &word) in code.iter().enumerate() {
        mem.insert(START + i as u32 * 2, word);
    }
    // Level 3 leads to HANDLER, level 5 to HANDLER + 0x100.
    for (vector, handler) in [(27u32, HANDLER), (29, HANDLER + 0x100)] {
        mem.insert(vector * 4, (handler >> 16) as u16);
        mem.insert(vector * 4 + 2, handler as u16);
    }
    cpu.regs.sr = 0x2200;
    cpu.regs.ssp = STACK;
    cpu.regs.pc = CODE + 4;
    cpu.setup_prefetch(NOP, code[0]);
    cpu.ipl = 3;
    let mut handler_prefetch = None;
    let mut in_cycle = false;
    for clock in 0u64..400 {
        if raise == Some(clock) {
            cpu.ipl = 5;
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
        {
            if !in_cycle && is_read && addr == HANDLER + 2 && handler_prefetch.is_none() {
                handler_prefetch = Some(clock);
            }
            in_cycle = true;
            if cycle_count >= 3 {
                let word = if fc == FunctionCode::InterruptAck {
                    let level = (addr >> 1 & 7) as u8;
                    if cpu.ipl == level {
                        cpu.ipl = 0;
                    }
                    24 + u16::from(level)
                } else if is_read {
                    *mem.get(&addr).unwrap_or(&NOP)
                } else {
                    mem.insert(addr, data.unwrap_or(0));
                    0
                };
                cpu.bus_status = BusStatus::Ready(word);
            }
        } else {
            in_cycle = false;
        }
        cpu.tick();
        match cpu.instr_start_pc {
            pc if pc == HANDLER + 0x100 => return (handler_prefetch, true),
            pc if pc == HANDLER + 2 => return (handler_prefetch, false),
            _ => {}
        }
    }
    panic!("neither handler ran");
}

#[test]
fn an_exception_takes_the_level_as_its_prefetches_begin() {
    // CMPA takes its level two clocks back on a 68010; the interrupt that
    // follows it must take its own level as its final prefetch begins.
    for new in [Cpu68000::new as fn() -> Cpu68000, mc68010] {
        let code = [0xB8C4, NOP, NOP, NOP];
        let (prefetch, _) = nested(new, &code, None);
        let prefetch = prefetch.expect("the level 3 handler's prefetch");
        let last = (0..prefetch + 10)
            .filter(|&raise| nested(new, &code, Some(raise)).1)
            .max()
            .expect("some raise is taken at once");
        assert_eq!(last as i64 - prefetch as i64, -2);
    }
}
