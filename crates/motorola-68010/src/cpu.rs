//! `Cpu68010`: wraps the shared 68000 core and installs the 68010
//! ISA delta via the `variant_decode_hook` exposed by
//! [`motorola_68000::Cpu68000`].
//!
//! The wrapper itself owns nothing the 68000 doesn't already have —
//! all 68010 control-register slots (`VBR`, `SFC`, `DFC`, …) live on
//! [`motorola_68k_common::registers::Registers`], which is shared
//! across every member of the family. The wrapper exists to:
//!
//! 1. Disambiguate the variant at the type level so machine code can
//!    construct "an A2000HD CPU" without runtime gating.
//! 2. Install the decode hook in [`Cpu68010::new`] so the 68000 core
//!    routes 68010-specific opcodes here instead of taking ILLEGAL.
//!
//! The hook in this crate covers:
//!
//! - `MOVEC` (`$4E7A` / `$4E7B`) — read/write VBR / SFC / DFC / USP
//!   through the standard control-register namespace.
//! - `MOVE from CCR` (`$42C0` with mode 0) — the 68010 added a
//!   non-privileged read of the CCR alongside the 68000's privileged
//!   `MOVE from SR`.
//! - `MOVES` — privileged data move using SFC/DFC.
//! - `RTD #d16` (`$4E74`) — pops PC then adjusts SP by d16.
//!
//! The shared core supplies the four-word Format `$0` exception frame,
//! VBR-relative vector fetch and matching RTE path when this wrapper
//! installs its formatted-frame flag. It also runs loop mode, which the
//! 68010's instruction timing turns on.
//!
//! Deferred to later work:
//!
//! - Restartable Format `$8` bus-error frames.
//!
//! `BKPT` (`$4848`-`$484F`) takes the illegal instruction trap, as the
//! 68010 does when no debug controller answers its acknowledge cycle.

use std::ops::{Deref, DerefMut};

use motorola_68000::Cpu68000;
use motorola_68000::alu::Size;
use motorola_68000::cpu::TAG_FETCH_DST_EA;
use motorola_68000::microcode::MicroOp;

/// Variant follow-up tag reserved by the 68010 / 68020 / etc.
/// crates. The 68000 uses tag numbers up to ≈ 80; 200+ avoids any
/// collision.
///
/// RTD pop sequence: PopLongHi → save PC hi → PopLongLo → combine
/// PC, adjust SP by `d16`, finalise.
const TAG_RTD_PC_HI: u8 = 200;
const TAG_RTD_PC_LO: u8 = 201;

/// Motorola 68010 CPU.
///
/// A type wrapper over [`Cpu68000`] that installs the 68010 decode
/// hook. All 68000-shared state is reachable via `Deref` /
/// `DerefMut`; 68010-specific control registers (`VBR`, `SFC`,
/// `DFC`) live on `cpu.regs` and are shared with every 68k variant.
#[derive(Clone, serde::Serialize)]
pub struct Cpu68010 {
    inner: Cpu68000,
}

impl Cpu68010 {
    /// Create a 68010 with the variant-decode hook installed.
    #[must_use]
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        let mut cpu = Self {
            inner: Cpu68000::new(),
        };
        cpu.install_variant_hooks();
        cpu
    }

    /// Install (or re-install) the 68010-specific hooks and flags on
    /// the wrapped `Cpu68000`. Called from `new()` and from
    /// `Deserialize` to restore hook bindings after the
    /// `#[serde(skip)]` fields on `Cpu68000` default back to `None` /
    /// `false`.
    fn install_variant_hooks(&mut self) {
        self.inner.variant_decode_hook = Some(decode_68010_opcode);
        self.inner.variant_continue_hook = Some(continue_68010_opcode);
        // 68010+ pushes an eight-byte exception frame with a
        // Format/Vector word at the top. The 68020 inherits this
        // through Cpu68010::new().
        self.inner.variant_six_word_frame = true;
        // The Tom Harte 68010 / 68020 corpora are Musashi-driven
        // (m68k-test-gen uses Musashi as the oracle), so BCD V and
        // DIV overflow semantics match Musashi's "undefined"
        // interpretations rather than the SingleStepTests baseline.
        // The 68000 itself uses the upstream implementation-generated
        // SingleStepTests corpus and leaves both flags false.
        self.inner.variant_musashi_bcd_v = true;
        self.inner.variant_musashi_div_overflow = true;
    }

    /// Borrow the wrapped 68000 core.
    #[must_use]
    pub const fn as_inner(&self) -> &Cpu68000 {
        &self.inner
    }

    /// Mutably borrow the wrapped 68000 core.
    #[must_use]
    pub const fn as_inner_mut(&mut self) -> &mut Cpu68000 {
        &mut self.inner
    }

    /// Consume the wrapper and return the wrapped 68000 core (with
    /// the variant hook still installed — strip it manually if you
    /// want a pure 68000).
    #[must_use]
    pub fn into_inner(self) -> Cpu68000 {
        self.inner
    }
}

