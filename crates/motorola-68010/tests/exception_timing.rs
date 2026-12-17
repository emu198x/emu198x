//! How long the MC68010 takes to enter an exception, and in what order it
//! uses the bus.
//!
//! Motorola, *MC68010/MC68012 16-/32-Bit Virtual Memory Microprocessors*
//! (Advance Information, 1985): Table 7-22 gives the times, and Figure 5-7 the
//! order of the bus cycles in interrupt processing. Every case also runs on
//! the MC68000, whose times come from Table 8-14 of the *M68000 User's
//! Manual*, ninth edition, so that both processors are measured the same way.

use std::collections::HashMap;

use motorola_68000::Cpu68000;
use motorola_68000::bus::{BusStatus, FunctionCode, interrupt_acknowledge_level};
use motorola_68000::cpu::State;
use motorola_68010::Cpu68010;

const CODE: u32 = 0x4000;
const STACK: u32 = 0x8000;
const NOP: u16 = 0x4E71;
const STOP: u16 = 0x4E72;
const SUPERVISOR: u16 = 0x2000;
const USER: u16 = 0x0000;

fn handler(vector: u32) -> u32 {
    0x1_0000 + vector * 0x10
}

/// One bus cycle: the clock it began on, what it was, and where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Access {
    clock: u32,
    kind: char,
    addr: u32,
    data: u16,
}

struct Entry {
    clocks: u32,
    bus: Vec<Access>,
}

impl Entry {
    /// The sequence as text, with `n` and a count for each idle gap.
    fn sequence(&self) -> String {
        let mut out = Vec::new();
        let mut now = 0;
        for access in &self.bus {
            if access.clock > now {
                out.push(format!("n{}", access.clock - now));
            }
            out.push(match access.kind {
                'i' => "iack".to_string(),
                kind => format!("{kind}{:X}", access.addr),
            });
            now = access.clock + 4;
        }
        if self.clocks > now {
            out.push(format!("n{}", self.clocks - now));
        }
        out.join(" ")
    }

    fn reads(&self) -> usize {
        self.bus.iter().filter(|a| a.kind != 'w').count()
    }

    fn writes(&self) -> usize {
        self.bus.iter().filter(|a| a.kind == 'w').count()
    }
}

/// Run `code` from its first instruction until the handler for `vector`
/// begins, with the interrupt request at `ipl`. The clocks start when the
/// exception does: at the first instruction, or at the boundary that takes
/// the interrupt.
fn enter(mut cpu: Cpu68000, sr: u16, ipl: u8, code: &[u16], vector: u32) -> Entry {
    let mut mem = HashMap::new();
    for v in 0..256 {
        mem.insert(v * 4, (handler(v) >> 16) as u16);
        mem.insert(v * 4 + 2, handler(v) as u16);
    }
    for (i, &word) in code.iter().enumerate() {
        mem.insert(CODE + i as u32 * 2, word);
    }
    cpu.regs.sr = sr;
    cpu.regs.ssp = STACK;
    cpu.regs.usp = 0x6000;
    cpu.regs.pc = CODE + 4;
    cpu.setup_prefetch(code[0], code[1]);

    let mut clock = 0;
    let mut began = (ipl == 0).then_some(0);
    let mut bus = Vec::new();
    for _ in 0..400 {
        // Stop short of the interrupt until STOP has settled.
        cpu.ipl = if clock >= 16 { ipl } else { 0 };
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
            let iack = fc == FunctionCode::InterruptAck;
            bus.push(Access {
                clock: clock - 3,
                kind: match (iack, is_read) {
                    (true, _) => 'i',
                    (_, true) => 'r',
                    (_, false) => 'w',
                },
                addr,
                data: data.unwrap_or(0),
            });
            cpu.bus_status = BusStatus::Ready(if iack {
                24 + u16::from(interrupt_acknowledge_level(addr))
            } else if is_read {
                *mem.get(&addr).unwrap_or(&NOP)
            } else {
                mem.insert(addr, data.unwrap_or(0));
                0
            });
        }
        let taken = cpu.interrupts_taken;
        cpu.tick();
        clock += 1;
        if ipl > 0 && cpu.interrupts_taken > taken {
            // Running code takes the interrupt on the first clock of the
            // sequence. STOP takes it on the last clock of its own pass.
            began = Some(if code[0] == STOP { clock } else { clock - 1 });
        }
        if cpu.instr_start_pc == handler(vector) && matches!(cpu.state, State::Idle) {
            let began = began.expect("the exception must have begun");
            return Entry {
                clocks: clock - began,
                bus: bus
                    .into_iter()
                    .filter(|a| a.clock >= began)
                    .map(|a| Access {
                        clock: a.clock - began,
                        ..a
                    })
                    .collect(),
            };
        }
    }
    panic!("the handler for vector {vector} never began");
}

