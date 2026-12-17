//! MOVE from SR on the MC68010: Motorola, *M68000 Family Programmer's Reference
//! Manual*, 1992, makes it privileged.

use std::collections::HashMap;

use motorola_68000::bus::{BusStatus, FunctionCode};
use motorola_68000::cpu::State;
use motorola_68010::Cpu68010;

const CODE: u32 = 0x4000;
const STACK: u32 = 0x8000;
const DATA: u32 = 0x2000;
const NOP: u16 = 0x4E71;
const SUPERVISOR: u16 = 0x2000;

/// A data-space or MOVES bus cycle: read or write, function code, address
/// and word.
type Cycle = (char, FunctionCode, u32, u16);

/// Run one instruction, returning the machine and its operand cycles.
fn run(setup: impl Fn(&mut Cpu68010), code: &[u16]) -> (Cpu68010, Vec<Cycle>) {
    let mut mem = HashMap::from([(DATA, 0x8765), (DATA + 2, 0x4321)]);
    mem.insert(8 * 4, 1);
    mem.insert(8 * 4 + 2, 0);
    for (i, &word) in code.iter().enumerate() {
        mem.insert(CODE + i as u32 * 2, word);
    }
    let mut cpu = Cpu68010::new();
    cpu.regs.sr = SUPERVISOR;
    cpu.regs.ssp = STACK;
    cpu.regs.set_a(0, DATA);
    setup(&mut cpu);
    cpu.regs.pc = CODE + 4;
    cpu.setup_prefetch(code[0], *code.get(1).unwrap_or(&NOP));
    let mut cycles = Vec::new();
    for _ in 0..200 {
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
            let word = if is_read {
                *mem.get(&addr).unwrap_or(&NOP)
            } else {
                mem.insert(addr, data.unwrap_or(0));
                data.unwrap_or(0)
            };
            if !(CODE..CODE + 0x100).contains(&addr) {
                cycles.push((if is_read { 'r' } else { 'w' }, fc, addr, word));
            }
            cpu.bus_status = BusStatus::Ready(word);
        }
        let start = cpu.instr_start_pc;
        cpu.tick();
        if cpu.instr_start_pc != start {
            return (cpu, cycles);
        }
    }
    panic!("the instruction never ended");
}

#[test]
fn move_from_sr_is_privileged() {
    for code in [&[0x40C3, NOP][..], &[0x40D0, NOP][..]] {
        let (cpu, cycles) = run(|cpu| cpu.regs.sr = 0, code);
        assert!(cpu.regs.is_supervisor(), "{code:04X?}");
        let vector: Vec<u32> = cycles
            .iter()
            .filter(|cycle| cycle.0 == 'r')
            .map(|cycle| cycle.2)
            .take(2)
            .collect();
        assert_eq!(vector, [0x20, 0x22], "{code:04X?}");
    }
}