impl Default for Cpu68010 {
    fn default() -> Self {
        Self::new()
    }
}

impl Deref for Cpu68010 {
    type Target = Cpu68000;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl DerefMut for Cpu68010 {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

impl From<Cpu68010> for Cpu68000 {
    fn from(cpu: Cpu68010) -> Self {
        cpu.into_inner()
    }
}

impl<'de> serde::Deserialize<'de> for Cpu68010 {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // Cpu68000's `#[serde(skip)]` on the variant hook / flag
        // fields means the deserialized inner has them defaulted
        // (hook = None, flag = false). Re-install the 68010-specific
        // bindings via `install_variant_hooks` after deserializing.
        #[derive(serde::Deserialize)]
        struct Bare {
            inner: Cpu68000,
        }
        let bare = Bare::deserialize(d)?;
        let mut cpu = Self { inner: bare.inner };
        cpu.install_variant_hooks();
        Ok(cpu)
    }
}

// ─── Decode hook ──────────────────────────────────────────────────

/// Hook installed on [`Cpu68000::variant_decode_hook`] by every
/// [`Cpu68010`] instance. Returns `true` if the opcode was handled;
/// returning `false` lets the 68000 core dispatch its default
/// ILLEGAL trap. Public so [`crate::Cpu68020`]'s hook can chain to
/// this one for opcodes the 68020 doesn't override.
pub fn decode_68010_opcode(cpu: &mut Cpu68000, opcode: u16) -> bool {
    match opcode {
        // MOVE from CCR, Dn destination (mode 0).
        op if (op & 0xFFF8) == 0x42C0 => execute_move_from_ccr_to_dn(cpu, op),

        // MOVE from CCR, memory destination.
        op if (op & 0xFFC0) == 0x42C0 => execute_move_from_ccr_to_memory(cpu, op),

        // MOVES <ea>,Rn / MOVES Rn,<ea>. Privileged.
        op if (op & 0xFF00) == 0x0E00 && (op & 0x00C0) != 0x00C0 => execute_moves(cpu, op),

        // RTD #d16 ($4E74). Pops PC from the stack, then adjusts SP
        // by a 16-bit sign-extended displacement that follows the
        // opcode as an extension word. Multi-step; bus cycles run
        // through the continuation hook.
        0x4E74 => execute_rtd(cpu),

        // MOVEC — read CR into Rn ($4E7A) / write Rn into CR ($4E7B).
        // Privileged; both forms take a single 16-bit extension word.
        0x4E7A => execute_movec_cr_to_rn(cpu),
        0x4E7B => execute_movec_rn_to_cr(cpu),

        // BKPT. The 68020 and later fall through to the core's trap.
        op if (op & 0xFFF8) == 0x4848 && !cpu.variant_um_ea_calc_timing => execute_bkpt(cpu),

        // Everything else is the 68020+ family's, or illegal.
        _ => false,
    }
}

/// Continuation hook installed alongside the decode hook in
/// [`Cpu68010::new`]. Dispatches the 68010-reserved follow-up tags;
/// returns `false` for any tag the 68010 doesn't claim so the
/// 68000's default `continue_instruction` dispatch can run.
pub fn continue_68010_opcode(cpu: &mut Cpu68000) -> bool {
    match cpu.followup_tag {
        TAG_RTD_PC_HI => {
            // PopLongHi has placed the PC high word in self.data
            // (already shifted << 16). Queue PopLongLo to combine.
            cpu.followup_tag = TAG_RTD_PC_LO;
            cpu.micro_ops.push(MicroOp::PopLongLo);
            cpu.micro_ops.push(MicroOp::Execute);
            true
        }
        TAG_RTD_PC_LO => {
            // self.data now holds the full 32-bit return address.
            // The stack pointer has already advanced 4 bytes via the
            // pops; RTD additionally moves it by `d16`.
            let pc = cpu.data;
            let d16 = cpu.variant_pending_disp;
            let sp = cpu.regs.active_sp();
            cpu.regs.set_active_sp(sp.wrapping_add(d16));
            cpu.regs.pc = pc;
            cpu.next_fetch_addr = pc;
            cpu.micro_ops.clear();
            cpu.micro_ops.push(MicroOp::FetchIRC);
            cpu.micro_ops.push(MicroOp::PromoteIRC);
            cpu.in_followup = false;
            true
        }
        _ => false,
    }
}

/// RTD #d16 ($4E74). Initial dispatch: consume the displacement
/// extension word, stash sign-extended into `variant_pending_disp`,
/// and queue the PC pop. The rest of the work happens in the
/// continuation hook.
fn execute_rtd(cpu: &mut Cpu68000) -> bool {
    // The word after the displacement is never needed, so it is not fetched.
    let ext = cpu.irc;
    cpu.variant_pending_disp = i32::from(ext as i16) as u32;
    cpu.in_followup = true;
    cpu.followup_tag = TAG_RTD_PC_HI;
    cpu.micro_ops.push(MicroOp::PopLongHi);
    cpu.micro_ops.push(MicroOp::Execute);
    true
}

/// `MOVE CCR, Dn` — write the low byte of SR into bits 7-0 of Dn,
/// zero bits 15-8, leave bits 31-16 untouched. The 68010
/// User's Manual specifies the operation transfers a *word*
/// (CCR & 0xFF in the low byte, zero in the high byte) — only the
/// low byte of Dn is conceptually affected when storing to a register
/// because Dn.W is the destination size; bits 31-16 are preserved.
fn execute_move_from_ccr_to_dn(cpu: &mut Cpu68000, opcode: u16) -> bool {
    let reg = (opcode & 7) as usize;
    let ccr = cpu.regs.sr & 0x00FF;
    cpu.regs.d[reg] = (cpu.regs.d[reg] & 0xFFFF_0000) | u32::from(ccr);
    true
}

/// `BKPT #n`: run a breakpoint-acknowledge cycle, then take the illegal
/// instruction trap, as an MC68010 with no debugger attached does.
///
/// The cycle belongs to CPU space, at address 0. The bus here has no such
/// cycle, so a program read of the next word stands in for it, with Moira's
/// two clocks either side. That reproduces the photograph of vAmigaTS BKPT1.
/// Motorola's 45 clocks (Table 9-19) would be three more.
fn execute_bkpt(cpu: &mut Cpu68000) -> bool {
    cpu.begin_group1_exception(4, cpu.instr_start_pc);
    // These replace the four clocks other illegal instructions wait.
    cpu.micro_ops.pop();
    cpu.micro_ops.push_front(MicroOp::Internal(2));
    cpu.micro_ops.push_front(MicroOp::FetchIRC);
    cpu.micro_ops.push_front(MicroOp::Internal(2));
    true
}

/// Whether an effective address is memory alterable: not a register, not
/// PC-relative, and not immediate.
fn is_memory_alterable(opcode: u16) -> bool {
    let (mode, reg) = ((opcode >> 3) & 7, opcode & 7);
    mode >= 2 && (mode != 7 || reg < 2)
}

/// Queue the address calculation for an instruction whose one operand is the
/// opcode's effective address.
fn begin_memory_operand(cpu: &mut Cpu68000, opcode: u16) -> bool {
    let Some(mode) = cpu.ea_mode(((opcode >> 3) & 7) as u8, (opcode & 7) as u8) else {
        return false;
    };
    cpu.src_mode = None;
    cpu.dst_mode = Some(mode);
    cpu.in_followup = true;
    cpu.followup_tag = TAG_FETCH_DST_EA;
    true
}

/// `MOVE CCR,<ea>` to memory: a word, with the high byte zero.
fn execute_move_from_ccr_to_memory(cpu: &mut Cpu68000, opcode: u16) -> bool {
    if !is_memory_alterable(opcode) {
        return false;
    }
    cpu.size = Size::Word;
    if begin_memory_operand(cpu, opcode) {
        cpu.continue_instruction();
    }
    true
}

/// `MOVES`: move between a register and the address space in SFC or DFC.
///
/// The extension word is `A/D | register | direction`, with the direction bit
/// set for a write to memory. The core does the rest, from
/// `variant_ext_word`.
fn execute_moves(cpu: &mut Cpu68000, opcode: u16) -> bool {
    if !is_memory_alterable(opcode) {
        return false;
    }
    if cpu.check_supervisor() {
        return true;
    }
    cpu.size = match (opcode >> 6) & 3 {
        0 => Size::Byte,
        1 => Size::Word,
        _ => Size::Long,
    };
    cpu.variant_ext_word = cpu.consume_irc();
    if begin_memory_operand(cpu, opcode) {
        // The address's own extension words arrive after this one's refill.
        cpu.micro_ops.push(MicroOp::Execute);
    }
    true
}

/// `MOVEC Rc, Rn` ($4E7A): copy the named control register into Rn.
///
/// Extension word: `DA(1) | Reg(3) | unused(0) | CR(12)`.
/// Privileged — takes a privilege-violation exception when called
/// in user mode.
fn execute_movec_cr_to_rn(cpu: &mut Cpu68000) -> bool {
    if !cpu.regs.is_supervisor() {
        cpu.begin_group1_exception(8, cpu.instr_start_pc);
        return true;
    }
    let ext = cpu.consume_irc();
    push_movec_clocks(cpu, 4);
    let Some(value) = read_control_register(cpu, ext) else {
        begin_unknown_control_register(cpu, 4);
        return true;
    };
    write_extension_register(cpu, ext, value);
    true
}

/// `MOVEC Rn, Rc` ($4E7B): copy Rn into the named control register.
fn execute_movec_rn_to_cr(cpu: &mut Cpu68000) -> bool {
    if !cpu.regs.is_supervisor() {
        cpu.begin_group1_exception(8, cpu.instr_start_pc);
        return true;
    }
    let ext = cpu.consume_irc();
    push_movec_clocks(cpu, 2);
    let value = read_extension_register(cpu, ext);
    if !write_control_register(cpu, ext, value) {
        begin_unknown_control_register(cpu, 2);
    }
    true
}

/// A MOVEC that names a control register this processor lacks is illegal. The
/// MC68010 finds out only after it has taken the extension word and refilled
/// its prefetch: the photographs of vAmigaTS MOVEC3 and MOVEC4 show the trap
/// later than another illegal instruction's by that much.
fn begin_unknown_control_register(cpu: &mut Cpu68000, clocks: u8) {
    cpu.begin_group1_exception(4, cpu.instr_start_pc);
    if !cpu.variant_um_ea_calc_timing {
        cpu.micro_ops.push_front(MicroOp::FetchIRC);
        cpu.micro_ops.push_front(MicroOp::Internal(clocks));
    }
}

/// The MC68010 takes 12 clocks to read a control register and 10 to write
/// one. Moira puts the idle clocks before the extension word's refill.
fn push_movec_clocks(cpu: &mut Cpu68000, clocks: u8) {
    if !cpu.variant_um_ea_calc_timing {
        cpu.micro_ops.push_front(MicroOp::Internal(clocks));
    }
}

/// Decode the data/address register field of a MOVEC extension word
/// and read the named GP register.
fn read_extension_register(cpu: &Cpu68000, ext: u16) -> u32 {
    let reg = ((ext >> 12) & 7) as usize;
    let is_address = (ext & 0x8000) != 0;
    if is_address {
        cpu.regs.a(reg)
    } else {
        cpu.regs.d[reg]
    }
}

/// Decode the data/address register field of a MOVEC extension word
/// and write the named GP register.
fn write_extension_register(cpu: &mut Cpu68000, ext: u16, value: u32) {
    let reg = ((ext >> 12) & 7) as usize;
    let is_address = (ext & 0x8000) != 0;
    if is_address {
        cpu.regs.set_a(reg, value);
    } else {
        cpu.regs.d[reg] = value;
    }
}

/// Read the control register named in the low 12 bits of a MOVEC
/// extension word. Returns `None` for an unknown / 68020+ register
/// (the caller raises ILLEGAL, or a higher variant handles it).
/// `pub` so the 68020 wrapper can compose with the 68020-extras.
pub fn read_control_register(cpu: &Cpu68000, ext: u16) -> Option<u32> {
    match ext & 0x0FFF {
        0x000 => Some(u32::from(cpu.regs.sfc)),
        0x001 => Some(u32::from(cpu.regs.dfc)),
        0x800 => Some(cpu.regs.usp),
        0x801 => Some(cpu.regs.vbr),
        _ => None,
    }
}

/// Write a value to the named control register. Returns `false` if
/// the CR number is unknown / 68020+ (the caller raises ILLEGAL,
/// or a higher variant handles it). `pub` so the 68020 wrapper can
/// compose with the 68020-extras.
///
/// SFC / DFC are 3-bit registers — only bits 2-0 of the source are
/// kept. VBR keeps a full 32 bits.
pub fn write_control_register(cpu: &mut Cpu68000, ext: u16, value: u32) -> bool {
    match ext & 0x0FFF {
        0x000 => {
            cpu.regs.sfc = (value & 0x7) as u8;
            true
        }
        0x001 => {
            cpu.regs.dfc = (value & 0x7) as u8;
            true
        }
        0x800 => {
            cpu.regs.usp = value;
            true
        }
        0x801 => {
            cpu.regs.vbr = value;
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::Cpu68010;

    #[test]
    fn new_installs_variant_hook() {
        let cpu = Cpu68010::new();
        assert!(cpu.variant_decode_hook.is_some());
    }

    #[test]
    fn move_from_ccr_to_d0_copies_low_byte_of_sr() {
        let mut cpu = Cpu68010::new();
        cpu.regs.sr = 0x271F; // S=1, IPL=7, CCR = $1F (all five flags set)
        cpu.regs.d[0] = 0xDEAD_BEEF;
        let handled = super::decode_68010_opcode(&mut cpu.inner, 0x42C0);
        assert!(handled);
        // bits 31-16 preserved, bits 15-8 zeroed, bits 7-0 = CCR
        assert_eq!(cpu.regs.d[0], 0xDEAD_001F);
    }

    #[test]
    fn movec_writes_vbr_in_supervisor_mode() {
        let mut cpu = Cpu68010::new();
        cpu.regs.sr |= 0x2000; // ensure supervisor
        cpu.regs.d[3] = 0x0040_0000;
        // Encode MOVEC ext word: D/A=0 (data), Reg=3, CR=$801 (VBR)
        let ext = (3u16 << 12) | 0x801;
        cpu.irc = ext;
        let handled = super::decode_68010_opcode(&mut cpu.inner, 0x4E7B);
        assert!(handled);
        assert_eq!(cpu.regs.vbr, 0x0040_0000);
    }

    #[test]
    fn movec_reads_vbr_back_into_an() {
        let mut cpu = Cpu68010::new();
        cpu.regs.sr |= 0x2000;
        cpu.regs.vbr = 0x00F8_0000;
        // Encode MOVEC ext: D/A=1 (address), Reg=2, CR=$801 (VBR)
        let ext = (1u16 << 15) | (2u16 << 12) | 0x801;
        cpu.irc = ext;
        let handled = super::decode_68010_opcode(&mut cpu.inner, 0x4E7A);
        assert!(handled);
        assert_eq!(cpu.regs.a(2), 0x00F8_0000);
    }

    #[test]
    fn movec_in_user_mode_raises_privilege_violation() {
        let mut cpu = Cpu68010::new();
        cpu.regs.sr = 0x0000; // user mode, no flags
        cpu.regs.ssp = 0x0001_0000;
        cpu.regs.vbr = 0x0000;
        cpu.irc = 0x801;
        // VBR write attempt from user mode: hook should still return
        // true (it took the trap) and the VBR should be untouched.
        let handled = super::decode_68010_opcode(&mut cpu.inner, 0x4E7B);
        assert!(handled);
        assert_eq!(cpu.regs.vbr, 0x0000);
    }

    #[test]
    fn movec_with_unknown_68020_register_falls_through_to_illegal() {
        // CR $002 = CACR (68020+). The 68010 hook must NOT write it;
        // returning true and signalling ILLEGAL keeps the trap path.
        let mut cpu = Cpu68010::new();
        cpu.regs.sr |= 0x2000;
        cpu.regs.ssp = 0x0001_0000;
        cpu.regs.d[0] = 0xCAFE_BABE;
        cpu.irc = 0x002;
        let handled = super::decode_68010_opcode(&mut cpu.inner, 0x4E7B);
        assert!(handled);
        // CACR must not have been written — the 68010 doesn't know it.
        assert_eq!(cpu.regs.cacr, 0);
    }
}