fn mc68000() -> Cpu68000 {
    Cpu68000::new()
}

fn mc68010() -> Cpu68000 {
    Cpu68010::new().into_inner()
}

/// The exception's clocks, reads and writes, as the manual prints them.
fn cost(entry: &Entry) -> String {
    format!("{}({}/{})", entry.clocks, entry.reads(), entry.writes())
}

#[test]
fn interrupt_entry_takes_46_clocks_in_the_manuals_order() {
    // STOP and running code reach the same sequence.
    for code in [&[NOP, NOP][..], &[STOP, SUPERVISOR][..]] {
        let entry = enter(mc68000(), SUPERVISOR, 3, code, 27);
        assert_eq!(cost(&entry), "44(5/3)");
        assert_eq!(
            entry.sequence(),
            "n6 w7FFE iack n4 w7FFA w7FFC r6C r6E r101B0 n2 r101B2"
        );

        let entry = enter(mc68010(), SUPERVISOR, 3, code, 27);
        assert_eq!(cost(&entry), "46(5/4)");
        assert_eq!(
            entry.sequence(),
            "n8 iack w7FFC w7FF8 w7FFA w7FFE r6C r6E r101B0 n2 r101B2"
        );
        let frame: Vec<u16> = entry
            .bus
            .iter()
            .filter(|access| access.kind == 'w')
            .map(|access| access.data)
            .collect();
        assert_eq!(frame[1..], [SUPERVISOR, 0x0000, 27 * 4]);
    }
}

/// Name, status register, code, vector, and the clocks on an MC68000 and an
/// MC68010.
type Case = (&'static str, u16, [u16; 2], u32, u32, u32);

/// Table 9-19 of the *M68000 User's Manual*, ninth edition. It counts one more
/// read than this for the illegal, privilege and divide-by-zero entries. The
/// 1985 data sheet does not, for the first two, so only the clocks are checked.
/// TRAPV is the data sheet's 40, which photographs of an MC68010 bear out, and
/// not the manual's 38.
#[test]
fn instruction_exceptions_take_the_manuals_clocks() {
    let cases: &[Case] = &[
        ("illegal", SUPERVISOR, [0x4AFC, NOP], 4, 34, 38),
        ("line A", SUPERVISOR, [0xA000, NOP], 10, 34, 38),
        ("line F", SUPERVISOR, [0xF000, NOP], 11, 34, 38),
        ("privilege", USER, [0x4E73, NOP], 8, 34, 38),
        ("TRAP #0", SUPERVISOR, [0x4E40, NOP], 32, 34, 38),
        ("TRAPV", SUPERVISOR | 2, [0x4E76, NOP], 7, 34, 40),
        ("DIVU D1,D0", SUPERVISOR, [0x80C1, NOP], 5, 38, 42),
        ("CHK D1,D0", SUPERVISOR, [0x4181, NOP], 6, 40, 44),
        // Trace follows the traced NOP's own four clocks.
        ("trace", SUPERVISOR | 0x8000, [NOP, NOP], 9, 4 + 34, 4 + 38),
    ];
    for &(name, sr, code, vector, clocks_68000, clocks_68010) in cases {
        for (mut cpu, clocks) in [(mc68000(), clocks_68000), (mc68010(), clocks_68010)] {
            cpu.regs.d[0] = 0xFFFF;
            let entry = enter(cpu, sr, 0, &code, vector);
            assert_eq!(entry.clocks, clocks, "{name}: {}", entry.sequence());
        }
    }
}
