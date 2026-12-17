//! What MOVES, MOVE from CCR and MOVE from SR do on the MC68010.
//!
//! Motorola, *M68000 Family Programmer's Reference Manual*, 1992, describes
//! each instruction. That MOVES stores an address register's new value when
//! the same register is also the postincrement or predecrement address is
//! Moira's account of the MC68010; the manual leaves it undefined.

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
fn moves_reads_the_space_in_sfc() {
    // MOVES.W (A0),D3
    let setup = |cpu: &mut Cpu68010| {
        cpu.regs.sfc = 1;
        cpu.regs.dfc = 6;
        cpu.regs.d[3] = 0xAAAA_AAAA;
        cpu.regs.sr |= 0x1F;
    };
    let (cpu, cycles) = run(setup, &[0x0E50, 0x3000]);
    assert_eq!(cpu.regs.d[3], 0xAAAA_8765);
    assert_eq!(cpu.regs.sr & 0x1F, 0x1F, "MOVES changes no flags");
    assert_eq!(cycles, [('r', FunctionCode::UserData, DATA, 0x8765)]);
}

#[test]
fn moves_sign_extends_into_an_address_register() {
    // MOVES.W (A0),A3
    let (cpu, _) = run(|cpu| cpu.regs.sfc = 5, &[0x0E50, 0xB000]);
    assert_eq!(cpu.regs.a(3), 0xFFFF_8765);
}

#[test]
fn moves_writes_the_space_in_dfc() {
    // MOVES.L D3,(A0)
    let setup = |cpu: &mut Cpu68010| {
        cpu.regs.sfc = 1;
        cpu.regs.dfc = 2;
        cpu.regs.d[3] = 0x1234_5678;
    };
    let (_, cycles) = run(setup, &[0x0E90, 0x3800]);
    assert_eq!(
        cycles,
        [
            ('w', FunctionCode::UserProgram, DATA, 0x1234),
            ('w', FunctionCode::UserProgram, DATA + 2, 0x5678),
        ]
    );
}

#[test]
fn moves_stores_the_stepped_address_register() {
    // MOVES.L A0,(A0)+ then MOVES.L A0,-(A0)
    let dfc = |cpu: &mut Cpu68010| cpu.regs.dfc = 5;
    let (cpu, cycles) = run(dfc, &[0x0E98, 0x8800]);
    assert_eq!(cpu.regs.a(0), DATA + 4);
    assert_eq!((cycles[0].2, cycles[1].3), (DATA, (DATA + 4) as u16));
    let (cpu, cycles) = run(dfc, &[0x0EA0, 0x8800]);
    assert_eq!(cpu.regs.a(0), DATA - 4);
    assert_eq!((cycles[0].2, cycles[1].3), (DATA - 4, (DATA - 4) as u16));
}

#[test]
fn moves_and_move_from_sr_are_privileged() {
    for code in [&[0x0E50, 0x3000][..], &[0x40C3, NOP][..]] {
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

#[test]
fn move_from_ccr_stores_a_word_in_user_mode() {
    // MOVE CCR,(A0)
    let (_, cycles) = run(|cpu| cpu.regs.sr = 0x0015, &[0x42D0]);
    assert_eq!(cycles, [('w', FunctionCode::UserData, DATA, 0x0015)]);
}
