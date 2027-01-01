//! Instruction decoding and follow-up state machine for the 68000.
//!
//! The 68000 executes instructions in multiple phases tracked by follow-up
//! tags. The first call to `decode_and_execute` decodes the opcode in IR
//! and sets up the initial follow-up tag. Subsequent calls route through
//! `continue_instruction` which advances through the tag state machine:
//!
//! ```text
//! FETCH_SRC_EA -> FETCH_SRC_DATA -> FETCH_DST_EA -> FETCH_DST_DATA
//!     -> EXECUTE -> WRITEBACK
//! ```
//!
//! Not every instruction uses all phases. MOVEQ has no follow-ups at all.
//! LEA skips data fetch. CMP skips writeback. The tag values let each
//! instruction define its own path through the pipeline.

use crate::addressing::AddrMode;
use crate::alu::Size;
use crate::cpu::{
    AluOp, BitOp, Cpu68000, State, TAG_ADDX_READ_DST, TAG_ADDX_READ_SRC, TAG_ADDX_WRITE,
    TAG_AE_FETCH_VECTOR, TAG_AE_FINISH, TAG_AE_FMT_A_STEP, TAG_AE_PUSH_FAULT, TAG_AE_PUSH_INFO,
    TAG_AE_PUSH_IR, TAG_AE_PUSH_SR, TAG_BCC_EXECUTE, TAG_BCD_DST_READ, TAG_BCD_SRC_READ,
    TAG_BSR_EXECUTE, TAG_CHK_EXECUTE, TAG_DATA_DST_LONG, TAG_DATA_SRC_LONG, TAG_DBCC_EXECUTE,
    TAG_EA_DST_DISP, TAG_EA_DST_LONG, TAG_EA_DST_PCDISP, TAG_EA_FF_AFTER_BD,
    TAG_EA_FF_INDIRECT_DONE, TAG_EA_FF_STREAM, TAG_EA_SRC_DISP, TAG_EA_SRC_LONG, TAG_EA_SRC_PCDISP,
    TAG_EXC_FETCH_VECTOR, TAG_EXC_FINISH, TAG_EXC_IACK_68000, TAG_EXC_IACK_68010,
    TAG_EXC_IACK_COMPLETE, TAG_EXC_STACK_FORMAT, TAG_EXC_STACK_INSTR_ADDR_HI,
    TAG_EXC_STACK_INSTR_ADDR_LO, TAG_EXC_STACK_PC_HI, TAG_EXC_STACK_PC_LO, TAG_EXC_STACK_SR,
    TAG_EXC_SYNC_FORMAT, TAG_EXC_SYNC_PC_HI, TAG_EXC_SYNC_SR, TAG_EXECUTE, TAG_FETCH_DST_DATA,
    TAG_FETCH_DST_EA, TAG_FETCH_SRC_DATA, TAG_FETCH_SRC_EA, TAG_JSR_EXECUTE, TAG_JUMP_ABS_LO,
    TAG_LINK_DISP, TAG_LONG_BRANCH_LO, TAG_MOVEM_NEXT, TAG_MOVEM_RESOLVE_EA, TAG_MOVEM_STORE,
    TAG_MOVEP_TRANSFER, TAG_MOVES_DONE, TAG_MULDIV_EXECUTE, TAG_RETURN_PC_HI, TAG_RETURN_PC_LO,
    TAG_RETURN_SR, TAG_RTE_READ_FMT2_HI, TAG_RTE_READ_FMT2_LO, TAG_RTE_READ_FMTA_STEP,
    TAG_RTE_READ_FORMAT, TAG_RTE_READ_PC_HI, TAG_RTE_READ_PC_LO, TAG_RTE_READ_SR, TAG_RTR_READ_CCR,
    TAG_RTR_READ_PC_HI, TAG_RTR_READ_PC_LO, TAG_RTS_PC_HI, TAG_RTS_PC_LO, TAG_SR_REFETCH,
    TAG_STOP_WAIT, TAG_UNLK_POP_HI, TAG_UNLK_POP_LO, TAG_WRITEBACK,
};
use crate::interrupt_sample::SamplePoints;
use crate::microcode::MicroOp;

impl Cpu68000 {
    /// Begin reading an RTE frame from the currently selected stack and
    /// remember that bank until the frame has been consumed.
    fn begin_rte_frame(&mut self) {
        self.rte_stack_bank = self.regs.active_stack_bank();
        if self.mc68000_timing() && !self.variant_six_word_frame {
            self.micro_ops.clear();
            self.begin_68000_return();
            return;
        }
        self.addr = self.regs.active_sp();
        self.followup_tag = TAG_RTE_READ_SR;
        self.micro_ops.clear();
        self.micro_ops.push(MicroOp::ReadWord);
        self.micro_ops.push(MicroOp::Execute);
    }

    /// Read a 68000 RTE or RTR frame in the order the 68000 does: the PC's
    /// high word, then SR (or CCR), then the PC's low word (SingleStepTests).
    /// The stack pointer moves once the whole frame is read.
    fn begin_68000_return(&mut self) {
        self.src_val = self.regs.active_sp();
        self.addr = self.src_val.wrapping_add(2);
        self.followup_tag = TAG_RETURN_PC_HI;
        self.micro_ops.push(MicroOp::ReadWord);
        self.micro_ops.push(MicroOp::Execute);
    }

    /// Advance the stack bank captured by [`Self::begin_rte_frame`].
    fn advance_rte_stack(&mut self, bytes: u32) {
        self.addr = self.addr.wrapping_add(bytes);
        self.regs.set_stack_pointer(self.rte_stack_bank, self.addr);
    }

    /// Restore the state buffered from a complete RTE frame and resume
    /// instruction fetch.
    fn finish_rte_frame(&mut self) {
        self.regs.sr = self.rte_saved_sr;
        self.regs.pc = self.rte_saved_pc;
        self.next_fetch_addr = self.regs.pc;
        self.micro_ops.clear();
        self.micro_ops.push(MicroOp::FetchIRC);
        self.micro_ops.push(MicroOp::PromoteIRC);
        self.in_followup = false;
    }

    /// The addressing mode an effective-address field names. Mode 7 with
    /// register 5-7 names none on any 680x0, so the instruction is illegal
    /// and this returns `None` once its exception has begun: line F for an
    /// $Fxxx (coprocessor) opcode, as WinUAE's op_illg does, otherwise the
    /// illegal-instruction exception. Public for the variant decode hooks.
    pub fn ea_mode(&mut self, mode: u8, reg: u8) -> Option<AddrMode> {
        let decoded = AddrMode::decode(mode, reg);
        if decoded.is_none() {
            let vector = if self.ir & 0xF000 == 0xF000 { 11 } else { 4 };
            self.begin_group1_exception(vector, self.instr_start_pc);
        }
        decoded
    }

    /// Queue an ADDX/SUBX operand read from -(An). The 68000 reads a long's
    /// low word first, as the address counts down (SingleStepTests).
    fn queue_extended_read_ops(&mut self, size: Size) {
        if self.mc68000_timing() && size == Size::Long {
            self.micro_ops.push(MicroOp::ReadLongLo);
            self.micro_ops.push(MicroOp::ReadLongHi);
        } else {
            self.queue_read_ops(size);
        }
    }

    /// Work out a 68000 JMP/JSR target straight from the extension words.
    /// The 68000 does not refill the prefetch past them, since it is about
    /// to jump, and it spends two clocks on a displacement or short
    /// address and six on an index (SingleStepTests, Moira). Only an
    /// absolute long address refills once, for its low word.
    fn begin_68000_jump_address(&mut self) {
        let Some(mode) = self.src_mode else {
            return;
        };
        let brief_index = |cpu: &Self, ext: u16| -> u32 {
            let reg = ((ext >> 12) & 7) as usize;
            let value = if ext & 0x8000 != 0 {
                cpu.regs.a(reg)
            } else {
                cpu.regs.d[reg]
            };
            let index = if ext & 0x0800 != 0 {
                value
            } else {
                value as i16 as i32 as u32
            };
            index.wrapping_add((ext & 0xFF) as i8 as i32 as u32)
        };
        let (addr, clocks) = match mode {
            AddrMode::AddrInd(r) => (self.regs.a(r as usize), 0),
            AddrMode::AddrIndDisp(r) => (
                self.regs
                    .a(r as usize)
                    .wrapping_add(self.irc as i16 as i32 as u32),
                2,
            ),
            AddrMode::AddrIndIndex(r) => (
                self.regs
                    .a(r as usize)
                    .wrapping_add(brief_index(self, self.irc)),
                6,
            ),
            AddrMode::AbsShort => (self.irc as i16 as i32 as u32, 2),
            AddrMode::PcDisp => (self.irc_addr.wrapping_add(self.irc as i16 as i32 as u32), 2),
            AddrMode::PcIndex => (self.irc_addr.wrapping_add(brief_index(self, self.irc)), 6),
            AddrMode::AbsLong => {
                self.src_val = u32::from(self.irc) << 16;
                self.followup_tag = TAG_JUMP_ABS_LO;
                self.micro_ops.push(MicroOp::FetchIRC);
                self.micro_ops.push(MicroOp::Execute);
                return;
            }
            // Not control addresses; the opcode checks reject them.
            _ => (0, 0),
        };
        self.addr = addr;
        if clocks > 0 {
            self.micro_ops.push(MicroOp::Internal(clocks));
        }
        self.followup_tag = TAG_JSR_EXECUTE;
        self.micro_ops.push(MicroOp::Execute);
    }

    /// Queue the internal clocks an operation spends on registers alone.
    /// A CPU with a minimum per instruction already counts them.
    pub(crate) fn push_execution_clocks(&mut self, clocks: u8) {
        if self.variant_minimum_clocks.is_none() {
            self.micro_ops.push(MicroOp::Internal(clocks));
        }
    }

