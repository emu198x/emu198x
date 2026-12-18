//! The MC68010's loop mode.
//!
//! A `DBcc` that branches back four bytes, to a one-word instruction from the
//! list below, puts the 68010 in loop mode. It then holds the looped
//! instruction, the `DBcc` and its displacement, and fetches none of them again
//! until the loop ends. Only operand reads and writes reach the bus.
//!
//! Motorola, *MC68010/MC68012 16-/32-Bit Virtual Memory Microprocessors*
//! (Advance Information, 1985), section 7.1.3:
//!
//! - The loop is entered when the instruction at the branch address is
//!   fetched, so the looped instruction and the `DBcc` are each fetched twice.
//! - Interrupts are taken after the `DBcc`, never after the looped
//!   instruction. An interrupt ends loop mode, and the loop is entered again
//!   once the handler returns.
//! - With T set, trace follows both instructions, so there is no loop mode.
//!
//! Tables 7-6, 7-8, 7-10, 7-14, 7-16 and 7-20 give the time of a pass in
//! three cases: the loop continues, the condition ends it, or the count runs
//! out. Each table entry is the looped instruction's usual time without its
//! prefetch, plus:
//!
//! - **extra** clocks the instruction takes in loop mode;
//! - when the loop continues, 6 clocks of `DBcc`;
//! - when the condition ends it, **condition** clocks, then two fetches;
//! - when the count runs out, **expired** clocks, then two fetches. Unlike a
//!   `DBcc` outside loop mode, it does not read the word after its
//!   displacement.

/// The clocks a looped instruction adds to the pass in each case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LoopClocks {
    /// Added to the looped instruction, where its prefetch would be.
    pub(crate) extra: u8,
    /// Spent by a `DBcc` whose condition ends the loop, before the refill.
    pub(crate) condition: u8,
    /// Spent by a `DBcc` whose count runs out, before the refill.
    pub(crate) expired: u8,
}

/// Clocks a `DBcc` takes in loop mode when it branches.
pub(crate) const LOOP_BRANCH_CLOCKS: u8 = 6;

/// Whether `opcode` is a `DBcc`.
pub(crate) const fn is_dbcc(opcode: u16) -> bool {
    opcode & 0xF0F8 == 0x50C8
}

