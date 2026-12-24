//! The PC a bus error stacks, against figures from fx68k, Jorge Cwik's core
//! built from the 68000's own microcode, run under Verilator.
//!
//! Handlers depend on it. The Vodka Demo on the Atari ST clears an address the
//! machine lacks and returns with `RTE`, which must land past the instruction.

use std::collections::HashMap;

use motorola_68000::Cpu68000;
use motorola_68000::bus::BusStatus;
use motorola_68000::cpu::State;

const START: u32 = 0x4000;
const STACK: u32 = 0x8000;
const HANDLER: u32 = 0x6000;
const MISSING: std::ops::Range<u32> = 0x1000..0x3000;

/// Run one instruction and fail its `nth` access to the missing memory.
/// Returns the stacked PC as an offset from the instruction.
fn stacked_offset(words: &[u16], nth: u32) -> u32 {
    let mut memory: HashMap<u32, u16> = HashMap::new();
    for offset in 0..32 {
        memory.insert(START + offset * 2, 0x4E71);
    }
    for (address, &word) in (START..).step_by(2).zip(words) {
        memory.insert(address, word);
    }
    memory.insert(2 * 4 + 2, HANDLER as u16);
    memory.insert(HANDLER, 0x60FE);

    let mut cpu = Cpu68000::new();
    cpu.regs.sr = 0x2700;
    cpu.regs.ssp = STACK;
    cpu.regs.set_a(4, 0x2000);
    cpu.regs.set_a(5, 0x2100);
    cpu.regs.pc = START + 4;
    cpu.setup_prefetch(memory[&START], memory[&(START + 2)]);

    let mut seen = 0;
    for _ in 0..1000 {
        cpu.bus_status = BusStatus::Wait;
        if let State::BusCycle {
            addr,
            is_read,
            data,
            cycle_count,
            ..
        } = cpu.state
            && cycle_count >= 3
        {
            let word = addr & !1;
            seen += u32::from(MISSING.contains(&addr));
            cpu.bus_status = if MISSING.contains(&addr) && seen == nth {
                BusStatus::Error
            } else if is_read {
                BusStatus::Ready(*memory.get(&word).unwrap_or(&0))
            } else {
                memory.insert(word, data.unwrap_or(0));
                BusStatus::Ready(0)
            };
        }
        cpu.tick();
        if cpu.instr_start_pc == HANDLER {
            let word = |address| u32::from(memory[&address]);
            return (word(STACK - 4) << 16 | word(STACK - 2)) - START;
        }
    }
    panic!("no bus error for {words:04X?}");
}

#[test]
fn bus_errors_stack_the_microcodes_program_counter() {
    let cases: &[(&str, &[u16], u32, u32)] = &[
        ("TST.W (A5)", &[0x4A55], 1, 2),
        ("TST.W (A5)+", &[0x4A5D], 1, 2),
        ("TST.W -(A5)", &[0x4A65], 1, 4),
        ("TST.L -(A5)", &[0x4AA5], 1, 2),
        ("TST.W $10(A5)", &[0x4A6D, 0x0010], 1, 2),
        ("TST.W $2000.W", &[0x4A78, 0x2000], 1, 4),
        ("TST.W $2000.L", &[0x4A79, 0x0000, 0x2000], 1, 6),
        ("CLR.L $2000.W", &[0x42B8, 0x2000], 1, 4),
        ("MOVE.W D4,(A5)", &[0x3A84], 1, 4),
        ("MOVE.W D4,-(A5)", &[0x3B04], 1, 4),
        ("MOVE.W D4,$10(A5)", &[0x3B44, 0x0010], 1, 4),
        ("MOVE.W D4,$2000.L", &[0x33C4, 0x0000, 0x2000], 1, 6),
        ("MOVEM.W D0,(A5)", &[0x4895, 0x0001], 1, 6),
        ("ADDX.W -(A4),-(A5)", &[0xDB4C], 1, 4),
        ("MOVEP.W 0(A4),D5", &[0x0B0C, 0x0000], 1, 2),
        ("ADD.W D4,(A5), write", &[0xD955], 2, 4),
        ("JMP (A4)", &[0x4ED4], 1, 2),
        ("JSR $2000.L", &[0x4EB9, 0x0000, 0x2000], 1, 6),
        ("BRA.W $2000", &[0x6000, 0xDFFE], 1, 2),
    ];
    for &(name, words, nth, offset) in cases {
        assert_eq!(stacked_offset(words, nth), offset, "{name}");
    }
}