    /// Decode the opcode in IR and begin execution.
    ///
    /// If `in_followup` is set, routes to `continue_instruction` instead.
    /// Otherwise, decodes the opcode and sets up the initial follow-up tag
    /// and micro-op sequence.
    pub fn decode_and_execute(&mut self) {
        if self.in_followup {
            self.continue_instruction();
            return;
        }

        // The previous instruction began with T1 set and has completed,
        // including the prefetch that promoted this one, so trace takes this
        // instruction's place. It executes when the trace handler returns.
        if self.trace_pending.is_some() {
            self.begin_group1_exception(9, self.instr_start_pc);
            return;
        }
        // This is the instruction boundary: the previous instruction, or
        // exception processing, has completed with its final prefetch. An
        // interrupt latched at that prefetch takes this instruction's place,
        // which executes when the handler returns (MC68000 User's Manual
        // 6.3.2: pending interrupts are detected between instructions).
        // In loop mode the 68010 takes interrupts after the DBcc, not before
        // it (MC68010 data sheet, 1985, section 7.1.3). Loop mode latches the
        // level only as the DBcc hands back to the looped instruction, so
        // this holds back the edge-triggered level 7.
        let looping_dbcc = self.loop_opcode.is_some() && crate::loop_mode::is_dbcc(self.ir);
        if !looping_dbcc && let Some(level) = self.take_interrupt_at_boundary() {
            self.initiate_interrupt_exception(level, self.instr_start_pc);
            return;
        }
        // T1 as an instruction begins decides whether it is traced, so the
        // instruction that sets T1 is not traced and the one that clears it is.
        if self.regs.sr & 0x8000 != 0 {
            self.trace_pending = Some(self.instr_start_pc);
        }

        if let Some(minimum) = self.variant_minimum_clocks {
            let clocks = self.clocks_owed() + i32::from(minimum(self));
            self.restore_clocks_owed(clocks);
        }

        let opcode = self.ir;
        self.interrupt_history
            .set_lookback(if self.mc68010_timing() {
                crate::interrupt_sample::lookback(opcode, SamplePoints::Mc68010)
            } else if self.mc68000_timing() {
                crate::interrupt_sample::lookback(opcode, SamplePoints::Mc68000)
            } else {
                0
            });

        // The groups below assume a valid opcode, and would run many invalid
        // ones as their neighbours. The later CPUs' own opcodes and modes go
        // through the variant hook, so they are not held to these rules.
        if self.mc68000_timing()
            && !self.mc68010_timing()
            && crate::legality::is_illegal_on_68000(opcode)
        {
            self.begin_group1_exception(4, self.instr_start_pc);
            return;
        }

        // --- MOVE.b/w/l (0x1xxx, 0x2xxx, 0x3xxx) ---
        // Top 2 bits = 00, next 2 bits encode size (non-zero)
        if (opcode & 0xC000) == 0 && (opcode & 0x3000) != 0 {
            let size = match (opcode >> 12) & 3 {
                1 => Size::Byte,
                2 => Size::Long,
                3 => Size::Word,
                _ => unreachable!(),
            };
            let src_mode_bits = ((opcode >> 3) & 7) as u8;
            let src_reg = (opcode & 7) as u8;
            let dst_reg = ((opcode >> 9) & 7) as u8;
            let dst_mode_bits = ((opcode >> 6) & 7) as u8;

            self.size = size;
            let Some(mode) = self.ea_mode(src_mode_bits, src_reg) else {
                return;
            };
            self.src_mode = Some(mode);
            let Some(mode) = self.ea_mode(dst_mode_bits, dst_reg) else {
                return;
            };
            self.dst_mode = Some(mode);
            self.in_followup = true;
            self.followup_tag = TAG_FETCH_SRC_EA;
            self.continue_instruction();
            return;
        }

        // --- CMPM (1011 Rx 1 ss 001 Ry) — must check before general EOR ---
        if (opcode & 0xF000) == 0xB000 {
            let opmode = (opcode >> 6) & 7;
            let ea_mode_bits = ((opcode >> 3) & 7) as u8;

            // CMPM: opmodes 4-6 with EA mode 001 (postincrement)
            if (4..=6).contains(&opmode) && ea_mode_bits == 1 {
                let rx = ((opcode >> 9) & 7) as u8;
                let ry = (opcode & 7) as u8;
                let size = match opmode {
                    4 => Size::Byte,
                    5 => Size::Word,
                    6 => Size::Long,
                    _ => unreachable!(),
                };

                self.alu_op = AluOp::Cmp;
                self.size = size;
                self.src_mode = Some(AddrMode::AddrIndPostInc(ry));
                self.dst_mode = Some(AddrMode::AddrIndPostInc(rx));
                self.in_followup = true;
                self.followup_tag = TAG_FETCH_SRC_EA;
                self.continue_instruction();
                return;
            }
        }

        // --- ADDX/SUBX (register and memory modes) ---
        // ADDX: 1101 RRR 1 SS 00 M YYY, SUBX: 1001 RRR 1 SS 00 M YYY
        if matches!(opcode & 0xF000, 0xD000 | 0x9000) {
            let opmode = (opcode >> 6) & 7;
            let ea_mode_bits = ((opcode >> 3) & 7) as u8;
            // Opmodes 4-6 with ea_mode 0 (Dy,Dx) or 1 (-(Ay),-(Ax))
            if (4..=6).contains(&opmode) && ea_mode_bits <= 1 {
                let is_add = (opcode & 0xF000) == 0xD000;
                let rx = ((opcode >> 9) & 7) as u8;
                let ry = (opcode & 7) as u8;
                let size = match opmode {
                    4 => Size::Byte,
                    5 => Size::Word,
                    6 => Size::Long,
                    _ => unreachable!(),
                };
                self.size = size;

                if ea_mode_bits == 0 {
                    // Register mode: Dy,Dx
                    let src = self.regs.d[ry as usize];
                    let dst = self.regs.d[rx as usize];
                    let (result, new_sr) = if is_add {
                        crate::alu::addx(src, dst, size, self.regs.sr)
                    } else {
                        crate::alu::subx(src, dst, size, self.regs.sr)
                    };
                    self.regs.sr = new_sr;
                    let reg = &mut self.regs.d[rx as usize];
                    *reg = match size {
                        Size::Byte => (*reg & 0xFFFF_FF00) | (result & 0xFF),
                        Size::Word => (*reg & 0xFFFF_0000) | (result & 0xFFFF),
                        Size::Long => result,
                    };
                    if size == Size::Long {
                        let clocks = if self.mc68010_timing() { 2 } else { 4 };
                        self.push_execution_clocks(clocks);
                    }
                } else {
                    // Memory mode: -(Ay),-(Ax) — uses followup tags
                    self.ea_reg = ry;
                    self.src_val = rx as u32; // stash Ax index
                    self.alu_op = if is_add { AluOp::Add } else { AluOp::Sub };
                    self.in_followup = true;
                    // Pre-decrement source (Ay)
                    let dec = if ry == 7 && size == Size::Byte {
                        2
                    } else {
                        size.bytes()
                    };
                    self.addr = self.regs.a(ry as usize).wrapping_sub(dec);
                    self.regs.set_a(ry as usize, self.addr);
                    self.ae_undo_reg = Some((ry, dec, false, false));
                    let d: u8 = 2;
                    if d > 0 {
                        self.micro_ops.push(MicroOp::Internal(d));
                    }
                    self.followup_tag = TAG_ADDX_READ_SRC;
                    self.queue_extended_read_ops(size);
                    self.micro_ops.push(MicroOp::Execute);
                }
                return;
            }
        }

        // --- EXG (0xCxxx with specific opmodes) ---
        if (opcode & 0xF000) == 0xC000 {
            let opmode5 = ((opcode >> 3) & 0x1F) as u8;
            if (opcode & 0x0100) != 0 && matches!(opmode5, 0x08 | 0x09 | 0x11) {
                let rx = ((opcode >> 9) & 7) as usize;
                let ry = (opcode & 7) as usize;
                match opmode5 {
                    0x08 => {
                        // EXG Dx,Dy
                        self.regs.d.swap(rx, ry);
                    }
                    0x09 => {
                        // EXG Ax,Ay
                        let tmp = self.regs.a(rx);
                        self.regs.set_a(rx, self.regs.a(ry));
                        self.regs.set_a(ry, tmp);
                    }
                    0x11 => {
                        // EXG Dx,Ay
                        let tmp = self.regs.d[rx];
                        self.regs.d[rx] = self.regs.a(ry);
                        self.regs.set_a(ry, tmp);
                    }
                    _ => {}
                }
                self.push_execution_clocks(2);
                return;
            }
        }

        // --- ABCD (0xC100) / SBCD (0x8100) ---
        // ABCD: 1100 Rx 10000 M Ry, SBCD: 1000 Rx 10000 M Ry
        if matches!(opcode & 0xF000, 0xC000 | 0x8000) {
            let opmode = (opcode >> 6) & 7;
            let ea_mode_bits = ((opcode >> 3) & 7) as u8;
            if opmode == 4 && ea_mode_bits <= 1 {
                let is_add = (opcode & 0xF000) == 0xC000;
                let rx = ((opcode >> 9) & 7) as u8;
                let ry = (opcode & 7) as u8;

                if ea_mode_bits == 0 {
                    // Register mode: Dy,Dx (SBCD) or Dy,Dx (ABCD)
                    let src = (self.regs.d[ry as usize] & 0xFF) as u8;
                    let dst = (self.regs.d[rx as usize] & 0xFF) as u8;
                    let x = self.x_flag();
                    let (result, carry, overflow) = if is_add {
                        self.bcd_add(src, dst, x)
                    } else {
                        self.bcd_sub(dst, src, x)
                    };
                    self.regs.d[rx as usize] =
                        (self.regs.d[rx as usize] & 0xFFFF_FF00) | u32::from(result);
                    self.set_bcd_flags(result, carry, overflow);
                    let d: u8 = 2;
                    if d > 0 {
                        self.micro_ops.push(MicroOp::Internal(d));
                    }
                } else {
                    // Memory mode: -(Ay),-(Ax)
                    let dec_src = if ry == 7 { 2u32 } else { 1 };
                    self.addr = self.regs.a(ry as usize).wrapping_sub(dec_src);
                    self.regs.set_a(ry as usize, self.addr);

                    // Stash state: is_add in movem_is_write, rx in ea_reg
                    self.movem_is_write = is_add;
                    self.ea_reg = rx;

                    let d: u8 = 2;
                    if d > 0 {
                        self.micro_ops.push(MicroOp::Internal(d));
                    }
                    self.micro_ops.push(MicroOp::ReadByte);
                    self.in_followup = true;
                    self.followup_tag = TAG_BCD_SRC_READ;
                    self.micro_ops.push(MicroOp::Execute);
                }
                return;
            }
        }

        // --- MULU/MULS (0xC0C0/0xC1C0) / DIVU/DIVS (0x80C0/0x81C0) ---
        if matches!(opcode & 0xF000, 0xC000 | 0x8000) {
            let opmode = (opcode >> 6) & 7;
            if opmode == 3 || opmode == 7 {
                self.size = Size::Word;
                let ea_mode_bits = ((opcode >> 3) & 7) as u8;
                let ea_reg = (opcode & 7) as u8;
                let Some(mode) = self.ea_mode(ea_mode_bits, ea_reg) else {
                    return;
                };
                self.src_mode = Some(mode);
                self.in_followup = true;
                self.followup_tag = TAG_FETCH_SRC_EA;
                self.continue_instruction();
                return;
            }
        }

        // --- PACK / UNPK (0x8140 / 0x8180) — 68020+ only ---
        // These sit in the OR (0x8xxx) opmode-5/6 space with EA mode
        // bits that the general OR decode below would otherwise treat
        // as an (illegal) OR in the Dn→EA direction. Intercept them
        // first and route to the variant hook; the 68000/68010 take
        // ILLEGAL (no hook), which is the correct behaviour there.
        if (opcode & 0xF1F0) == 0x8140 || (opcode & 0xF1F0) == 0x8180 {
            if !self.try_variant_decode(opcode) {
                self.begin_group1_exception(4, self.instr_start_pc);
            }
            return;
        }

        // --- ADD/SUB/CMP/EOR/AND/OR (general register-EA form) ---
        // 0xBxxx: CMP (opmodes 0-2), EOR (opmodes 4-6), CMPA (3/7).
        if matches!(opcode & 0xF000, 0xD000 | 0x9000 | 0xB000 | 0xC000 | 0x8000) {
            let reg = ((opcode >> 9) & 7) as u8;
            let opmode = (opcode >> 6) & 7;

            let op = match opcode & 0xF000 {
                0xD000 => AluOp::Add,
                0x9000 => AluOp::Sub,
                0xB000 => {
                    if (4..=6).contains(&opmode) {
                        AluOp::Eor
                    } else {
                        AluOp::Cmp
                    }
                }
                0xC000 => AluOp::And,
                0x8000 => AluOp::Or,
                _ => unreachable!(),
            };

            // Handle all opmodes: 0-2 = EA→Dn, 4-6 = Dn→EA, 3/7 = ADDA/SUBA/CMPA
            if (opmode != 3 && opmode != 7) || matches!(opcode & 0xF000, 0xD000 | 0x9000 | 0xB000) {
                let size = match opmode {
                    0 | 4 => Size::Byte,
                    1 | 5 | 3 => Size::Word,
                    2 | 6 | 7 => Size::Long,
                    _ => unreachable!(),
                };
                let to_reg = opmode <= 2;
                let ea_mode_bits = ((opcode >> 3) & 7) as u8;
                let ea_reg = (opcode & 7) as u8;
                let Some(ea_mode) = self.ea_mode(ea_mode_bits, ea_reg) else {
                    return;
                };

                // ADDA/SUBA/CMPA: source is EA, destination is An
                let is_addr =
                    matches!(opmode, 3 | 7) && matches!(opcode & 0xF000, 0xD000 | 0x9000 | 0xB000);

                self.alu_op = op;
                self.size = size;
                self.src_mode = if to_reg || is_addr {
                    Some(ea_mode)
                } else {
                    Some(AddrMode::DataReg(reg))
                };
                self.dst_mode = if to_reg {
                    Some(AddrMode::DataReg(reg))
                } else if is_addr {
                    Some(AddrMode::AddrReg(reg))
                } else {
                    Some(ea_mode)
                };
                self.in_followup = true;
                self.followup_tag = TAG_FETCH_SRC_EA;
                self.continue_instruction();
                return;
            }
        }

        // --- ADDQ/SUBQ (0x5xxx with size != 3) ---
        // Also handles DBcc (size == 3, EA mode == 001) and Scc (size == 3, other EA)
        if (opcode & 0xF000) == 0x5000 {
            let quick_val = {
                let d = (opcode >> 9) & 7;
                if d == 0 { 8 } else { d }
            } as u32;
            let is_sub = (opcode & 0x0100) != 0;
            let opmode = (opcode >> 6) & 3;

            if opmode == 3 {
                // DBcc or Scc
                if (opcode & 0x38) == 0x08 {
                    // DBcc: decrement Dn and branch if not -1.
                    // Save displacement from IRC now, before FetchIRC overwrites it.
                    self.ea_reg = (opcode & 7) as u8;
                    self.src_val = u32::from(self.irc);
                    self.in_followup = true;
                    self.followup_tag = TAG_DBCC_EXECUTE;
                    // The 68000 decides before refilling past the
                    // displacement; TAG_DBCC_EXECUTE refills only when it
                    // falls through.
                    if !self.mc68000_timing() {
                        self.micro_ops.push(MicroOp::FetchIRC);
                    }
                    self.micro_ops.push(MicroOp::Execute);
                    return;
                } else {
                    let ea_mode_bits = ((opcode >> 3) & 7) as u8;
                    let ea_reg = (opcode & 7) as u8;
                    // Mode 111 with reg ≥ 2 (PC-relative / immediate) is
                    // not a data-alterable Scc destination — that
                    // encoding is the 68020 TRAPcc (reg 2/3/4) or
                    // illegal. Route it to the variant hook, which
                    // implements TRAPcc on the 68020+ and takes ILLEGAL
                    // on the 68000/68010.
                    if ea_mode_bits == 7 && ea_reg >= 2 {
                        if !self.try_variant_decode(opcode) {
                            self.begin_group1_exception(4, self.instr_start_pc);
                        }
                        return;
                    }
                    // Scc: set byte to 0xFF or 0x00 based on condition
                    let Some(mode) = self.ea_mode(ea_mode_bits, ea_reg) else {
                        return;
                    };
                    self.dst_mode = Some(mode);
                    self.size = Size::Byte;
                    self.in_followup = true;
                    self.followup_tag = TAG_FETCH_DST_EA;
                    self.continue_instruction();
                    return;
                }
            }

            let size = match opmode {
                0 => Size::Byte,
                1 => Size::Word,
                2 => Size::Long,
                _ => unreachable!(),
            };
            let ea_mode_bits = ((opcode >> 3) & 7) as u8;
            let ea_reg = (opcode & 7) as u8;

            self.alu_op = if is_sub { AluOp::Sub } else { AluOp::Add };
            self.size = size;
            self.src_mode = Some(AddrMode::Immediate);
            self.src_val = quick_val;
            let Some(mode) = self.ea_mode(ea_mode_bits, ea_reg) else {
                return;
            };
            self.dst_mode = Some(mode);
            self.in_followup = true;
            self.followup_tag = TAG_FETCH_DST_EA;
            self.continue_instruction();
            return;
        }

        // --- ANDI/ORI/EORI to CCR/SR ---
        if matches!(opcode, 0x003C | 0x023C | 0x0A3C | 0x007C | 0x027C | 0x0A7C) {
            let is_sr = (opcode & 0x0040) != 0; // bit 6: 0=CCR, 1=SR
            if is_sr && self.check_supervisor() {
                return;
            }
            let imm = self.consume_irc() as u32;
            let op_type = (opcode >> 9) & 7;
            if is_sr {
                let sr32 = u32::from(self.regs.sr);
                let result = match op_type {
                    0 => sr32 | imm, // ORI
                    1 => sr32 & imm, // ANDI
                    5 => sr32 ^ imm, // EORI
                    _ => sr32,
                };
                self.regs.sr = (result as u16) & self.sr_write_mask();
            } else {
                let ccr = u32::from(self.regs.sr & 0xFF);
                let result = match op_type {
                    0 => ccr | (imm & 0x1F), // ORI to CCR
                    1 => ccr & imm,          // ANDI to CCR
                    5 => ccr ^ (imm & 0x1F), // EORI to CCR
                    _ => ccr,
                };
                self.regs.sr = (self.regs.sr & 0xFF00) | (result as u16 & 0xFF);
            }
            if self.mc68010_timing() {
                // The 68010 does not reread the next word.
                self.micro_ops.push_front(MicroOp::Internal(8));
                return;
            }
            self.micro_ops.push(MicroOp::Internal(8));
            if self.mc68000_timing() {
                self.in_followup = true;
                self.followup_tag = TAG_SR_REFETCH;
                self.micro_ops.push(MicroOp::Execute);
            }
            return;
        }

        // --- Bit operations (static/immediate form): BTST/BCHG/BCLR/BSET #n ---
        // 0000 1000 TT MMMRRR (bits 11-8 = 0x08)
        if (opcode & 0xFF00) == 0x0800 {
            let bit_type = ((opcode >> 6) & 3) as u8;
            let ea_mode_bits = ((opcode >> 3) & 7) as u8;
            let ea_reg = (opcode & 7) as u8;
            let bit_num = (self.consume_irc() & 0xFF) as u32;

            if ea_mode_bits == 0 {
                // Register destination: long, bit mod 32
                let bit = bit_num & 31;
                let val = self.regs.d[ea_reg as usize];
                self.regs.sr = if val & (1 << bit) == 0 {
                    self.regs.sr | crate::flags::Z
                } else {
                    self.regs.sr & !crate::flags::Z
                };
                let result = match bit_type {
                    0 => val,               // BTST
                    1 => val ^ (1 << bit),  // BCHG
                    2 => val & !(1 << bit), // BCLR
                    3 => val | (1 << bit),  // BSET
                    _ => val,
                };
                if bit_type != 0 {
                    self.regs.d[ea_reg as usize] = result;
                }
                let extra: u8 = match bit_type {
                    0 => 2,
                    2 => {
                        if bit >= 16 {
                            6
                        } else {
                            4
                        }
                    }
                    _ => {
                        if bit >= 16 {
                            4
                        } else {
                            2
                        }
                    }
                };
                // The prefetch comes before the clocks (SingleStepTests:
                // `r r n2`).
                self.push_trailing_clocks(extra);
            } else {
                // Memory destination: byte, bit mod 8
                self.bit_op = match bit_type {
                    0 => BitOp::Btst,
                    1 => BitOp::Bchg,
                    2 => BitOp::Bclr,
                    3 => BitOp::Bset,
                    _ => BitOp::Btst,
                };
                self.src_val = bit_num;
                self.size = Size::Byte;
                let Some(mode) = self.ea_mode(ea_mode_bits, ea_reg) else {
                    return;
                };
                self.dst_mode = Some(mode);
                self.in_followup = true;
                self.followup_tag = TAG_FETCH_DST_EA;
                // Don't call continue_instruction() here — we already consumed
                // IRC for the bit number, and FetchIRC hasn't run yet.  Pushing
                // Execute lets the FetchIRC complete first so calc_ea_start()
                // in TAG_FETCH_DST_EA reads the correct extension word.
                self.micro_ops.push(MicroOp::Execute);
            }
            return;
        }

        // --- MOVES ($0E00-$0EBF): 68010+ only — illegal on M68000 ---
        if (opcode & 0xFF00) == 0x0E00 && (opcode & 0xC0) != 0xC0 {
            if !self.try_variant_decode(opcode) {
                self.begin_group1_exception(4, self.instr_start_pc);
            }
            return;
        }

        // --- CAS.l ($0EC0): 68020+ only — illegal on M68000 ---
        // Must check before dynamic bit ops which also match $0Exx.
        if (opcode & 0xFFC0) == 0x0EC0 {
            if !self.try_variant_decode(opcode) {
                self.begin_group1_exception(4, self.instr_start_pc);
            }
            return;
        }

        // --- Bit operations (dynamic form): BTST/BCHG/BCLR/BSET Dn ---
        // 0000 RRR 1TT MMMRRR (bit 8 = 1, bits 11-9 = register)
        if (opcode & 0xF000) == 0x0000 && (opcode & 0x0100) != 0 {
            // Exclude MOVEP (ea_mode = 001)
            let ea_mode_bits = ((opcode >> 3) & 7) as u8;
            if ea_mode_bits != 1 {
                let bit_type = ((opcode >> 6) & 3) as u8;
                let bit_reg = ((opcode >> 9) & 7) as usize;
                let ea_reg = (opcode & 7) as u8;
                let bit_num = self.regs.d[bit_reg];

                if ea_mode_bits == 0 {
                    // Register destination: long, bit mod 32
                    let bit = bit_num & 31;
                    let val = self.regs.d[ea_reg as usize];
                    self.regs.sr = if val & (1 << bit) == 0 {
                        self.regs.sr | crate::flags::Z
                    } else {
                        self.regs.sr & !crate::flags::Z
                    };
                    let result = match bit_type {
                        0 => val,
                        1 => val ^ (1 << bit),
                        2 => val & !(1 << bit),
                        3 => val | (1 << bit),
                        _ => val,
                    };
                    if bit_type != 0 {
                        self.regs.d[ea_reg as usize] = result;
                    }
                    let extra: u8 = match bit_type {
                        0 => 2,
                        2 => {
                            if bit >= 16 {
                                6
                            } else {
                                4
                            }
                        }
                        _ => {
                            if bit >= 16 {
                                4
                            } else {
                                2
                            }
                        }
                    };
                    if extra > 0 {
                        self.micro_ops.push(MicroOp::Internal(extra));
                    }
                } else {
                    // Memory destination: byte, bit mod 8
                    self.bit_op = match bit_type {
                        0 => BitOp::Btst,
                        1 => BitOp::Bchg,
                        2 => BitOp::Bclr,
                        3 => BitOp::Bset,
                        _ => BitOp::Btst,
                    };
                    self.src_val = bit_num;
                    self.size = Size::Byte;
                    let Some(mode) = self.ea_mode(ea_mode_bits, ea_reg) else {
                        return;
                    };
                    self.dst_mode = Some(mode);
                    self.in_followup = true;
                    self.followup_tag = TAG_FETCH_DST_EA;
                    self.continue_instruction();
                }
                return;
            }
        }

        // --- MOVEP (0x0108/0x0148/0x0188/0x01C8) ---
        // 0000 DDD 1 OO 001 AAA — bit 8 set, ea_mode=001
        // Falls through from dynamic bit ops which exclude ea_mode=001
        if (opcode & 0xF000) == 0x0000 && (opcode & 0x0100) != 0 {
            let ea_mode_bits = ((opcode >> 3) & 7) as u8;
            if ea_mode_bits == 1 {
                let dn = ((opcode >> 9) & 7) as usize;
                let an = (opcode & 7) as usize;
                let opmode = ((opcode >> 6) & 3) as u8;
                let is_write = opmode & 2 != 0;
                let is_long = opmode & 1 != 0;
                let total_bytes: u8 = if is_long { 4 } else { 2 };

                // Consume displacement from IRC
                let disp = self.consume_irc() as i16;
                self.addr = (self.regs.a(an) as i32).wrapping_add(i32::from(disp)) as u32;
                self.program_space_access = false;

                // Pack state: movem_idx = byte index, ea_reg = dn, movem_an_reg = total
                self.movem_idx = 0;
                self.ea_reg = dn as u8;
                self.movem_an_reg = total_bytes;
                self.movem_is_write = is_write;

                if is_write {
                    // Write first byte (MSB of Dn)
                    let shift = (u32::from(total_bytes) - 1) * 8;
                    self.data = (self.regs.d[dn] >> shift) & 0xFF;
                    self.micro_ops.push(MicroOp::WriteByte);
                } else {
                    self.micro_ops.push(MicroOp::ReadByte);
                }

                self.in_followup = true;
                self.followup_tag = TAG_MOVEP_TRANSFER;
                self.micro_ops.push(MicroOp::Execute);
                return;
            }
        }

        // --- ALU immediate (ORI, ANDI, SUBI, ADDI, EORI, CMPI) ---
        if matches!(
            opcode & 0xFF00,
            0x0000 | 0x0200 | 0x0400 | 0x0600 | 0x0A00 | 0x0C00
        ) {
            let op = match (opcode >> 9) & 7 {
                0 => AluOp::Or,
                1 => AluOp::And,
                2 => AluOp::Sub,
                3 => AluOp::Add,
                5 => AluOp::Eor,
                6 => AluOp::Cmp,
                _ => {
                    // Bit operations or other 0x0xxx — not handled here
                    self.begin_group1_exception(4, self.instr_start_pc);
                    return;
                }
            };
            let size = match (opcode >> 6) & 3 {
                0 => Size::Byte,
                1 => Size::Word,
                2 => Size::Long,
                _ => {
                    // Size 3: CAS on 68020+, illegal on M68000.
                    if !self.try_variant_decode(opcode) {
                        self.begin_group1_exception(4, self.instr_start_pc);
                    }
                    return;
                }
            };
            let ea_mode_bits = ((opcode >> 3) & 7) as u8;
            let ea_reg = (opcode & 7) as u8;

            self.alu_op = op;
            self.size = size;
            self.src_mode = Some(AddrMode::Immediate);
            let Some(mode) = self.ea_mode(ea_mode_bits, ea_reg) else {
                return;
            };
            self.dst_mode = Some(mode);
            self.in_followup = true;
            self.followup_tag = TAG_FETCH_SRC_DATA;
            self.continue_instruction();
            return;
        }

        // --- MOVEQ (0x7xxx with bit 8 = 0) ---
        if (opcode & 0xF100) == 0x7000 {
            let reg = ((opcode >> 9) & 7) as usize;
            let val = (opcode & 0xFF) as i8 as i32 as u32;
            self.regs.d[reg] = val;
            self.set_flags_move(val, Size::Long);
            return;
        }

        // --- Shifts and Rotates (0xExxx) ---
        if (opcode & 0xF000) == 0xE000 {
            let size_bits = ((opcode >> 6) & 3) as u8;

            if size_bits == 3 {
                // Bit 11 separates memory shifts (0) from bit field instructions (1).
                if (opcode & 0x0800) != 0 {
                    // Bit field instructions (BFTST/BFEXTU/BFEXTS/BFINS/BFSET/
                    // BFCLR/BFCHG/BFFFO) are 68020+ only — illegal on M68000.
                    if !self.try_variant_decode(opcode) {
                        self.begin_group1_exception(4, self.instr_start_pc);
                    }
                    return;
                }

                // Memory shift: 1110 0TT D 11 MMMRRR — shift by 1, word size
                let shift_type = ((opcode >> 9) & 3) as u8;
                let direction = (opcode >> 8) & 1; // 0=right, 1=left
                let ea_mode_bits = ((opcode >> 3) & 7) as u8;
                let ea_reg = (opcode & 7) as u8;

                self.size = Size::Word;
                self.src_val = (shift_type as u32) | ((direction as u32) << 4) | (1 << 8);
                let Some(mode) = self.ea_mode(ea_mode_bits, ea_reg) else {
                    return;
                };
                self.dst_mode = Some(mode);
                self.in_followup = true;
                self.followup_tag = TAG_FETCH_DST_EA;
                self.continue_instruction();
            } else {
                // Register shift: 1110 CCC D SS I/R TT RRR
                let count_reg = ((opcode >> 9) & 7) as u8;
                let direction = (opcode >> 8) & 1;
                let size = match size_bits {
                    0 => Size::Byte,
                    1 => Size::Word,
                    2 => Size::Long,
                    _ => unreachable!(),
                };
                let ir_bit = (opcode >> 5) & 1;
                let shift_type = ((opcode >> 3) & 3) as u8;
                let reg = (opcode & 7) as u8;

                let count = if ir_bit == 0 {
                    // Immediate: 1-8 (0 encodes 8)
                    let c = count_reg as u32;
                    if c == 0 { 8 } else { c }
                } else {
                    // Register: mod 64
                    self.regs.d[count_reg as usize] & 63
                };

                self.perform_shift(reg, count, direction as u8, shift_type, size);

                // 68000: 6+2n (byte/word), 8+2n (long) — the internal
                // delay scales with the shift count. The 68020+ barrel
                // shifter completes in constant time regardless of
                // count, so drop the per-count term on those variants.
                let base = if size == Size::Long { 4u8 } else { 2u8 };
                let delay = if self.variant_constant_shift_timing {
                    base
                } else {
                    base + (count as u8) * 2
                };
                if delay > 0 {
                    self.push_execution_clocks(delay);
                }
            }
            return;
        }

        // --- BRA/Bcc/BSR (0x6xxx) ---
        if (opcode & 0xF000) == 0x6000 {
            let cond = ((opcode >> 8) & 0x0F) as u8;
            let disp8 = (opcode & 0xFF) as i8;
            self.in_followup = true;

            // 68020+ 32-bit displacement form ($FF in the 8-bit field).
            // On the 68000/68010 $FF is a normal 8-bit branch with
            // displacement −1, so this is gated on the variant flag. The
            // high displacement word is already prefetched in `irc`; the
            // low word is fetched next, then combined at
            // TAG_LONG_BRANCH_LO. M68000PRM § 6.2.2 / 4.
            if self.variant_long_branch && (opcode & 0xFF) == 0xFF {
                if cond == 1 {
                    // BSR.L: push the return address (past the 6-byte
                    // instruction) first, then gather the displacement.
                    self.data = self.instr_start_pc.wrapping_add(6);
                    self.micro_ops.push(MicroOp::PushLongHi);
                    self.micro_ops.push(MicroOp::PushLongLo);
                }
                // Stash the high word; fetch the low word into `irc`.
                self.src_val = u32::from(self.irc) << 16;
                self.micro_ops.push(MicroOp::FetchIRC);
                self.followup_tag = TAG_LONG_BRANCH_LO;
                self.micro_ops.push(MicroOp::Execute);
                return;
            }

            if cond == 1 {
                // BSR: push return PC, then branch. The 68000 spends two
                // clocks first.
                self.followup_tag = TAG_BSR_EXECUTE;
                let return_pc = if disp8 == 0 {
                    self.instr_start_pc.wrapping_add(4)
                } else {
                    self.instr_start_pc.wrapping_add(2)
                };
                self.data = return_pc;
                if self.mc68000_timing() {
                    self.micro_ops.push(MicroOp::Internal(2));
                }
                self.micro_ops.push(MicroOp::PushLongHi);
                self.micro_ops.push(MicroOp::PushLongLo);
            } else {
                self.followup_tag = TAG_BCC_EXECUTE;
            }

            if disp8 == 0 {
                // 16-bit displacement: read from IRC now, before FetchIRC
                // overwrites it. The 68000 never refills past it when it
                // branches, and TAG_BCC_EXECUTE refills when it does not;
                // the 68020+ model refills here.
                self.src_val = u32::from(self.irc);
                if !self.mc68000_timing() {
                    self.micro_ops.push(MicroOp::FetchIRC);
                }
                // followup_tag stays as TAG_BCC_EXECUTE / TAG_BSR_EXECUTE
                // (no separate FETCH_DISP phase needed)
            } else {
                self.src_val = disp8 as i32 as u32;
            }

            self.micro_ops.push(MicroOp::Execute);
            return;
        }

        // --- JSR / JMP (0x4E80 / 0x4EC0) ---
        if (opcode & 0xFFC0) == 0x4E80 || (opcode & 0xFFC0) == 0x4EC0 {
            let is_jsr = (opcode & 0x40) == 0;
            let ea_mode_bits = ((opcode >> 3) & 7) as u8;
            let ea_reg = (opcode & 7) as u8;

            let Some(mode) = self.ea_mode(ea_mode_bits, ea_reg) else {
                return;
            };

            self.src_mode = Some(mode);
            self.in_followup = true;
            self.followup_tag = TAG_FETCH_SRC_EA;

            if is_jsr {
                // Compute return PC and save for push AFTER EA resolution.
                // The real 68000 computes EA first, then pushes, then jumps.
                let ext = self
                    .src_mode
                    .expect("source mode should be resolved before extension-word fetch")
                    .ext_word_count();
                let return_pc = self
                    .instr_start_pc
                    .wrapping_add(2)
                    .wrapping_add(u32::from(ext) * 2);
                self.dst_val = return_pc;
            }

            if self.mc68000_timing() {
                self.begin_68000_jump_address();
                return;
            }
            self.continue_instruction();
            return;
        }

        // --- EXTB.L ($49C0): 68020+ only — illegal on M68000 ---
        // Must check before LEA which shares the same mask region.
        if (opcode & 0xFFF8) == 0x49C0 {
            if !self.try_variant_decode(opcode) {
                self.begin_group1_exception(4, self.instr_start_pc);
            }
            return;
        }

        // --- LEA (0x41C0) ---
        if (opcode & 0xF1C0) == 0x41C0 {
            let reg = ((opcode >> 9) & 7) as u8;
            let ea_mode_bits = ((opcode >> 3) & 7) as u8;
            let ea_reg = (opcode & 7) as u8;

            // Store destination A-register in dst_mode (not ea_reg, which
            // gets overwritten by calc_ea_start for displacement modes).
            self.dst_mode = Some(AddrMode::AddrReg(reg));
            let Some(mode) = self.ea_mode(ea_mode_bits, ea_reg) else {
                return;
            };
            self.src_mode = Some(mode);
            self.in_followup = true;
            self.followup_tag = TAG_FETCH_SRC_EA;
            self.continue_instruction();
            return;
        }

        // --- SWAP (0x4840-0x4847) ---
        if (opcode & 0xFFF8) == 0x4840 {
            let r = (opcode & 7) as usize;
            let val = self.regs.d[r];
            let result = val.rotate_left(16);
            self.regs.d[r] = result;
            self.set_flags_move(result, Size::Long);
            return;
        }

        // --- BKPT (0x4848-0x484F, 68010+) ---
        // On 68010, BKPT takes an illegal instruction exception.
        // On 68020+, a breakpoint acknowledge bus cycle would occur.
        // Pure 68000 also takes the illegal trap.
        if (opcode & 0xFFF8) == 0x4848 {
            if !self.try_variant_decode(opcode) {
                self.begin_group1_exception(4, self.instr_start_pc);
            }
            return;
        }

        // --- PEA (0x4840 with ea_mode >= 2) ---
        if (opcode & 0xFFC0) == 0x4840 {
            let ea_mode_bits = ((opcode >> 3) & 7) as u8;
            let ea_reg = (opcode & 7) as u8;

            let Some(mode) = self.ea_mode(ea_mode_bits, ea_reg) else {
                return;
            };

            self.src_mode = Some(mode);
            self.in_followup = true;
            self.followup_tag = TAG_FETCH_SRC_EA;
            if self.calc_ea_start(
                self.src_mode
                    .expect("source mode should be resolved before source EA fetch"),
                true,
            ) {
                self.followup_tag = TAG_FETCH_DST_EA;
            }
            self.micro_ops.push(MicroOp::Execute);
            return;
        }

        // --- EXT (0x4880/0x48C0 with ea_mode = 000) ---
        if (opcode & 0xFFF8) == 0x4880 {
            // EXT.w: sign-extend byte → word in Dn
            let r = (opcode & 7) as usize;
            let val = self.regs.d[r];
            let ext = (val as u8 as i8 as i16) as u16;
            self.regs.d[r] = (val & 0xFFFF_0000) | u32::from(ext);
            self.set_flags_move(u32::from(ext), Size::Word);
            return;
        }
        if (opcode & 0xFFF8) == 0x48C0 {
            // EXT.l: sign-extend word → long in Dn
            let r = (opcode & 7) as usize;
            let val = self.regs.d[r];
            let ext = (val as u16 as i16 as i32) as u32;
            self.regs.d[r] = ext;
            self.set_flags_move(ext, Size::Long);
            return;
        }

        // --- MULL ($4C00-$4C3F) / DIVL ($4C40-$4C7F): 68020+ only ---
        // Illegal on M68000 — the 68000 only has 16-bit MULU/MULS/DIVU/DIVS.
        if (opcode & 0xFFC0) == 0x4C00 || (opcode & 0xFFC0) == 0x4C40 {
            if !self.try_variant_decode(opcode) {
                self.begin_group1_exception(4, self.instr_start_pc);
            }
            return;
        }

        // --- MOVEM register→memory (0x4880/0x48C0 with ea_mode >= 2) ---
        if (opcode & 0xFF80) == 0x4880 {
            let size = if (opcode & 0x0040) != 0 {
                Size::Long
            } else {
                Size::Word
            };
            let ea_mode_bits = ((opcode >> 3) & 7) as u8;
            let ea_reg = (opcode & 7) as u8;
            let mask = self.consume_irc();

            self.movem_mask = mask;
            self.movem_is_write = true;
            self.movem_idx = 0; // no deferred advance on first iteration
            self.size = size;

            let Some(mode) = self.ea_mode(ea_mode_bits, ea_reg) else {
                return;
            };
            if let AddrMode::AddrIndPreDec(r) = mode {
                self.movem_an_reg = r;
                self.addr = self.regs.a(r as usize);
                self.in_followup = true;
                self.followup_tag = TAG_MOVEM_NEXT;
                self.micro_ops.push(MicroOp::Execute);
            } else {
                self.movem_an_reg = 0xFF;
                self.src_mode = Some(mode);
                self.in_followup = true;
                // Defer EA resolution: consume_irc() for the mask queued a FetchIRC
                // that must complete before calc_ea_start can read EA extension words.
                self.followup_tag = TAG_MOVEM_RESOLVE_EA;
                self.micro_ops.push(MicroOp::Execute);
            }
            return;
        }

        // --- MOVEM memory→register (0x4C80/0x4CC0) ---
        if (opcode & 0xFF80) == 0x4C80 {
            let size = if (opcode & 0x0040) != 0 {
                Size::Long
            } else {
                Size::Word
            };
            let ea_mode_bits = ((opcode >> 3) & 7) as u8;
            let ea_reg = (opcode & 7) as u8;
            let mask = self.consume_irc();

            self.movem_mask = mask;
            self.movem_is_write = false;
            self.size = size;

            let Some(mode) = self.ea_mode(ea_mode_bits, ea_reg) else {
                return;
            };
            if let AddrMode::AddrIndPostInc(r) = mode {
                self.movem_an_reg = r;
                self.addr = self.regs.a(r as usize);
                self.in_followup = true;
                self.followup_tag = TAG_MOVEM_NEXT;
                self.micro_ops.push(MicroOp::Execute);
            } else {
                self.movem_an_reg = 0xFF;
                self.src_mode = Some(mode);
                self.in_followup = true;
                // Defer EA resolution (same reason as register→memory above).
                self.followup_tag = TAG_MOVEM_RESOLVE_EA;
                self.micro_ops.push(MicroOp::Execute);
            }
            return;
        }

        // --- NBCD (0x4800) ---
        if (opcode & 0xFFC0) == 0x4800 {
            let ea_mode_bits = ((opcode >> 3) & 7) as u8;
            let ea_reg = (opcode & 7) as u8;

            if ea_mode_bits == 0 {
                // Register mode: NBCD Dn
                let val = (self.regs.d[ea_reg as usize] & 0xFF) as u8;
                let x = self.x_flag();
                if let Some((result, carry, overflow)) = self.nbcd_op(val, x) {
                    self.regs.d[ea_reg as usize] =
                        (self.regs.d[ea_reg as usize] & 0xFFFF_FF00) | u32::from(result);
                    self.set_bcd_flags(result, carry, overflow);
                }
                // `nbcd_op` returns `None` on the Musashi `pre == 0x9a`
                // corner: destination unchanged, flags adjusted
                // directly inside the helper.
                let d: u8 = 2;
                if d > 0 {
                    self.micro_ops.push(MicroOp::Internal(d));
                }
                return;
            }

            // Memory: read-modify-write
            self.size = Size::Byte;
            let Some(mode) = self.ea_mode(ea_mode_bits, ea_reg) else {
                return;
            };
            self.dst_mode = Some(mode);
            self.in_followup = true;
            self.followup_tag = TAG_FETCH_DST_EA;
            self.continue_instruction();
            return;
        }

        // --- NOT / NEG / NEGX + MOVE from SR / to CCR / to SR ---
        // These share the 0x40xx-0x46xx space, with size=11 being SR/CCR ops.
        // Bit 8 is always 0 for this group. CHK has bit 8=1 (bits 8-6 = 110),
        // so using 0xFF00 instead of 0xFE00 avoids conflicting with CHK.
        if matches!(opcode & 0xFF00, 0x4000 | 0x4200 | 0x4400 | 0x4600) {
            let sub_op = (opcode >> 9) & 7; // 0=NEGX/fromSR, 1=CLR, 2=NEG/toCCR, 3=NOT/toSR
            let size_bits = ((opcode >> 6) & 3) as u8;

            // Size=11 means SR/CCR operations (except CLR which doesn't have this)
            if size_bits == 3 {
                let ea_mode_bits = ((opcode >> 3) & 7) as u8;
                let ea_reg = (opcode & 7) as u8;

                match sub_op {
                    0 => {
                        // MOVE from SR (0x40C0): privileged from the 68010 on.
                        if self.variant_six_word_frame && self.check_supervisor() {
                            return;
                        }
                        self.data = u32::from(self.regs.sr);
                        self.size = Size::Word;
                        let Some(mode) = self.ea_mode(ea_mode_bits, ea_reg) else {
                            return;
                        };
                        self.dst_mode = Some(mode);
                        if ea_mode_bits == 0 {
                            // Dn: 68000=6 cycles (Internal(2)), 68020=0
                            self.regs.d[ea_reg as usize] =
                                (self.regs.d[ea_reg as usize] & 0xFFFF_0000) | (self.data & 0xFFFF);
                            if !self.mc68010_timing() {
                                self.micro_ops.push(MicroOp::Internal(2));
                            }
                        } else {
                            // Memory: a dummy read (not on the 68010), then
                            // the write.
                            self.in_followup = true;
                            self.followup_tag = TAG_FETCH_DST_EA;
                            self.continue_instruction();
                        }
                        return;
                    }
                    2 => {
                        // MOVE to CCR (0x44C0) — read source, apply to CCR
                        self.size = Size::Word;
                        let Some(mode) = self.ea_mode(ea_mode_bits, ea_reg) else {
                            return;
                        };
                        self.src_mode = Some(mode);
                        self.dst_mode = None;
                        self.in_followup = true;
                        self.followup_tag = TAG_FETCH_SRC_EA;
                        self.continue_instruction();
                        return;
                    }
                    3 => {
                        // MOVE to SR (0x46C0) — privileged
                        if self.check_supervisor() {
                            return;
                        }
                        self.size = Size::Word;
                        let Some(mode) = self.ea_mode(ea_mode_bits, ea_reg) else {
                            return;
                        };
                        self.src_mode = Some(mode);
                        self.dst_mode = None;
                        self.in_followup = true;
                        self.followup_tag = TAG_FETCH_SRC_EA;
                        self.continue_instruction();
                        return;
                    }
                    1 => {
                        // MOVE from CCR ($42C0): 68010+ only — illegal on M68000.
                        if !self.try_variant_decode(opcode) {
                            self.begin_group1_exception(4, self.instr_start_pc);
                        }
                        return;
                    }
                    _ => {
                        // No other sub_op values reach here
                        self.begin_group1_exception(4, self.instr_start_pc);
                        return;
                    }
                }
            }

            // Standard NOT/NEG/NEGX (size 00/01/10)
            if sub_op == 0 || sub_op == 2 || sub_op == 3 {
                let size = match size_bits {
                    0 => Size::Byte,
                    1 => Size::Word,
                    2 => Size::Long,
                    _ => unreachable!(),
                };
                let ea_mode_bits = ((opcode >> 3) & 7) as u8;
                let ea_reg = (opcode & 7) as u8;

                self.size = size;
                let Some(mode) = self.ea_mode(ea_mode_bits, ea_reg) else {
                    return;
                };
                self.dst_mode = Some(mode);
                self.in_followup = true;
                self.followup_tag = TAG_FETCH_DST_EA;
                self.continue_instruction();
                return;
            }
        }

        // --- ILLEGAL (0x4AFC) --- must be before TAS, whose mask it matches
        if opcode == 0x4AFC {
            self.begin_group1_exception(4, self.instr_start_pc);
            return;
        }

        // --- TAS (0x4AC0) --- must be before CLR/TST which matches 0x4A00
        if (opcode & 0xFFC0) == 0x4AC0 {
            let ea_mode_bits = ((opcode >> 3) & 7) as u8;
            let ea_reg = (opcode & 7) as u8;

            // TAS takes a data-alterable destination on every 680x0: An
            // (mode 001) and PC-relative / immediate (mode 111, reg ≥ 2) are
            // illegal.
            if ea_mode_bits == 1 || (ea_mode_bits == 7 && ea_reg >= 2) {
                self.begin_group1_exception(4, self.instr_start_pc);
                return;
            }

            if ea_mode_bits == 0 {
                // TAS Dn: test and set bit 7
                let val = self.regs.d[ea_reg as usize] & 0xFF;
                self.set_flags_logic(val, Size::Byte);
                self.regs.d[ea_reg as usize] =
                    (self.regs.d[ea_reg as usize] & 0xFFFF_FF00) | (val | 0x80);
                return;
            }

            // Memory: read-modify-write
            self.size = Size::Byte;
            let Some(mode) = self.ea_mode(ea_mode_bits, ea_reg) else {
                return;
            };
            self.dst_mode = Some(mode);
            self.in_followup = true;
            self.followup_tag = TAG_FETCH_DST_EA;
            self.continue_instruction();
            return;
        }

        // --- CLR / TST (0x4200 / 0x4A00) ---
        if (opcode & 0xFF00) == 0x4200 || (opcode & 0xFF00) == 0x4A00 {
            let size = match (opcode >> 6) & 3 {
                0 => Size::Byte,
                1 => Size::Word,
                2 => Size::Long,
                _ => {
                    self.begin_group1_exception(4, self.instr_start_pc);
                    return;
                }
            };
            let ea_mode_bits = ((opcode >> 3) & 7) as u8;
            let ea_reg = (opcode & 7) as u8;

            self.size = size;
            let Some(mode) = self.ea_mode(ea_mode_bits, ea_reg) else {
                return;
            };
            self.dst_mode = Some(mode);
            self.in_followup = true;
            self.followup_tag = TAG_FETCH_DST_EA;
            self.continue_instruction();
            return;
        }

        // --- CHK (0x4180) ---
        // CHK <ea>, Dn — check Dn.w against bounds [0, EA.w]
        // 0100 RRR 110 MMMRRR
        if (opcode & 0xF1C0) == 0x4180 {
            self.size = Size::Word;
            let ea_mode_bits = ((opcode >> 3) & 7) as u8;
            let ea_reg = (opcode & 7) as u8;
            let Some(mode) = self.ea_mode(ea_mode_bits, ea_reg) else {
                return;
            };
            self.src_mode = Some(mode);
            self.in_followup = true;
            self.followup_tag = TAG_FETCH_SRC_EA;
            self.continue_instruction();
            return;
        }

        // --- Line A / Line F ---
        if (opcode & 0xF000) == 0xA000 {
            self.begin_group1_exception(10, self.instr_start_pc);
            return;
        }
        if (opcode & 0xF000) == 0xF000 {
            // F-line: coprocessor / extension space.
            //
            // The 68000 / 68010 / 68EC020 (no coprocessor fitted) have no
            // FPU interface, no on-die MMU, and no MOVE16 / CINV / CPUSH —
            // every F-line opcode is unimplemented and takes the F-line
            // emulator trap (vector 11). The 68020+ uses this space for
            // cpID-1 FPU coprocessor calls (68881/2); the 68030 PMMU and
            // 68040 MOVE16/CINV/CPUSH/PFLUSH/PTEST live here too.
            //
            // Offer it to the variant decode hook first; fall back to the
            // vector-11 trap when no variant claims it (the hook chain
            // returns false for unrecognised F-line opcodes, so the
            // 68000/010 and an FPU-less 020 keep trapping unchanged).
            if !self.try_variant_decode(opcode) {
                self.begin_group1_exception(11, self.instr_start_pc);
            }
            return;
        }

        // --- RTS (0x4E75) ---
        if opcode == 0x4E75 {
            self.in_followup = true;
            self.followup_tag = TAG_RTS_PC_HI;
            self.micro_ops.push(MicroOp::PopLongHi);
            self.micro_ops.push(MicroOp::Execute);
            return;
        }

        // --- RTD ($4E74): 68010+ only — illegal on M68000 ---
        if opcode == 0x4E74 {
            if !self.try_variant_decode(opcode) {
                self.begin_group1_exception(4, self.instr_start_pc);
            }
            return;
        }

        // --- RTE (0x4E73) ---
        // RTE consumes the complete frame from the supervisor stack bank
        // selected at instruction start before applying its saved SR. A
        // Format-$1 frame is the exception: its SR deliberately selects MSP,
        // then RTE restarts there to consume the real interrupt frame.
        if opcode == 0x4E73 {
            if self.check_supervisor() {
                return;
            }
            self.in_followup = true;
            self.begin_rte_frame();
            return;
        }

        // --- RTR (0x4E77) ---
        if opcode == 0x4E77 {
            self.in_followup = true;
            if self.mc68000_timing() {
                self.begin_68000_return();
                return;
            }
            // Read CCR word from stack
            self.followup_tag = TAG_RTR_READ_CCR;
            self.micro_ops.push(MicroOp::PopWord);
            self.micro_ops.push(MicroOp::Execute);
            return;
        }

        // --- TRAP (0x4E40-0x4E4F) ---
        if (opcode & 0xFFF0) == 0x4E40 {
            let vector = (opcode & 0xF) as u8;
            let next_pc = self.instr_start_pc.wrapping_add(2);
            self.begin_group1_exception(32 + vector, next_pc);
            return;
        }

        // --- TRAPV (0x4E76) ---
        if opcode == 0x4E76 {
            if self.regs.sr & crate::flags::V != 0 {
                let next_pc = self.instr_start_pc.wrapping_add(2);
                self.begin_group1_exception(7, next_pc);
                // TRAPV completes its prefetch before stacking. The 68010
                // then waits two clocks, for 40 in all. That is Motorola's
                // 1985 data sheet (Table 7-22) and the photograph of vAmigaTS
                // TRAPV3; the 1993 manual (Table 9-19) says 38.
                if self.mc68010_timing() {
                    self.micro_ops.push_front(MicroOp::Internal(2));
                }
                self.micro_ops.push_front(MicroOp::FetchIRC);
            }
            return;
        }

        // --- LINK (0x4E50-0x4E57) ---
        if (opcode & 0xFFF8) == 0x4E50 {
            let r = (opcode & 7) as u8;
            // Push An, then An = SP, then SP += displacement
            self.data = if r == 7 {
                self.regs.active_sp().wrapping_sub(4)
            } else {
                self.regs.a(r as usize)
            };
            self.ea_reg = r;
            self.in_followup = true;
            self.followup_tag = TAG_LINK_DISP;
            // The 68000 takes the displacement, refilling the prefetch,
            // before it pushes (SingleStepTests: `r w w r`).
            if self.mc68000_timing() {
                self.src_val = u32::from(self.consume_irc());
            }
            self.micro_ops.push(MicroOp::PushLongHi);
            self.micro_ops.push(MicroOp::PushLongLo);
            self.micro_ops.push(MicroOp::Execute);
            return;
        }

        // --- UNLK (0x4E58-0x4E5F) ---
        if (opcode & 0xFFF8) == 0x4E58 {
            let r = (opcode & 7) as u8;
            // Save original SP for AE undo — if the popped An address is
            // odd, AE fires and A7 must revert to its pre-UNLK value.
            self.sp_undo = Some((self.regs.active_stack_bank(), self.regs.active_sp()));
            // SP = An, pop An from stack
            self.regs.set_active_sp(self.regs.a(r as usize));
            self.ea_reg = r;
            self.in_followup = true;
            self.followup_tag = TAG_UNLK_POP_HI;
            self.micro_ops.push(MicroOp::PopLongHi);
            self.micro_ops.push(MicroOp::Execute);
            return;
        }

        // --- MOVE USP (0x4E60-0x4E6F) ---
        if (opcode & 0xFFF0) == 0x4E60 {
            if self.check_supervisor() {
                return;
            }
            let r = (opcode & 7) as usize;
            if (opcode & 0x08) == 0 {
                // MOVE An,USP — An → USP
                self.regs.usp = self.regs.a(r);
            } else {
                // MOVE USP,An — USP → An
                let val = self.regs.usp;
                self.regs.set_a(r, val);
            }
            if self.mc68010_timing() {
                self.micro_ops.push(MicroOp::Internal(2));
            }
            return;
        }

        // --- MOVEC ($4E7A/$4E7B): 68010+ only — illegal on M68000 ---
        if opcode == 0x4E7A || opcode == 0x4E7B {
            if !self.try_variant_decode(opcode) {
                self.begin_group1_exception(4, self.instr_start_pc);
            }
            return;
        }

        // --- STOP (0x4E72) ---
        // STOP takes its immediate from IRC and makes no prefetch, so the
        // word after it is fetched only when an exception handler returns.
        if opcode == 0x4E72 {
            if self.check_supervisor() {
                return;
            }
            // Exceptions taken from STOP return to the instruction after it.
            self.irc_addr = self.next_fetch_addr;
            self.micro_ops.clear();
            if self.mc68000_timing() {
                // The first four-clock pass (see `State::Stopped`).
                self.latch_interrupt_in_stop();
                self.regs.sr = self.irc & self.sr_write_mask();
                self.in_followup = true;
                self.followup_tag = TAG_STOP_WAIT;
                self.micro_ops.push(MicroOp::Internal(4));
                self.micro_ops.push(MicroOp::Execute);
                return;
            }
            self.regs.sr = self.irc & self.sr_write_mask();
            if self.trace_pending.is_some() {
                self.begin_group1_exception(9, self.next_fetch_addr);
            } else {
                self.state = State::Stopped;
            }
            return;
        }

        // --- Simple one-word instructions ---
        match opcode {
            0x4E71 => { /* NOP */ }
            0x4E70 => {
                // RESET (supervisor only). Per M68000 Programmer's Reference:
                // 132 total clocks, of which the final prefetch is 4
                // (SingleStepTests: 128 idle, then the prefetch). The 68010
                // takes 130.
                if self.check_supervisor() {
                    return;
                }
                self.micro_ops.push(MicroOp::AssertReset);
                let clocks = if self.mc68010_timing() { 126 } else { 128 };
                self.micro_ops.push(MicroOp::Internal(clocks));
            }
            _ => {
                // Treat unknown opcodes as illegal for this CPU core model and
                // vector through the normal illegal-instruction exception.
                self.begin_group1_exception(4, self.instr_start_pc);
            }
        }
    }