/// The loop mode clocks of `opcode`, or `None` if it cannot be looped.
///
/// The instructions and addressing modes are Table 7-3's.
pub(crate) fn loop_clocks(opcode: u16) -> Option<LoopClocks> {
    let clocks = |extra, condition, expired| {
        Some(LoopClocks {
            extra,
            condition,
            expired,
        })
    };
    // (An), (An)+ or -(An).
    let indirect = |mode: u16| matches!(mode, 2..=4);
    let ea_mode = (opcode >> 3) & 7;
    let size = (opcode >> 6) & 3;
    let long = size == 2;

    match opcode >> 12 {
        // MOVE.B, MOVE.L, MOVE.W.
        1..=3 => {
            let long = opcode >> 12 == 2;
            let destination = (opcode >> 6) & 7;
            let from_register = ea_mode <= 1;
            // Byte moves cannot read an address register.
            if ea_mode == 1 && opcode >> 12 == 1 {
                return None;
            }
            // A register goes only to (An) or (An)+.
            if !indirect(destination) || from_register && destination == 4 {
                return None;
            }
            if !from_register && !indirect(ea_mode) {
                return None;
            }
            let extra = if destination == 4 { 2 } else { 0 };
            match (from_register, long) {
                (true, false) => clocks(0, 6, 4),
                (true, true) => clocks(0, 4, 2),
                (false, false) => clocks(extra, 4, 2),
                (false, true) => clocks(extra, 4, 0),
            }
        }
        // CLR, NEG, NEGX, NOT, TST and NBCD.
        4 => {
            if !indirect(ea_mode) {
                return None;
            }
            match opcode & 0xFF00 {
                _ if opcode & 0xFFC0 == 0x4800 => clocks(4, 4, 2),
                0x4200 if size != 3 => clocks(0, 6, 4),
                0x4000 | 0x4400 | 0x4600 if size != 3 => clocks(2, 4, 2),
                0x4A00 if size != 3 => {
                    if long {
                        clocks(4, 4, 0)
                    } else {
                        clocks(2, 4, 2)
                    }
                }
                _ => None,
            }
        }
        // OR, SUB, CMP, EOR, AND, ADD, and their address and extended forms.
        8 | 9 | 0xB..=0xD => {
            let family = opcode >> 12;
            let opmode = (opcode >> 6) & 7;
            // ABCD, SBCD: -(Ay),-(Ax).
            if matches!(family, 8 | 0xC) && opcode & 0x01F8 == 0x0108 {
                return clocks(4, 4, 2);
            }
            // ADDX, SUBX: -(Ay),-(Ax).
            if matches!(family, 9 | 0xD) && opcode & 0x0138 == 0x0108 && size != 3 {
                return if long {
                    clocks(0, 4, 2)
                } else {
                    clocks(2, 4, 2)
                };
            }
            // CMPM (Ay)+,(Ax)+.
            if family == 0xB && opcode & 0x0138 == 0x0108 && size != 3 {
                return if long {
                    clocks(2, 4, 0)
                } else {
                    clocks(0, 4, 2)
                };
            }
            if !indirect(ea_mode) || family == 0xC && opmode == 3 || family == 0xC && opmode == 7 {
                // MULU, MULS.
                return None;
            }
            match (family, opmode) {
                // DIVU, DIVS.
                (8, 3 | 7) => None,
                // CMP <ea>,Dn. Outside loop mode CMP.L from memory takes two
                // clocks less than the manual says, as photographs of a real
                // 68010 show (`motorola-68010/tests/instruction_timing.rs`).
                // In loop mode it takes the two back: Table 7-10 gives 18
                // clocks a pass. No photograph covers a CMP loop.
                (0xB, 0..=2) => {
                    if opmode == 2 {
                        clocks(4, 4, 0)
                    } else {
                        clocks(2, 4, 2)
                    }
                }
                // CMPA <ea>,An.
                (0xB, 3) => clocks(0, 4, 2),
                (0xB, 7) => clocks(2, 4, 0),
                // EOR Dn,<ea>.
                (0xB, 4..=6) => clocks(2, 4, 2),
                // SUB.L <ea>,Dn is two clocks quicker than ADD.L in Table 7-10.
                (9, 2) => clocks(4, 4, 2),
                // ADD, AND, OR, SUB <ea>,Dn.
                (_, 0..=2) => clocks(6, 4, 2),
                // ADDA, SUBA <ea>,An.
                (9 | 0xD, 3) => clocks(4, 4, 2),
                (9 | 0xD, 7) => clocks(6, 4, 2),
                // ADD, AND, OR, SUB Dn,<ea>.
                (_, 4..=6) => clocks(2, 4, 2),
                _ => None,
            }
        }
        // ASL, ASR, LSL, LSR, ROL, ROR, ROXL, ROXR <ea>, by one.
        0xE if opcode & 0xF8C0 == 0xE0C0 && indirect(ea_mode) => clocks(4, 4, 2),
        _ => None,
    }
}

impl crate::Cpu68000 {
    /// Run a `DBcc` that the loop holds: branch back without fetching, or
    /// leave loop mode and refill the prefetch from the next instruction.
    pub(crate) fn execute_dbcc_in_loop_mode(&mut self, looped: u16, cond: u8, reg: usize) {
        use crate::microcode::MicroOp;
        let clocks = loop_clocks(looped).expect("a looped instruction is loopable");
        let exit_clocks = if self.check_condition(cond) {
            clocks.condition
        } else {
            let counter = (self.regs.d[reg] & 0xFFFF) as u16;
            let decremented = counter.wrapping_sub(1);
            self.regs.d[reg] = (self.regs.d[reg] & 0xFFFF_0000) | u32::from(decremented);
            if decremented != 0xFFFF {
                // The looped instruction is two bytes before this DBcc, which
                // is two-byte aligned like any instruction.
                let looped_at = self.instr_start_pc.wrapping_sub(2);
                self.micro_ops.clear();
                self.micro_ops.push(MicroOp::Internal(LOOP_BRANCH_CLOCKS));
                self.irc = looped;
                self.irc_addr = looped_at;
                // The DBcc is the next word. Loop mode holds it, but a CPU
                // restored from a save made now is out of loop mode and
                // fetches it.
                self.next_fetch_addr = self.instr_start_pc;
                self.regs.pc = self.next_fetch_addr;
                self.micro_ops.push(MicroOp::PromoteIRC);
                return;
            }
            clocks.expired
        };
        self.loop_opcode = None;
        if exit_clocks > 0 {
            self.micro_ops.push(MicroOp::Internal(exit_clocks));
        }
        self.micro_ops.push(MicroOp::FetchIRC);
    }
}