    /// Continue a multi-phase instruction based on the current follow-up tag.
    ///
    /// Each tag represents a point in the instruction's execution pipeline.
    /// After completing its work, each handler sets the next tag and queues
    /// micro-ops needed to reach it.
    ///
    /// The variant continuation hook (set by 68010 / 68020 wrappers) runs
    /// first; if it returns `true` the hook handled the tag (typically a
    /// variant-reserved tag in the 200+ range) and the 68000's own
    /// dispatch is skipped.
    pub fn continue_instruction(&mut self) {
        if let Some(hook) = self.variant_continue_hook
            && hook(self)
        {
            return;
        }
        match self.followup_tag {
            // --- Operand fetch pipeline ---
            TAG_FETCH_SRC_EA => {
                if self.calc_ea_start(
                    self.src_mode
                        .expect("source mode should be resolved before source EA fetch"),
                    true,
                ) {
                    self.followup_tag = TAG_FETCH_SRC_DATA;
                }
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_FETCH_SRC_DATA => {
                let opcode = self.ir;

                // MOVEM: EA resolved, go to transfer loop
                if (opcode & 0xFF80) == 0x4880 || (opcode & 0xFF80) == 0x4C80 {
                    self.followup_tag = TAG_MOVEM_NEXT;
                    self.micro_ops.push(MicroOp::Execute);
                    return;
                }

                // LEA/PEA: source "data" is the computed address
                if (opcode & 0xF1C0) == 0x41C0 || (opcode & 0xFFC0) == 0x4840 {
                    self.src_val = self.addr;
                    self.followup_tag = TAG_EXECUTE;
                    self.micro_ops.push(MicroOp::Execute);
                    return;
                }

                // JMP/JSR: source address is the jump target
                if (opcode & 0xFFC0) == 0x4EC0 || (opcode & 0xFFC0) == 0x4E80 {
                    self.followup_tag = TAG_JSR_EXECUTE;
                    self.micro_ops.push(MicroOp::Execute);
                    return;
                }

                // CHK: read source operand, then compare bounds.
                // CHK does NOT undo EA register modifications on address error.
                if (opcode & 0xF1C0) == 0x4180 {
                    self.ae_undo_reg = None;
                    match self
                        .src_mode
                        .expect("source mode should be resolved before MOVEM transfer")
                    {
                        AddrMode::DataReg(r) => {
                            self.src_val = self.regs.d[r as usize] & 0xFFFF;
                            self.followup_tag = TAG_CHK_EXECUTE;
                            self.micro_ops.push(MicroOp::Execute);
                        }
                        AddrMode::Immediate => {
                            self.src_val = u32::from(self.consume_irc());
                            self.followup_tag = TAG_CHK_EXECUTE;
                            self.micro_ops.push(MicroOp::Execute);
                        }
                        _ => {
                            // Memory: queue word read, then compare
                            self.followup_tag = TAG_CHK_EXECUTE;
                            self.queue_read_ops(Size::Word);
                            self.micro_ops.push(MicroOp::Execute);
                        }
                    }
                    return;
                }

                // MULU/MULS/DIVU/DIVS (16-bit): read source word, then execute
                if matches!(opcode & 0xF000, 0xC000 | 0x8000) {
                    let opmode = (opcode >> 6) & 7;
                    if opmode == 3 || opmode == 7 {
                        match self
                            .src_mode
                            .expect("source mode should be resolved before MOVEM transfer")
                        {
                            AddrMode::DataReg(r) => {
                                self.src_val = self.regs.d[r as usize] & 0xFFFF;
                                self.followup_tag = TAG_MULDIV_EXECUTE;
                                self.micro_ops.push(MicroOp::Execute);
                            }
                            AddrMode::Immediate => {
                                self.src_val = u32::from(self.consume_irc());
                                self.followup_tag = TAG_MULDIV_EXECUTE;
                                self.micro_ops.push(MicroOp::Execute);
                            }
                            _ => {
                                self.followup_tag = TAG_MULDIV_EXECUTE;
                                self.queue_read_ops(Size::Word);
                                self.micro_ops.push(MicroOp::Execute);
                            }
                        }
                        return;
                    }
                }

                match self
                    .src_mode
                    .expect("source mode should be resolved before MOVEM transfer")
                {
                    AddrMode::DataReg(r) => {
                        self.src_val = self.regs.d[r as usize];
                        self.followup_tag = TAG_FETCH_DST_EA;
                        self.micro_ops.push(MicroOp::Execute);
                    }
                    AddrMode::AddrReg(r) => {
                        self.src_val = self.regs.a(r as usize);
                        self.followup_tag = TAG_FETCH_DST_EA;
                        self.micro_ops.push(MicroOp::Execute);
                    }
                    AddrMode::Immediate => {
                        let v = self.consume_irc();
                        if self.size == Size::Long {
                            self.src_val = u32::from(v) << 16;
                            self.followup_tag = TAG_DATA_SRC_LONG;
                        } else {
                            self.src_val = u32::from(v);
                            self.followup_tag = TAG_FETCH_DST_EA;
                        }
                        self.micro_ops.push(MicroOp::Execute);
                    }
                    _ => {
                        // Memory source: queue read ops, data arrives via finish_bus_cycle
                        self.followup_tag = TAG_FETCH_DST_EA;
                        self.queue_read_ops(self.size);
                        self.micro_ops.push(MicroOp::Execute);
                    }
                }
            }

            TAG_FETCH_DST_EA => {
                // If source was a memory read, the result is in self.data.
                // Copy it to src_val now, before the dst read can overwrite data.
                if let Some(mode) = self.src_mode
                    && !matches!(
                        mode,
                        AddrMode::DataReg(_) | AddrMode::AddrReg(_) | AddrMode::Immediate
                    )
                {
                    self.src_val = self.data;
                }

                // Source phase is complete — any source EA side effects (postinc,
                // predec) are committed. Clear ae_undo_reg so only destination
                // EA side effects can be rolled back on address errors.
                // Also clear program_space_access since the source read is done;
                // destination writes always use data space.
                self.ae_undo_reg = None;
                self.program_space_access = false;

                if let Some(m) = self.dst_mode {
                    if self.calc_ea_start(m, false) {
                        self.followup_tag = TAG_FETCH_DST_DATA;
                    }
                    self.push_mc68010_address_clocks();
                    self.micro_ops.push(MicroOp::Execute);
                } else {
                    self.followup_tag = TAG_EXECUTE;
                    self.micro_ops.push(MicroOp::Execute);
                }
            }

            TAG_FETCH_DST_DATA => {
                // MOVE is write-only: skip the destination read. Read-modify-
                // write instructions (ALU ops, CLR) need it, and so does Scc
                // on the 68000, which reads before writing (SingleStepTests,
                // MAME); the 68020+ model writes only. The 68010 writes
                // without reading for Scc, CLR and MOVE from SR.
                let is_move = (self.ir & 0xC000) == 0 && (self.ir & 0x3000) != 0;
                let is_scc = (self.ir & 0xF0C0) == 0x50C0 && (self.ir & 0x0038) != 0x0008;
                let is_move_from_ccr = (self.ir & 0xFFC0) == 0x42C0;
                let is_moves = (self.ir & 0xFF00) == 0x0E00 && (self.ir & 0xC0) != 0xC0;
                if is_moves {
                    self.begin_moves_transfer();
                    return;
                }
                let register = matches!(self.dst_mode, Some(AddrMode::DataReg(_)));
                if is_move
                    || is_move_from_ccr
                    || (is_scc && !self.mc68000_timing())
                    || (self.mc68010_timing() && !register && self.mc68010_writes_only())
                {
                    self.followup_tag = TAG_EXECUTE;
                    self.micro_ops.push(MicroOp::Execute);
                    return;
                }

                match self
                    .dst_mode
                    .expect("destination mode should be resolved before MOVEM store")
                {
                    AddrMode::DataReg(r) => {
                        self.dst_val = self.regs.d[r as usize];
                        self.followup_tag = TAG_EXECUTE;
                        self.micro_ops.push(MicroOp::Execute);
                    }
                    AddrMode::AddrReg(r) => {
                        self.dst_val = self.regs.a(r as usize);
                        self.followup_tag = TAG_EXECUTE;
                        self.micro_ops.push(MicroOp::Execute);
                    }
                    AddrMode::Immediate => {
                        // BTST Dn, #imm: read immediate value from IRC
                        self.dst_val = u32::from(self.consume_irc());
                        self.followup_tag = TAG_EXECUTE;
                        self.micro_ops.push(MicroOp::Execute);
                    }
                    _ => {
                        self.followup_tag = TAG_EXECUTE;
                        self.queue_read_ops(self.size);
                        self.micro_ops.push(MicroOp::Execute);
                    }
                }
            }

            // --- Execute and writeback ---
            TAG_EXECUTE => {
                // If destination was a memory read, the result is in self.data.
                // Copy to dst_val before execute uses it. Skip for registers
                // (already loaded from register file) and Immediate (loaded
                // from IRC in TAG_FETCH_DST_DATA).
                if let Some(mode) = self.dst_mode
                    && !matches!(
                        mode,
                        AddrMode::DataReg(_) | AddrMode::AddrReg(_) | AddrMode::Immediate
                    )
                {
                    self.dst_val = self.data;
                }

                self.perform_execute();
                self.followup_tag = TAG_WRITEBACK;
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_WRITEBACK => {
                self.perform_writeback();
                self.in_followup = false;
            }

            // --- EA extension word handlers ---
            TAG_EA_SRC_LONG => {
                self.addr |= u32::from(self.consume_irc());
                self.followup_tag = TAG_FETCH_SRC_DATA;
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_EA_SRC_DISP => {
                let disp = self.consume_irc() as i16 as i32;
                self.addr = self.regs.a(self.ea_reg as usize).wrapping_add(disp as u32);
                self.followup_tag = TAG_FETCH_SRC_DATA;
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_EA_SRC_PCDISP => {
                let disp = self.consume_irc() as i16 as i32;
                self.addr = self.ea_pc.wrapping_add(disp as u32);
                self.followup_tag = TAG_FETCH_SRC_DATA;
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_EA_DST_LONG => {
                // A 68000 MOVE from memory refills past the address's low
                // word only after its write (SingleStepTests: `r r w r r`).
                self.addr |= if self.move_refills_after_write() {
                    u32::from(self.irc)
                } else {
                    u32::from(self.consume_irc())
                };
                self.followup_tag = TAG_FETCH_DST_DATA;
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_EA_DST_DISP => {
                let disp = self.consume_irc() as i16 as i32;
                self.addr = self.regs.a(self.ea_reg as usize).wrapping_add(disp as u32);
                self.followup_tag = TAG_FETCH_DST_DATA;
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_EA_DST_PCDISP => {
                let disp = self.consume_irc() as i16 as i32;
                self.addr = self.ea_pc.wrapping_add(disp as u32);
                self.followup_tag = TAG_FETCH_DST_DATA;
                self.micro_ops.push(MicroOp::Execute);
            }

            // --- 68020 full-format EA handlers ---
            // Consume one displacement word (base or outer) per entry.
            // `ff_phase` selects which; a long displacement re-enters
            // until both words have arrived. See `ff_begin` / WinUAE
            // `get_disp_ea_020`.
            TAG_EA_FF_STREAM => {
                let w = self.consume_irc();
                self.ff_disp = (self.ff_disp << 16) | u32::from(w);
                self.ff_stream_left -= 1;
                if self.ff_stream_left > 0 {
                    // Long displacement: low word still to come.
                    self.micro_ops.push(MicroOp::Execute);
                } else if self.ff_phase == 0 {
                    // Base displacement complete.
                    let bd = if self.ff_dp & 0x0030 == 0x20 {
                        self.ff_disp as u16 as i16 as i32 as u32 // word
                    } else {
                        self.ff_disp // long
                    };
                    self.ff_base = self.ff_base.wrapping_add(bd);
                    self.ff_after_bd();
                } else {
                    // Outer displacement complete.
                    let od = if self.ff_dp & 0x0003 == 0x2 {
                        self.ff_disp as u16 as i16 as i32 as u32 // word
                    } else {
                        self.ff_disp // long
                    };
                    self.ff_outer = od;
                    self.ff_indirect_read();
                }
            }

            TAG_EA_FF_AFTER_BD => {
                self.ff_after_bd();
            }

            TAG_EA_FF_INDIRECT_DONE => {
                self.ff_base = self.data; // memory-indirect long read
                if self.ff_dp & 0x0004 != 0 {
                    // Post-indexed: index added after the indirection.
                    self.ff_base = self.ff_base.wrapping_add(self.ff_regd);
                }
                self.addr = self.ff_base.wrapping_add(self.ff_outer);
                self.followup_tag = if self.ff_is_src {
                    TAG_FETCH_SRC_DATA
                } else {
                    TAG_FETCH_DST_DATA
                };
                self.micro_ops.push(MicroOp::Execute);
            }

            // --- Immediate long lo-word handlers ---
            TAG_DATA_SRC_LONG => {
                self.src_val |= u32::from(self.consume_irc());
                self.followup_tag = TAG_FETCH_DST_EA;
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_DATA_DST_LONG => {
                self.dst_val |= u32::from(self.consume_irc());
                self.followup_tag = TAG_EXECUTE;
                self.micro_ops.push(MicroOp::Execute);
            }

            // --- Branch handlers ---
            TAG_BCC_EXECUTE => {
                // 68000 (SingleStepTests, Moira): taken, two clocks then the
                // target; not taken, four clocks and, past a word
                // displacement, the refill it skipped at decode. The 68010
                // spends two clocks either way.
                let cond = ((self.ir >> 8) & 0x0F) as u8;
                let mc68000 = self.mc68000_timing();
                if self.check_condition(cond) {
                    let disp = self.src_val as i16 as i32;
                    self.regs.pc = self
                        .instr_start_pc
                        .wrapping_add(2)
                        .wrapping_add(disp as u32);
                    self.next_fetch_addr = self.regs.pc;
                    self.micro_ops.clear();
                    if mc68000 {
                        self.micro_ops.push(MicroOp::Internal(2));
                    }
                    self.micro_ops.push(MicroOp::FetchIRC);
                    self.micro_ops.push(MicroOp::PromoteIRC);
                } else if mc68000 {
                    let clocks = if self.mc68010_timing() { 2 } else { 4 };
                    self.micro_ops.push(MicroOp::Internal(clocks));
                    if self.ir & 0xFF == 0 {
                        self.micro_ops.push(MicroOp::FetchIRC);
                    }
                }
                self.in_followup = false;
            }

            TAG_DBCC_EXECUTE => {
                // 68000 (SingleStepTests, Moira execDbcc): two clocks, then
                // condition true, two more and the refill (12); looping,
                // the target (10); expired, a read of the next word, then
                // the refill (14). On the 68010 the condition true spends only
                // the first two clocks (10), and the last pass two more after
                // its discarded read (16).
                let cond = ((self.ir >> 8) & 0x0F) as u8;
                let reg = self.ea_reg as usize;
                let disp = self.src_val as i16 as i32;
                let mc68000 = self.mc68000_timing();
                let mc68010 = self.mc68010_timing();
                if let Some(looped) = self.loop_opcode {
                    self.execute_dbcc_in_loop_mode(looped, cond, reg);
                    self.in_followup = false;
                    return;
                }
                if mc68000 {
                    self.micro_ops.push(MicroOp::Internal(2));
                }

                if self.check_condition(cond) {
                    if mc68000 {
                        if !mc68010 {
                            self.micro_ops.push(MicroOp::Internal(2));
                        }
                        self.micro_ops.push(MicroOp::FetchIRC);
                    }
                } else {
                    let counter = (self.regs.d[reg] & 0xFFFF) as u16;
                    // Save original for undo on branch AE (odd target).
                    self.dbcc_dn_undo = Some((reg as u8, counter));
                    let decremented = counter.wrapping_sub(1);
                    self.regs.d[reg] = (self.regs.d[reg] & 0xFFFF_0000) | u32::from(decremented);

                    if decremented != 0xFFFF {
                        // Branch taken: reload prefetch from branch target
                        self.regs.pc = self
                            .instr_start_pc
                            .wrapping_add(2)
                            .wrapping_add(disp as u32);
                        self.next_fetch_addr = self.regs.pc;
                        self.micro_ops.clear();
                        if mc68000 {
                            self.micro_ops.push(MicroOp::Internal(2));
                        }
                        self.micro_ops.push(MicroOp::FetchIRC);
                        self.micro_ops.push(MicroOp::PromoteIRC);
                    } else if mc68000 {
                        // Expired: a discarded read of the word after the
                        // displacement, then the refill.
                        self.addr = self.instr_start_pc.wrapping_add(4);
                        self.program_space_access = true;
                        self.micro_ops.push(MicroOp::ReadWord);
                        if mc68010 {
                            self.micro_ops.push(MicroOp::Internal(2));
                        }
                        self.micro_ops.push(MicroOp::FetchIRC);
                    }
                }
                self.in_followup = false;
            }

            // --- Subroutine handlers ---
            TAG_JSR_EXECUTE => {
                let is_jsr = (self.ir & 0x40) == 0;
                // Set PC to target and start the pipeline refill.
                self.regs.pc = self.addr;
                self.next_fetch_addr = self.regs.pc;
                self.micro_ops.clear();
                // FetchIRC at target first — triggers AE if odd address.
                // For JSR, the push happens AFTER FetchIRC succeeds.
                // This matches the real 68000 where the stack is not
                // modified if the jump target is misaligned.
                self.micro_ops.push(MicroOp::FetchIRC);
                if is_jsr {
                    self.data = self.dst_val; // return PC saved at decode
                    self.micro_ops.push(MicroOp::PushLongHi);
                    self.micro_ops.push(MicroOp::PushLongLo);
                }
                self.micro_ops.push(MicroOp::PromoteIRC);
                self.in_followup = false;
            }

            TAG_BSR_EXECUTE => {
                let disp = self.src_val as i16 as i32;
                self.regs.pc = self
                    .instr_start_pc
                    .wrapping_add(2)
                    .wrapping_add(disp as u32);
                self.next_fetch_addr = self.regs.pc;
                self.micro_ops.clear();
                self.micro_ops.push(MicroOp::FetchIRC);
                self.micro_ops.push(MicroOp::PromoteIRC);
                self.in_followup = false;
            }

            TAG_LONG_BRANCH_LO => {
                // Combine the stashed high word (in `src_val`'s upper
                // half) with the low word just prefetched into `irc`.
                // The displacement is relative to instr_start + 2 (the
                // address of the first displacement word), the same base
                // as the 8/16-bit forms.
                let disp = (self.src_val | u32::from(self.irc)) as i32;
                let cond = ((self.ir >> 8) & 0x0F) as u8;
                let target = self
                    .instr_start_pc
                    .wrapping_add(2)
                    .wrapping_add(disp as u32);
                // cond == 1 is BSR.L (always branches; the return push
                // was queued at decode). Otherwise BRA.L (cond 0) / Bcc.L
                // honour the condition.
                if cond == 1 || self.check_condition(cond) {
                    self.regs.pc = target;
                    self.next_fetch_addr = target;
                    self.micro_ops.clear();
                    self.micro_ops.push(MicroOp::FetchIRC);
                    self.micro_ops.push(MicroOp::PromoteIRC);
                } else {
                    // Not taken: advance the prefetch past the low
                    // displacement word to the next instruction.
                    self.micro_ops.push(MicroOp::FetchIRC);
                }
                self.in_followup = false;
            }

            TAG_RTS_PC_HI => {
                // PopLongHi stored hi word in self.data (already shifted << 16).
                // PopLongLo will combine the lo word into self.data.
                self.followup_tag = TAG_RTS_PC_LO;
                self.micro_ops.push(MicroOp::PopLongLo);
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_RTS_PC_LO => {
                // self.data now has the complete 32-bit return address
                self.regs.pc = self.data;
                self.next_fetch_addr = self.regs.pc;
                self.micro_ops.clear();
                self.micro_ops.push(MicroOp::FetchIRC);
                self.micro_ops.push(MicroOp::PromoteIRC);
                self.in_followup = false;
            }

            // --- Exception handlers ---
            TAG_EXC_STACK_INSTR_ADDR_HI => {
                // High word of the Instruction Address has been
                // pushed; queue the low word.
                self.followup_tag = TAG_EXC_STACK_INSTR_ADDR_LO;
                self.micro_ops.push(MicroOp::PushLongLo);
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_EXC_STACK_INSTR_ADDR_LO => {
                // Low word of the Instruction Address has been
                // pushed; now push the Format/Vector word. Format
                // code = $2 for the instruction-error frame.
                let vector = self.exc_vector.unwrap_or(0);
                self.data = 0x2000 | u32::from(u16::from(vector) * 4);
                self.followup_tag = TAG_EXC_STACK_FORMAT;
                self.micro_ops.push(MicroOp::PushWord);
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_EXC_IACK_68000 => {
                // The acknowledge supplied the vector (24 for a spurious
                // interrupt, when BERR ended it). Finish the frame with SR
                // and the PC's high word, then fetch that vector.
                self.exc_vector = Some(self.data as u8);
                self.micro_ops.push(MicroOp::Internal(4));
                self.followup_tag = TAG_EXC_SYNC_SR;
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_EXC_IACK_68010 => {
                // As on the 68000, but the whole frame follows the
                // acknowledge: PC low, SR, PC high, Format/Vector.
                self.exc_vector = Some(self.data as u8);
                let sp = self.regs.active_sp().wrapping_sub(8);
                self.regs.set_active_sp(sp);
                self.addr = sp.wrapping_add(4);
                self.data = self.exc_pending_pc & 0xFFFF;
                self.followup_tag = TAG_EXC_SYNC_SR;
                self.micro_ops.push(MicroOp::WriteWord);
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_EXC_SYNC_FORMAT => {
                let vector = self
                    .exc_vector
                    .expect("a 68010 interrupt must retain its acknowledged vector");
                self.addr = self.regs.active_sp().wrapping_add(6);
                self.data = u32::from(vector) * 4;
                // The frame is complete; fetch the retained vector.
                self.followup_tag = TAG_EXC_STACK_SR;
                self.micro_ops.push(MicroOp::WriteWord);
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_EXC_IACK_COMPLETE => {
                // MC68020+ interrupt acknowledge selects the vector before
                // the Format/Vector word is built. Retain the response so the
                // shared post-stack continuation fetches the same vector
                // without issuing a second acknowledge cycle.
                let vector = self.data as u8;
                self.exc_vector = Some(vector);
                self.data = u32::from(u16::from(vector) * 4);
                self.followup_tag = TAG_EXC_STACK_FORMAT;
                self.micro_ops.push(MicroOp::PushWord);
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_EXC_STACK_FORMAT => {
                // The Format/Vector word has been pushed; now restore
                // the pending PC into `self.data` and start the
                // regular PC push. From here the flow rejoins the
                // 68000 sequence (PushLongHi → PC low → SR → vector
                // fetch → finish), giving the 68010+ 8-byte frame
                // (or the 68020+ 12-byte Format-$2 frame, with the
                // Instruction Address long sitting above the Format
                // word).
                self.data = self.exc_pending_pc;
                self.followup_tag = TAG_EXC_STACK_PC_HI;
                self.micro_ops.push(MicroOp::PushLongHi);
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_EXC_STACK_PC_HI => {
                self.followup_tag = TAG_EXC_STACK_PC_LO;
                self.micro_ops.push(MicroOp::PushLongLo);
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_EXC_STACK_PC_LO => {
                // Both interrupts and group 1/2 exceptions save the old SR
                // before entering supervisor mode. Push the saved value.
                self.data = u32::from(self.ae_saved_sr);
                self.followup_tag = TAG_EXC_STACK_SR;
                self.micro_ops.push(MicroOp::PushWord);
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_EXC_STACK_SR => {
                if self.exc_master_interrupt_pending {
                    // The normal frame is complete on MSP. Interrupt
                    // processing now enters interrupt mode and writes the
                    // matching Format-$1 throwaway frame on ISP. Its saved SR
                    // is the original copy with S forced set; M remains set so
                    // RTE can switch back to MSP.
                    self.exc_master_interrupt_pending = false;
                    self.regs.sr &= !0x1000;
                    self.ae_saved_sr |= 0x2000;
                    let vector = self
                        .exc_vector
                        .expect("master interrupt must retain acknowledged vector");
                    self.data = 0x1000 | u32::from(u16::from(vector) * 4);
                    self.followup_tag = TAG_EXC_STACK_FORMAT;
                    self.micro_ops.push(MicroOp::PushWord);
                    self.micro_ops.push(MicroOp::Execute);
                } else if let Some(vector) = self.exc_vector {
                    // Synchronous exception or acknowledged formatted-frame
                    // interrupt: use the retained vector without another
                    // acknowledge. TAG_EXC_FINISH clears the scratch value.
                    self.data = u32::from(vector);
                    self.followup_tag = TAG_EXC_FETCH_VECTOR;
                    self.micro_ops.push(MicroOp::Execute);
                } else {
                    // Hardware interrupt: need InterruptAck to get vector
                    self.followup_tag = TAG_EXC_FETCH_VECTOR;
                    self.micro_ops.push(MicroOp::InterruptAck);
                    self.micro_ops.push(MicroOp::Execute);
                }
            }

            TAG_JUMP_ABS_LO => {
                self.addr = self.src_val | u32::from(self.irc);
                self.followup_tag = TAG_JSR_EXECUTE;
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_SR_REFETCH => {
                // The 68000 rereads the next instruction's first word after
                // changing SR or CCR, then refills as usual (SingleStepTests:
                // ANDI to SR reads $C04, idles, then reads $C04 and $C06).
                self.next_fetch_addr = self.next_fetch_addr.wrapping_sub(2);
                self.micro_ops.push(MicroOp::FetchIRC);
                self.in_followup = false;
            }

            TAG_EXC_SYNC_SR => {
                self.addr = self.regs.active_sp();
                self.data = u32::from(self.ae_saved_sr);
                self.followup_tag = TAG_EXC_SYNC_PC_HI;
                self.micro_ops.push(MicroOp::WriteWord);
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_EXC_SYNC_PC_HI => {
                self.addr = self.regs.active_sp().wrapping_add(2);
                self.data = self.exc_pending_pc >> 16;
                // A six-byte frame is complete, so fetch the retained vector.
                // The 68010 has its Format/Vector word to write.
                self.followup_tag = if self.variant_six_word_frame {
                    TAG_EXC_SYNC_FORMAT
                } else {
                    TAG_EXC_STACK_SR
                };
                self.micro_ops.push(MicroOp::WriteWord);
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_EXC_FETCH_VECTOR => {
                let vector = self.data as u8;
                self.program_space_access = false;
                // 68010+: vector table is relocated by VBR. On 68000 VBR is 0.
                self.addr = self.regs.vbr.wrapping_add(u32::from(vector) * 4);
                self.size = Size::Long;
                self.followup_tag = TAG_EXC_FINISH;
                self.queue_read_ops(Size::Long);
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_EXC_FINISH => {
                self.regs.pc = self.data;
                self.next_fetch_addr = self.regs.pc;
                // All entry-side SR effects were applied before the exception
                // frame and vector fetch began.
                // A 68000 or 68010 exception or interrupt waits two clocks
                // between the handler's two prefetches (Tables 8-14 and
                // 9-19; Moira's jumpToVector). Each has retained its vector
                // by now.
                let sync_68000 = self.exc_vector.is_some() && self.mc68000_timing();
                self.exc_vector = None;
                self.exc_master_interrupt_pending = false;
                self.micro_ops.clear();
                self.micro_ops.push(MicroOp::FetchIRC);
                if sync_68000 {
                    self.micro_ops.push(MicroOp::Internal(2));
                }
                self.micro_ops.push(MicroOp::PromoteIRC);
                self.in_followup = false;
            }

            // --- RTE handlers ---
            // RTE buffers SR and PC until the current frame has been consumed.
            // This keeps all frame reads in supervisor data space and lets the
            // captured MSP/ISP bank advance independently of the restored SR.
            TAG_RTE_READ_SR => {
                self.rte_saved_sr = (self.data as u16) & self.sr_write_mask();
                self.advance_rte_stack(2);
                self.followup_tag = TAG_RTE_READ_PC_HI;
                self.micro_ops.push(MicroOp::ReadWord);
                self.micro_ops.push(MicroOp::Execute);
            }
            TAG_RTE_READ_PC_HI => {
                self.rte_saved_pc = (self.data & 0xFFFF) << 16;
                self.advance_rte_stack(2);
                self.followup_tag = TAG_RTE_READ_PC_LO;
                self.micro_ops.push(MicroOp::ReadWord);
                self.micro_ops.push(MicroOp::Execute);
            }
            TAG_RTE_READ_PC_LO => {
                self.rte_saved_pc |= self.data & 0xFFFF;
                self.advance_rte_stack(2);

                if self.variant_six_word_frame {
                    // 68010+: read the Format/Vector word that sits
                    // above the PC in the frame. Format $0 short
                    // frames (8 bytes) are the common case; Format
                    // $2 frames are 12 bytes and have an extra
                    // Instruction Address long above the F/V word.
                    self.followup_tag = TAG_RTE_READ_FORMAT;
                    self.micro_ops.clear();
                    self.micro_ops.push(MicroOp::ReadWord);
                    self.micro_ops.push(MicroOp::Execute);
                } else {
                    // 68000: no format word in the exception frame,
                    // just refetch.
                    self.finish_rte_frame();
                }
            }
            TAG_RTE_READ_FORMAT => {
                // F/V word has been read into self.data. Advance the
                // captured stack bank past it and decide whether more bytes
                // need popping.
                let fv = self.data as u16;
                let format = (fv >> 12) & 0x0F;
                self.advance_rte_stack(2);
                match format {
                    0 => {
                        // Short frame complete; resume execution at
                        // the popped PC.
                        self.finish_rte_frame();
                    }
                    1 if self.regs.master_stack_capable() => {
                        // The throwaway frame's SR has S and M set. Applying
                        // it selects MSP; restart RTE there and discard this
                        // frame's PC.
                        self.regs.sr = self.rte_saved_sr;
                        self.begin_rte_frame();
                    }
                    2 => {
                        // 12-byte frame: pop the Instruction Address
                        // (long) that sits above the Format word.
                        self.followup_tag = TAG_RTE_READ_FMT2_HI;
                        self.micro_ops.clear();
                        self.micro_ops.push(MicroOp::ReadWord);
                        self.micro_ops.push(MicroOp::Execute);
                    }
                    0xA => {
                        // 32-byte short bus-fault frame: 24 more
                        // bytes (12 words) above the F/V word —
                        // internal pipeline state we don't track.
                        // Pop them step-by-step to advance the frame bank.
                        self.rte_fmta_step = 0;
                        self.followup_tag = TAG_RTE_READ_FMTA_STEP;
                        self.micro_ops.clear();
                        self.micro_ops.push(MicroOp::ReadWord);
                        self.micro_ops.push(MicroOp::Execute);
                    }
                    _ => {
                        // Other formats (9 coprocessor mid-instruction,
                        // B access fault) are not
                        // implemented yet. KS doesn't generate them
                        // during normal boot; if encountered we just
                        // resume — better than halting, and any real
                        // mismatch will surface via downstream
                        // misbehaviour rather than silent CPU stall.
                        self.finish_rte_frame();
                    }
                }
            }
            TAG_RTE_READ_FMTA_STEP => {
                // Each step has just completed one word read; advance
                // the captured stack. After 12 words (24 bytes)
                // we've consumed the Format-$A frame's internal state and can
                // finish.
                self.advance_rte_stack(2);
                self.rte_fmta_step = self.rte_fmta_step.wrapping_add(1);
                if self.rte_fmta_step >= 12 {
                    self.finish_rte_frame();
                } else {
                    self.followup_tag = TAG_RTE_READ_FMTA_STEP;
                    self.micro_ops.push(MicroOp::ReadWord);
                    self.micro_ops.push(MicroOp::Execute);
                }
            }
            TAG_RTE_READ_FMT2_HI => {
                // High word of Instruction Address read; discard
                // (the resume PC was already loaded from the frame's
                // PC field) and queue the low word.
                self.advance_rte_stack(2);
                self.followup_tag = TAG_RTE_READ_FMT2_LO;
                self.micro_ops.push(MicroOp::ReadWord);
                self.micro_ops.push(MicroOp::Execute);
            }
            TAG_RTE_READ_FMT2_LO => {
                self.advance_rte_stack(2);
                self.finish_rte_frame();
            }

            // --- RTR handlers ---
            TAG_RETURN_PC_HI => {
                self.rte_saved_pc = (self.data & 0xFFFF) << 16;
                self.addr = self.src_val;
                self.followup_tag = TAG_RETURN_SR;
                self.micro_ops.push(MicroOp::ReadWord);
                self.micro_ops.push(MicroOp::Execute);
            }
            TAG_RETURN_SR => {
                self.rte_saved_sr = self.data as u16;
                self.addr = self.src_val.wrapping_add(4);
                self.followup_tag = TAG_RETURN_PC_LO;
                self.micro_ops.push(MicroOp::ReadWord);
                self.micro_ops.push(MicroOp::Execute);
            }
            TAG_RETURN_PC_LO => {
                self.rte_saved_pc |= self.data & 0xFFFF;
                let sp = self.src_val.wrapping_add(6);
                if self.ir == 0x4E73 {
                    self.rte_saved_sr &= self.sr_write_mask();
                    self.regs.set_stack_pointer(self.rte_stack_bank, sp);
                    self.finish_rte_frame();
                } else {
                    // RTR: only the condition codes come back.
                    self.regs.set_active_sp(sp);
                    self.regs.sr = (self.regs.sr & 0xFF00) | (self.rte_saved_sr & 0x001F);
                    self.regs.pc = self.rte_saved_pc;
                    self.next_fetch_addr = self.regs.pc;
                    self.micro_ops.clear();
                    self.micro_ops.push(MicroOp::FetchIRC);
                    self.micro_ops.push(MicroOp::PromoteIRC);
                    self.in_followup = false;
                }
            }

            TAG_RTR_READ_CCR => {
                // data has the CCR word. Apply only bits 0-4.
                let ccr = self.data as u16;
                self.regs.sr = (self.regs.sr & 0xFF00) | (ccr & 0x001F);
                self.followup_tag = TAG_RTR_READ_PC_HI;
                self.micro_ops.push(MicroOp::PopLongHi);
                self.micro_ops.push(MicroOp::Execute);
            }
            TAG_RTR_READ_PC_HI => {
                self.followup_tag = TAG_RTR_READ_PC_LO;
                self.micro_ops.push(MicroOp::PopLongLo);
                self.micro_ops.push(MicroOp::Execute);
            }
            TAG_RTR_READ_PC_LO => {
                self.regs.pc = self.data;
                self.next_fetch_addr = self.regs.pc;
                self.micro_ops.clear();
                self.micro_ops.push(MicroOp::FetchIRC);
                self.micro_ops.push(MicroOp::PromoteIRC);
                self.in_followup = false;
            }

            // --- LINK handler ---
            TAG_LINK_DISP => {
                // Push done. An = current SP, then SP += sign-extended displacement
                let r = self.ea_reg as usize;
                let sp = self.regs.active_sp();
                self.regs.set_a(r, sp);
                let disp = if self.mc68000_timing() {
                    self.src_val as u16
                } else {
                    self.consume_irc()
                } as i16 as i32;
                self.regs.set_active_sp(sp.wrapping_add(disp as u32));
                self.in_followup = false;
            }

            // --- UNLK handlers ---
            TAG_UNLK_POP_HI => {
                self.followup_tag = TAG_UNLK_POP_LO;
                self.micro_ops.push(MicroOp::PopLongLo);
                self.micro_ops.push(MicroOp::Execute);
            }
            TAG_UNLK_POP_LO => {
                let r = self.ea_reg as usize;
                self.regs.set_a(r, self.data);
                self.sp_undo = None; // Completed successfully, no undo needed
                self.in_followup = false;
            }

            // --- MOVEM: deferred EA resolution ---
            // Runs after FetchIRC from mask consumption has refilled IRC.
            // Now it's safe to call calc_ea_start which may consume IRC for
            // EA extension words (AbsShort, AbsLong hi, AddrIndIndex, PcIndex).
            TAG_MOVEM_RESOLVE_EA => {
                let mode = self
                    .src_mode
                    .expect("source mode should be resolved before MOVEP transfer");
                if self.calc_ea_start(mode, true) {
                    // EA fully resolved (AddrInd, AbsShort, AddrIndIndex, PcIndex)
                    self.followup_tag = TAG_MOVEM_NEXT;
                }
                // If false, calc_ea_start set a followup tag (e.g. TAG_EA_SRC_DISP,
                // TAG_EA_SRC_LONG) which will eventually reach TAG_FETCH_SRC_DATA
                // where the MOVEM redirect routes to TAG_MOVEM_NEXT.
                // Always push Execute to drive the next tag handler.
                self.micro_ops.push(MicroOp::Execute);
            }

            // --- MOVEM transfer loop ---
            TAG_MOVEM_NEXT => {
                if self.movem_is_write {
                    // Register → memory.
                    // Apply deferred address advance from previous iteration.
                    // Write ops read self.addr at execution time, so we can't
                    // advance until after they've run. movem_idx=1 signals
                    // that the previous iteration queued writes at self.addr
                    // and we now need to step past them.
                    if self.movem_idx != 0 {
                        self.addr = self.addr.wrapping_add(self.size.bytes());
                        self.movem_idx = 0;
                    }

                    if self.movem_mask == 0 {
                        // All done. For predecrement, write the final address
                        // to An now (deferred from the loop to preserve An's
                        // original value for any in-mask An write).
                        if self.movem_an_reg != 0xFF {
                            self.regs.set_a(self.movem_an_reg as usize, self.addr);
                        }
                        self.in_followup = false;
                        return;
                    }
                    let idx = self.movem_mask.trailing_zeros() as u8;
                    self.movem_mask &= !(1u16 << idx);

                    // Get register value
                    let val = if self.movem_an_reg != 0xFF {
                        // Predecrement: reversed bit order
                        // Bits 0-7 = A7..A0, bits 8-15 = D7..D0
                        if idx < 8 {
                            self.regs.a((7 - idx) as usize)
                        } else {
                            self.regs.d[(15 - idx) as usize]
                        }
                    } else {
                        // Normal order: bits 0-7 = D0..D7, bits 8-15 = A0..A7
                        if idx < 8 {
                            self.regs.d[idx as usize]
                        } else {
                            self.regs.a((idx - 8) as usize)
                        }
                    };

                    if self.movem_an_reg != 0xFF {
                        // Predecrement: decrement address before write.
                        // Don't update An yet — if An is in the mask, the real
                        // 68000 writes An's original (un-decremented) value.
                        // An gets the final address only when mask is empty.
                        self.addr = self.addr.wrapping_sub(self.size.bytes());
                    }

                    self.data = val;
                    if self.mc68000_timing() && self.movem_an_reg != 0xFF && self.size == Size::Long
                    {
                        // Predecrement writes each long low word first.
                        self.micro_ops.push(MicroOp::WriteLongLo);
                        self.micro_ops.push(MicroOp::WriteLongHi);
                    } else {
                        self.queue_write_ops(self.size);
                    }

                    if self.movem_an_reg == 0xFF {
                        // Defer address advance until next iteration (after
                        // write ops have executed and read self.addr).
                        self.movem_idx = 1;
                    }

                    self.followup_tag = TAG_MOVEM_NEXT;
                    self.micro_ops.push(MicroOp::Execute);
                } else {
                    // Memory → register
                    if self.movem_mask == 0 {
                        // All done. The 68000 and 68010 read one word more, at
                        // the final address, and drop it.
                        if self.mc68000_timing() {
                            self.micro_ops.push(MicroOp::ReadWord);
                        }
                        if self.movem_an_reg != 0xFF {
                            self.regs.set_a(self.movem_an_reg as usize, self.addr);
                        }
                        self.in_followup = false;
                        return;
                    }
                    let idx = self.movem_mask.trailing_zeros() as u8;
                    self.movem_idx = idx;

                    self.queue_read_ops(self.size);
                    self.followup_tag = TAG_MOVEM_STORE;
                    self.micro_ops.push(MicroOp::Execute);
                }
            }

            TAG_MOVEM_STORE => {
                let idx = self.movem_idx;
                self.movem_mask &= !(1u16 << idx);

                // Store to register (sign-extend word → long)
                let val = if self.size == Size::Word {
                    (self.data as u16 as i16 as i32) as u32
                } else {
                    self.data
                };

                // Normal order: bits 0-7 = D0..D7, bits 8-15 = A0..A7
                if idx < 8 {
                    self.regs.d[idx as usize] = val;
                } else {
                    self.regs.set_a((idx - 8) as usize, val);
                }

                self.addr = self.addr.wrapping_add(self.size.bytes());
                self.followup_tag = TAG_MOVEM_NEXT;
                self.micro_ops.push(MicroOp::Execute);
            }

            // --- ADDX/SUBX memory mode handlers ---
            TAG_ADDX_READ_SRC => {
                // Source read done, result in self.data.
                // self.src_val holds the Ax (destination register) index from
                // decode — read it BEFORE overwriting with the source data.
                let rx = self.src_val as u8;
                self.dst_val = self.data; // save source data for TAG_ADDX_READ_DST

                // Source phase complete — clear ae_undo_reg (source predec committed).
                self.ae_undo_reg = None;

                // Pre-decrement destination (Ax)
                let dec = if rx == 7 && self.size == Size::Byte {
                    2
                } else {
                    self.size.bytes()
                };
                self.addr = self.regs.a(rx as usize).wrapping_sub(dec);
                self.regs.set_a(rx as usize, self.addr);
                self.ae_undo_reg = Some((rx, dec, false, true));

                self.followup_tag = TAG_ADDX_READ_DST;
                self.queue_extended_read_ops(self.size);
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_ADDX_READ_DST => {
                // Destination read done
                let src = self.dst_val; // source data saved earlier
                let dst = self.data;
                let is_add = self.alu_op == AluOp::Add;
                let (result, new_sr) = if is_add {
                    crate::alu::addx(src, dst, self.size, self.regs.sr)
                } else {
                    crate::alu::subx(src, dst, self.size, self.regs.sr)
                };
                self.regs.sr = new_sr;
                self.data = result;

                self.followup_tag = TAG_ADDX_WRITE;
                if self.mc68010_timing() && self.size == Size::Long {
                    // The 68010 writes both words, high first, before its
                    // final prefetch. Photographs of an A500 with one show
                    // the later prefetch (vAmigaTS `CPU/IPL` ADDX3l).
                    self.queue_write_ops(self.size);
                } else if self.mc68000_timing() && self.size == Size::Long {
                    // Low word, final prefetch, high word (SingleStepTests).
                    self.micro_ops.push(MicroOp::WriteLongLo);
                    self.micro_ops.push(MicroOp::PrefetchAhead);
                    self.micro_ops.push(MicroOp::WriteLongHi);
                } else {
                    self.queue_final_write_ops(self.size);
                }
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_ADDX_WRITE => {
                // Write done
                self.in_followup = false;
            }

            // --- CHK bounds check ---
            // Source operand has been read. Compare Dn.w against [0, src.w].
            TAG_CHK_EXECUTE => {
                // For memory modes, the bus read result is in self.data.
                if let Some(mode) = self.src_mode
                    && !matches!(mode, AddrMode::DataReg(_) | AddrMode::Immediate)
                {
                    self.src_val = self.data & 0xFFFF;
                }

                let dn_idx = ((self.ir >> 9) & 7) as usize;
                let dn_val = (self.regs.d[dn_idx] & 0xFFFF) as u16;
                let bound = (self.src_val & 0xFFFF) as u16;
                let dn_signed = dn_val as i16;
                let bound_signed = bound as i16;

                // Frame PC points past the entire CHK instruction (opcode + extension words).
                // At this point, irc_addr equals the address past the last consumed word.
                let frame_pc = self.irc_addr;

                if dn_signed < 0 {
                    // Dn < 0: set N, clear ZVC, preserve X, trap vector 6.
                    // The 68000 tests the upper bound first: Dn above it
                    // traps after four clocks, otherwise the negative test
                    // traps after six (Moira's execChk; SingleStepTests).
                    let extra = if dn_signed <= bound_signed { 2 } else { 0 };
                    self.regs.sr = (self.regs.sr & 0xFFF0) | 0x0008;
                    self.begin_group1_exception(6, frame_pc);
                    self.micro_ops.push_front(MicroOp::Internal(4 + extra));
                    // CHK completes its prefetch before the check's clocks.
                    self.micro_ops.push_front(MicroOp::FetchIRC);
                } else if dn_signed > bound_signed {
                    // Dn > upper bound: clear NZVC, preserve X, trap vector 6
                    self.regs.sr &= 0xFFF0;
                    self.begin_group1_exception(6, frame_pc);
                    self.micro_ops.push_front(MicroOp::Internal(4));
                    self.micro_ops.push_front(MicroOp::FetchIRC);
                } else {
                    // In bounds: preserve X/N, clear ZVC, no trap
                    self.regs.sr &= !0x0007;
                    let clocks = if self.mc68010_timing() { 4 } else { 6 };
                    self.micro_ops.push(MicroOp::Internal(clocks));
                    self.in_followup = false;
                }
            }

            // --- Address error exception frame ---
            // Frame pushed in order: PC, SR, IR, fault addr, access info
            // Then read vector 3 (0x0C) and jump.
            TAG_AE_PUSH_SR => {
                // PC already pushed by begin_address_error.
                // Now push the saved SR.
                self.data = u32::from(self.ae_saved_sr);
                self.followup_tag = TAG_AE_PUSH_IR;
                self.micro_ops.push(MicroOp::PushWord);
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_AE_PUSH_IR => {
                self.data = u32::from(self.ae_frame_ir);
                self.followup_tag = TAG_AE_PUSH_FAULT;
                self.micro_ops.push(MicroOp::PushWord);
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_AE_PUSH_FAULT => {
                self.data = self.ae_fault_addr;
                self.followup_tag = TAG_AE_PUSH_INFO;
                self.micro_ops.push(MicroOp::PushLongHi);
                self.micro_ops.push(MicroOp::PushLongLo);
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_AE_PUSH_INFO => {
                self.data = u32::from(self.ae_access_info);
                self.followup_tag = TAG_AE_FETCH_VECTOR;
                self.micro_ops.push(MicroOp::PushWord);
                self.micro_ops.push(MicroOp::Execute);
            }

            // 68020+ short bus-fault frame (Format $A, 32 bytes).
            // Pushes the 13 frame fields back-to-front so the final
            // SP rests at the SR slot. Internal/pipeline fields not
            // represented by the current core use compatibility
            // placeholders; exact fault restart remains separate work.
            TAG_AE_FMT_A_STEP => {
                let step = self.ae_fmt_a_step;
                self.ae_fmt_a_step = step.wrapping_add(1);
                self.followup_tag = if step >= 12 {
                    TAG_AE_FETCH_VECTOR
                } else {
                    TAG_AE_FMT_A_STEP
                };
                match step {
                    0 => {
                        // Highest internal register (word, offset $1E).
                        self.data = 0;
                        self.micro_ops.push(MicroOp::PushWord);
                    }
                    1 => {
                        // Internal register (word, offset $1C).
                        self.data = 0;
                        self.micro_ops.push(MicroOp::PushWord);
                    }
                    2 => {
                        // Data Output Buffer (long, offsets $18-$1A).
                        self.data = 0;
                        self.micro_ops.push(MicroOp::PushLongHi);
                        self.micro_ops.push(MicroOp::PushLongLo);
                    }
                    3 => {
                        // Internal register (word).
                        self.data = 0;
                        self.micro_ops.push(MicroOp::PushWord);
                    }
                    4 => {
                        // Internal register (word).
                        self.data = 0;
                        self.micro_ops.push(MicroOp::PushWord);
                    }
                    5 => {
                        // Data Cycle Fault Address (long).
                        self.data = self.ae_fault_addr;
                        self.micro_ops.push(MicroOp::PushLongHi);
                        self.micro_ops.push(MicroOp::PushLongLo);
                    }
                    6 => {
                        // Instruction Pipe Stage B (word).
                        self.data = 0;
                        self.micro_ops.push(MicroOp::PushWord);
                    }
                    7 => {
                        // Instruction Pipe Stage C compatibility image.
                        // The current frame IR is useful diagnostically,
                        // but is not an exact reconstruction of the
                        // MC68020 pipeline word in every fault phase.
                        self.data = u32::from(self.ae_frame_ir);
                        self.micro_ops.push(MicroOp::PushWord);
                    }
                    8 => {
                        // Special Status Word.
                        self.data = 0;
                        self.micro_ops.push(MicroOp::PushWord);
                    }
                    9 => {
                        // Internal register (word).
                        self.data = 0;
                        self.micro_ops.push(MicroOp::PushWord);
                    }
                    10 => {
                        // Format / Vector word: Format $A in high
                        // nibble, vector offset (= vec * 4) in the
                        // low 12 bits.
                        let fv = 0xA000u16 | (u16::from(self.group0_vector) * 4);
                        self.data = u32::from(fv);
                        self.micro_ops.push(MicroOp::PushWord);
                    }
                    11 => {
                        // PC (long).
                        self.data = self.ae_frame_pc;
                        self.micro_ops.push(MicroOp::PushLongHi);
                        self.micro_ops.push(MicroOp::PushLongLo);
                    }
                    12 => {
                        // SR (word) — bottom of frame, final SP.
                        self.data = u32::from(self.ae_saved_sr);
                        self.micro_ops.push(MicroOp::PushWord);
                    }
                    _ => unreachable!("ae_fmt_a_step exceeded 12"),
                }
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_AE_FETCH_VECTOR => {
                // group0_vector: 2 = bus error, 3 = address error.
                self.program_space_access = false;
                let vector_offset = u32::from(self.group0_vector) * 4;
                self.addr = if self.variant_six_word_frame {
                    self.regs.vbr.wrapping_add(vector_offset)
                } else {
                    vector_offset
                };
                self.followup_tag = TAG_AE_FINISH;
                self.queue_read_ops(Size::Long);
                self.micro_ops.push(MicroOp::Execute);
            }

            TAG_AE_FINISH => {
                self.regs.pc = self.data;
                self.next_fetch_addr = self.regs.pc;
                self.micro_ops.clear();
                self.micro_ops.push(MicroOp::FetchIRC);
                self.micro_ops.push(MicroOp::PromoteIRC);
                self.in_followup = false;
            }

            // --- BCD -(An),-(An): source read complete ---
            TAG_BCD_SRC_READ => {
                // Source byte is in self.data from the ReadByte
                self.src_val = self.data & 0xFF;

                // Predec destination register
                let rx = self.ea_reg;
                let dec_dst = if rx == 7 { 2u32 } else { 1 };
                self.addr = self.regs.a(rx as usize).wrapping_sub(dec_dst);
                self.regs.set_a(rx as usize, self.addr);

                // Read destination byte
                self.micro_ops.push(MicroOp::ReadByte);
                self.followup_tag = TAG_BCD_DST_READ;
                self.micro_ops.push(MicroOp::Execute);
            }

            // --- BCD -(An),-(An): dest read complete, compute and write ---
            TAG_BCD_DST_READ => {
                let is_add = self.movem_is_write;
                let src = self.src_val as u8;
                let dst = (self.data & 0xFF) as u8;
                let x = self.x_flag();

                let (result, carry, overflow) = if is_add {
                    self.bcd_add(src, dst, x)
                } else {
                    self.bcd_sub(dst, src, x)
                };

                self.set_bcd_flags(result, carry, overflow);
                self.data = u32::from(result);
                // Write result back to destination (addr already set to Ax),
                // after the final prefetch on the 68000.
                if self.mc68000_timing() {
                    self.micro_ops.push(MicroOp::PrefetchAhead);
                }
                self.micro_ops.push(MicroOp::WriteByte);
                self.in_followup = false;
            }

            // --- MOVEP multi-byte transfer loop ---
            TAG_MOVEP_TRANSFER => {
                let dn = self.ea_reg as usize;
                let byte_idx = self.movem_idx;
                let total = self.movem_an_reg;
                let is_write = self.movem_is_write;

                if !is_write {
                    // Store the byte just read into the correct position in Dn
                    let shift = (u32::from(total) - 1 - u32::from(byte_idx)) * 8;
                    let mask = 0xFFu32 << shift;
                    self.regs.d[dn] = (self.regs.d[dn] & !mask) | ((self.data & 0xFF) << shift);
                }

                let next_idx = byte_idx + 1;
                if next_idx >= total {
                    // All bytes transferred
                    self.in_followup = false;
                    return;
                }

                // Advance to next byte (skip one byte = +2 addresses)
                self.addr = self.addr.wrapping_add(2);
                self.movem_idx = next_idx;

                if is_write {
                    let shift = (u32::from(total) - 1 - u32::from(next_idx)) * 8;
                    self.data = (self.regs.d[dn] >> shift) & 0xFF;
                    self.micro_ops.push(MicroOp::WriteByte);
                } else {
                    self.micro_ops.push(MicroOp::ReadByte);
                }
                self.micro_ops.push(MicroOp::Execute);
            }

            // --- MULU/MULS/DIVU/DIVS execution (16-bit only — M68000) ---
            TAG_MULDIV_EXECUTE => {
                let opcode = self.ir;
                // --- 68000 16-bit MULU/MULS/DIVU/DIVS ---
                // For memory modes, bus read result is in self.data
                if let Some(mode) = self.src_mode
                    && !matches!(mode, AddrMode::DataReg(_) | AddrMode::Immediate)
                {
                    self.src_val = self.data & 0xFFFF;
                }

                let dn = ((opcode >> 9) & 7) as usize;
                let src_word = (self.src_val & 0xFFFF) as u16;
                let top = opcode & 0xF000;
                let opmode = (opcode >> 6) & 7;

                match (top, opmode) {
                    (0xC000, 3) => {
                        // MULU: unsigned word multiply
                        let dst = (self.regs.d[dn] & 0xFFFF) as u16;
                        let result = u32::from(dst) * u32::from(src_word);
                        self.regs.d[dn] = result;

                        // Flags: N bit 31, Z if zero, V=0, C=0, X unchanged
                        let mut sr = self.regs.sr & !0x000F;
                        if result & 0x8000_0000 != 0 {
                            sr |= 0x0008;
                        }
                        if result == 0 {
                            sr |= 0x0004;
                        }
                        self.regs.sr = sr;

                        // 68000: 38 + 2*(set bits) clocks.
                        let total = if self.mc68010_timing() {
                            40
                        } else {
                            38 + 2 * src_word.count_ones()
                        };
                        let internal = total.saturating_sub(4) as u8;
                        self.push_execution_clocks(internal);
                    }
                    (0xC000, 7) => {
                        // MULS: signed word multiply
                        let dst = self.regs.d[dn] as i16;
                        let src = src_word as i16;
                        let result = (i32::from(dst) * i32::from(src)) as u32;
                        self.regs.d[dn] = result;

                        let mut sr = self.regs.sr & !0x000F;
                        if result & 0x8000_0000 != 0 {
                            sr |= 0x0008;
                        }
                        if result == 0 {
                            sr |= 0x0004;
                        }
                        self.regs.sr = sr;

                        // 68000: Booth encoding transitions.
                        let v = u32::from(src_word);
                        let transitions = ((v ^ (v << 1)) & 0xFFFF).count_ones();
                        let total = if self.mc68010_timing() {
                            40 + 2 * u32::from(src < 0)
                        } else {
                            38 + 2 * transitions
                        };
                        let internal = total.saturating_sub(4) as u8;
                        self.push_execution_clocks(internal);
                    }
                    (0x8000, 3) => {
                        // DIVU: unsigned word divide
                        if src_word == 0 {
                            // The frame holds the address of the next instruction, as
                            // fx68k's microcode saves it.
                            // 68000 exception frames capture the divider state after the
                            // instruction has invalidated NZVC, while preserving X.
                            self.regs.sr &= !0x000F;
                            self.begin_group1_exception(5, self.irc_addr);
                            return;
                        }
                        let dividend = self.regs.d[dn];
                        let quotient = dividend / u32::from(src_word);
                        let remainder = dividend % u32::from(src_word);

                        if quotient > 0xFFFF {
                            if self.variant_musashi_div_overflow {
                                // Musashi: set V, preserve N / Z / X / C.
                                self.regs.sr |= 0x0002;
                            } else {
                                // SingleStepTests / PRM: clear C, set V.
                                // The suite preserves N / Z / X.
                                let mut sr = self.regs.sr & !0x0003;
                                sr |= 0x0002;
                                self.regs.sr = sr;
                            }
                        } else {
                            self.regs.d[dn] = (remainder << 16) | (quotient & 0xFFFF);
                            let mut sr = self.regs.sr & !0x000F;
                            if quotient & 0x8000 != 0 {
                                sr |= 0x0008;
                            }
                            if quotient & 0xFFFF == 0 {
                                sr |= 0x0004;
                            }
                            self.regs.sr = sr;
                        }
                        // 68000: Cwik variable cycle count.
                        let total_cycles = if !self.mc68010_timing() {
                            Self::divu_cycles(dividend, src_word)
                        } else if quotient > 0xFFFF {
                            8
                        } else {
                            108
                        };
                        let internal = total_cycles.saturating_sub(4);
                        if internal > 0 {
                            self.push_execution_clocks(internal);
                        }
                    }
                    (0x8000, 7) => {
                        // DIVS: signed word divide
                        if src_word == 0 {
                            // Match DIVU.W divide-by-zero frame semantics on 68000.
                            self.regs.sr &= !0x000F;
                            self.begin_group1_exception(5, self.irc_addr);
                            return;
                        }
                        let dividend = self.regs.d[dn] as i32;
                        let divisor = src_word as i16;
                        let quotient = dividend / i32::from(divisor);
                        let remainder = dividend % i32::from(divisor);

                        if !(-32768..=32767).contains(&quotient) {
                            if self.variant_musashi_div_overflow {
                                // Musashi: set V, preserve N / Z / X / C.
                                self.regs.sr |= 0x0002;
                            } else {
                                // SingleStepTests / PRM: clear C, set V.
                                // The suite preserves N / Z / X.
                                let mut sr = self.regs.sr & !0x0003;
                                sr |= 0x0002;
                                self.regs.sr = sr;
                            }
                        } else {
                            let q16 = quotient as u16;
                            let r16 = remainder as u16;
                            self.regs.d[dn] = (u32::from(r16) << 16) | u32::from(q16);
                            let mut sr = self.regs.sr & !0x000F;
                            if q16 & 0x8000 != 0 {
                                sr |= 0x0008;
                            }
                            if q16 == 0 {
                                sr |= 0x0004;
                            }
                            self.regs.sr = sr;
                        }
                        // 68000: Cwik variable cycle count.
                        let total_cycles = if !self.mc68010_timing() {
                            Self::divs_cycles(dividend, divisor)
                        } else if dividend.unsigned_abs() >> 16 >= u32::from(divisor.unsigned_abs())
                        {
                            16
                        } else {
                            // The manual prints 122 as the longest. The
                            // photograph of vAmigaTS DIVS1 shows Moira's 118.
                            118 + 2 * u8::from(dividend < 0)
                        };
                        let internal = total_cycles.saturating_sub(4);
                        if internal > 0 {
                            self.push_execution_clocks(internal);
                        }
                    }
                    _ => {}
                }
                self.in_followup = false;
            }

            TAG_MOVES_DONE => self.finish_moves_transfer(),

            // --- STOP (see `State::Stopped`) ---
            TAG_STOP_WAIT => {
                self.in_followup = false;
                self.followup_tag = 0;
                // "A trace exception occurs if instruction tracing is enabled
                // when the STOP instruction begins execution" (M68000PRM,
                // STOP). An immediate that sets T1 does not trace STOP itself.
                if self.trace_pending.is_some() {
                    self.begin_group1_exception(9, self.irc_addr);
                } else if let Some(level) = self.take_interrupt_latched_in_stop() {
                    self.initiate_interrupt_exception(level, self.irc_addr);
                } else {
                    self.state = State::Stopped;
                }
            }

            _ => {
                self.in_followup = false;
            }
        }
    }
}
