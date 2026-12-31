//! Agnus Copper coprocessor.
//!
//! The Copper reads instruction pairs from chip RAM and writes
//! chipset registers at specific beam positions. Three instructions:
//!
//!   MOVE  reg, val  — word1 = reg<<1 (bit 0 = 0); word2 = val.
//!                     Writes `val` to `$DFF000 + reg`.
//!   WAIT  vp, hp    — word1 = (vp<<8) | (hp<<1) | 1; word2 has
//!                     bit 0 = 0 plus a compare-enable mask:
//!                       bit 15 = BFD (blitter-finished-disable).
//!                       bits 14-8 = VE (vertical-position mask).
//!                       bits 7-1  = HE (horizontal-position mask).
//!                     Pauses copper until the masked beam position
//!                     ≥ the masked target. VP bit 7 is ALWAYS
//!                     compared (HRM: "you can not mask the most
//!                     significant bit"). HP bit 0 is always ignored
//!                     (HRM: "the least significant bit is not used
//!                     in the comparison"). End-of-list sentinel:
//!                     WAIT \$FFFF \$FFFE — VP=$FF HP=$7F with full
//!                     mask, which can never be satisfied because the
//!                     horizontal comparator never reaches $FE.
//!   SKIP  vp, hp    — same shape; word2 bit 0 = 1. Skips the
//!                     next instruction if the masked beam already
//!                     ≥ the masked target.
//!
//! Scheduling: Agnus owns the DMA-slot arbitration. The driver
//! passes `copper_slot_granted` each CCK — true on the even free
//! cells Agnus allocates to the copper (#30, `current_slot`). The
//! copper consumes one granted cell per modeled memory cycle. MOVE
//! fetches complete after two such cells. WAIT and SKIP compare in a
//! following eligible decision phase so they sample the live beam and
//! visible blitter status after instruction fetch.

use crate::memory::Memory;
use serde::{Deserialize, Serialize};

// Keep the restart in the saved sequencer byte. Existing saves use 0 and
// 1 for IR1 and IR2. Each restart phase uses its low bit to select COP2LC.
const RESTART_FIRST: u8 = 2;
const RESTART_SECOND: u8 = 4;
// The vertical-blank restart's first cell. It leaves the bus free, and the
// second cell always loads COP1LC.
const VERTICAL_BLANK_RESTART: u8 = 6;

// A wrap-cell read feeds neither instruction word nor the restart.
const WRAP_CELL_READ: u8 = 0;

/// Copper internal state.
#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Copper {
    /// COP1LC ($DFF080/$082) — first copper-list pointer.
    pub cop1lc: u32,
    /// COP2LC ($DFF084/$086) — second copper-list pointer.
    pub cop2lc: u32,
    /// Current copper PC (chip-RAM address of next instruction).
    pub pc: u32,
    /// `true` when the copper is paused at a WAIT instruction.
    pub waiting: bool,
    /// WAIT target position packed as `(vp << 8) | (hp_bit0_cleared)`.
    /// Only meaningful while `waiting` is true.
    pub wait_target: u16,
    /// WAIT mask (bit 15 forced to 1 since VP bit 7 is always
    /// compared; bit 0 forced to 0 since hpos LSB is ignored).
    pub wait_mask: u16,
    /// Blitter-finished-disable bit from the WAIT instruction. When
    /// false (`BFD=0`), the WAIT also blocks until the blitter has
    /// finished — `tick_cck` is passed the live `blitter_busy` and
    /// holds the WAIT while a blit is in flight (#33). When true
    /// (`BFD=1`, the common case) the blitter is ignored.
    pub wait_bfd: bool,
    /// Persistent WAIT reached its beam target while BFD was still busy.
    /// Completion must return through a free comparison cell before fetching.
    pub wait_blitter_blocked: bool,
    /// Instruction-word or self-jump restart phase.
    /// MOVE dispatches after 2 eligible CCKs. WAIT and SKIP then enter
    /// the shared post-decode comparison phase described by
    /// `pending_wait_delay`.
    pub cck_phase: u8,
    /// IR1 is read in its own chip-bus cell and retained until IR2 service.
    /// A later RAM write must not replace an instruction word already fetched.
    pub instruction_word1: u16,
    /// Immutable identity of a Copper bus read admitted to Agnus but not yet
    /// serviced. The sequencer phase distinguishes instruction and restart reads.
    pub pending_dma_fetch: Option<(u8, u32)>,
    /// Post-decode comparison phase shared by WAIT and SKIP.
    ///
    /// The fields below preserve the decoded condition. WAIT consumes a
    /// free idle cell then a free comparison cell; SKIP retains its single
    /// comparison cell. The decision samples the live beam and blitter busy. WAIT may then enter its persistent waiting
    /// state; SKIP either advances over the following instruction pair
    /// or resumes normal fetch. This is the model's current abstraction
    /// of the Agnus WAITSKIP decision states.
    pub pending_wait_delay: bool,
    /// First free idle cell before the WAIT comparison cell. SKIP retains
    /// its independently bounded comparison path. Both cells yield the bus.
    pub pending_wait_idle: bool,
    pub pending_wait_target: u16,
    pub pending_wait_mask: u16,
    pub pending_wait_bfd: bool,
    /// `true` when the shared pending comparison belongs to SKIP;
    /// `false` when it belongs to WAIT.
    pub pending_wait_is_skip: bool,
    /// Copper halted by a dangerous MOVE (register address < $80 and
    /// CDANG = 0). Per HRM + WinUAE: "if the Copper DMA attempts to
    /// write to a register below $80, the Copper DMA is stopped".
    /// Resumes when COPJMP1 / COPJMP2 fires (typically the next VBL
    /// auto-strobe). Without this gate, chip-only KS 1.3 lets the
    /// copper run through ExecBase-as-copper-list, corrupting INTENA
    /// and deadlocking the scheduler. See task #96.
    pub stopped: bool,
    /// COPCON bit 1 (CDANG — "copper danger"). When 1, the copper is
    /// allowed to MOVE to registers below $80 (blitter + Agnus I/O
    /// space). An OCS Agnus still refuses those below $40, which the
    /// machine checks. Power-on default is 0, which matches the KS 1.3 boot
    /// path. Set via the $DFF02E write at the custom-register bus.
    pub cdang: bool,
    /// `true` when the copper actually drove a chip-RAM read on the
    /// most recent `tick_cck`. Agnus grants the copper every even free
    /// cell when COPEN is set, but a parked (WAIT) or throttled copper
    /// does not consume the bus — those cells fall through to the CPU.
    /// The driver resets this each CCK and reads it for CPU chip-bus
    /// arbitration (#30). Retained on snapshot because a restore between
    /// the two master/4 phases must not let the CPU reuse this consumed cell.
    /// The driver clears it only when the next CCK begins.
    pub bus_used_this_cck: bool,
    /// A COPJMP1 or COPJMP2 strobe, or the vertical-blank restart, that
    /// arrived while Copper DMA was off: `Some(1)` or `Some(2)` names the
    /// location register to load. The program counter is loaded when Copper
    /// DMA is next on, from that register as it stands then. The A500 photos
    /// of vAmigaTS `Agnus/Copper/lc` show this: a list pointer changed after
    /// the strobe but before DMA is enabled is the one the Copper runs. A
    /// later strobe replaces an earlier one. The runtime envelope carries
    /// this field, outside the machine payload's serde layout.
    #[serde(skip)]
    pub pending_jump: Option<u8>,
}

impl Copper {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// CPU write to COPCON ($DFF02E). Only bit 1 (CDANG) is meaningful.
    pub fn write_copcon(&mut self, val: u16) {
        self.cdang = val & 0x0002 != 0;
    }

    /// A COPJMP strobe from the CPU or the vertical-blank restart (`list` 1
    /// or 2). With Copper DMA on, the program counter loads at once. With it
    /// off, the jump waits for [`Copper::complete_pending_jump`].
    pub fn strobe_jump(&mut self, list: u8, copper_dma_enabled: bool) {
        debug_assert!(list == 1 || list == 2, "Copper list {list}");
        if !copper_dma_enabled {
            self.pending_jump = Some(list);
        } else if list == 2 {
            self.jump2();
        } else {
            self.jump1();
        }
    }

    /// The automatic COP1LC restart at the start of each frame. With Copper
    /// DMA on, the Copper takes two cells before it fetches from COP1LC, as
    /// WinUAE's vertical-blank strobe states do. vAmigaTS jump1c, whose loop
    /// runs from the top of the frame with no WAIT, and its hardware photo
    /// place the first fetch two Copper cells after the immediate load.
    ///
    /// The first cell only passes time and stays free for the CPU and
    /// blitter. The second owns the bus and reads from the old list, loading
    /// no instruction word. vAmiga also claims one cell before the first
    /// fetch; WinUAE claims the first as well. Claiming both moves the CPU's
    /// beam-sync loop in vAmigaTS EXT1w away from its A500 photo. With DMA
    /// off, the jump waits as a strobe does.
    pub fn vertical_blank_restart(&mut self, copper_dma_enabled: bool) {
        if !copper_dma_enabled {
            self.pending_jump = Some(1);
            return;
        }
        let pc = self.pc;
        self.jump1();
        self.pc = pc;
        self.cck_phase = VERTICAL_BLANK_RESTART;
    }

    /// Load the program counter for a jump strobed while Copper DMA was off,
    /// once DMA is on.
    pub fn complete_pending_jump(&mut self, copper_dma_enabled: bool) {
        if copper_dma_enabled && let Some(list) = self.pending_jump {
            self.strobe_jump(list, true);
        }
    }

    /// COPJMP1 strobe — load PC from COP1LC and clear waiting flag.
    pub fn jump1(&mut self) {
        self.pending_jump = None;
        self.pc = self.cop1lc;
        self.waiting = false;
        self.wait_blitter_blocked = false;
        self.cck_phase = 0;
        self.pending_dma_fetch = None;
        self.pending_wait_delay = false;
        self.pending_wait_idle = false;
        self.pending_wait_is_skip = false;
        self.stopped = false;
    }

    /// COPJMP2 strobe — load PC from COP2LC and clear waiting flag.
    pub fn jump2(&mut self) {
        self.pending_jump = None;
        self.pc = self.cop2lc;
        self.waiting = false;
        self.wait_blitter_blocked = false;
        self.cck_phase = 0;
        self.pending_dma_fetch = None;
        self.pending_wait_delay = false;
        self.pending_wait_idle = false;
        self.pending_wait_is_skip = false;
        self.stopped = false;
    }

    /// Tick the copper one CCK. Returns `Some((reg, val))` when
    /// the copper has just executed a MOVE instruction — the
    /// caller is responsible for routing the write through the
    /// full machine-layer dispatch (same path the CPU uses). This
    /// matters because the copper can legitimately MOVE to any
    /// custom register, not just the Denise-owned ones: bitplane
    /// pointers (Agnus), DMACON/INTENA/INTREQ/ADKCON (Agnus/Paula),
    /// DDF/DIW/modulos (Agnus), and sprite pointers (Agnus) all
    /// see copper writes during normal boot. Routing everything to
    /// `denise.write_word` (as an earlier port did) silently drops
    /// those writes and leaves the copper unable to re-load
    /// bitplane pointers each frame.
    ///
    /// Self-written COPJMP1 / COPJMP2 strobes start an internal restart and
    /// return `None`.
    ///
    /// `comparator_hp` is Agnus's comparator-visible horizontal position,
    /// including its two-CCK lead and end-of-line counter projection. Keeping
    /// that projection at the chip boundary lets fixed and programmable beam
    /// timing share this Copper core.
    pub fn tick_cck(
        &mut self,
        memory: &Memory,
        beam_vp: u16,
        comparator_hp: u16,
        copper_slot_granted: bool,
        blitter_busy: bool,
    ) -> Option<(u16, u16)> {
        if self.cck_phase >= RESTART_FIRST {
            // The direct path observes the even service cells, so the line's
            // first Copper cell is the one serviced at $02.
            if comparator_hp & 1 == 0
                && let Some(word) = self.restart_word(copper_slot_granted, comparator_hp == 2)
            {
                self.retire_restart_word(word, self.pc);
                self.bus_used_this_cck = true;
            }
            return None;
        }
        if !self.advance_decisions(beam_vp, comparator_hp, copper_slot_granted, blitter_busy) {
            return None;
        }
        self.bus_used_this_cck = true;
        self.accept_fetch_word(self.pc, memory.read_chip_ram_word(self.pc))
    }

    /// Evaluate internal phases, then request a fetch without reading memory.
    pub fn request_dma_cck(
        &mut self,
        beam_vp: u16,
        comparator_hp: u16,
        free_cell: bool,
        blitter_busy: bool,
    ) -> Option<emu198x_commodore_agnus_ocs::DmaTransfer> {
        // Registered generate_copper clocks the parked comparison on odd
        // Agnus cells too. A satisfied comparison needs a free input cell
        // before it may transition to the following fetch state.
        if comparator_hp & 1 == 0 || (self.waiting && !free_cell) {
            return None;
        }
        // A blitter-finish notification returns the reference to WAIT1.
        // This odd/free comparison is WAIT1 itself; do not append another
        // comparison after it. The following odd cell may request IR1.
        if self.waiting && self.wait_blitter_blocked && !blitter_busy {
            self.wait_blitter_blocked = false;
        }
        let instruction_word = if self.cck_phase >= RESTART_FIRST {
            self.restart_word(free_cell, comparator_hp == 1)?
        } else {
            if !self.advance_decisions(beam_vp, comparator_hp, free_cell, blitter_busy) {
                return None;
            }
            self.cck_phase + 1
        };
        assert!(
            self.pending_dma_fetch.is_none(),
            "Copper fetch admitted twice"
        );
        self.pending_dma_fetch = Some((instruction_word, self.pc));
        Some(emu198x_commodore_agnus_ocs::DmaTransfer {
            target: emu198x_commodore_agnus_ocs::DmaTransferTarget::Copper { instruction_word },
            address: self.pc,
        })
    }

    /// Claim the cell where the horizontal count wraps between two even
    /// counts.
    ///
    /// The Copper advances only when bit 0 of the count toggles. A Copper
    /// that wants the bus here still takes the cell from the CPU and the
    /// blitter, then asks again at the next count. WinUAE reads address zero
    /// in this cell, and vAmiga marks it as blocked.
    #[must_use]
    pub fn request_wrap_cell(&self) -> Option<emu198x_commodore_agnus_ocs::DmaTransfer> {
        let wants_bus = !self.stopped
            && !self.waiting
            && (!self.pending_wait_delay || self.pending_wait_is_skip)
            && self.cck_phase < RESTART_SECOND;
        wants_bus.then_some(emu198x_commodore_agnus_ocs::DmaTransfer {
            target: emu198x_commodore_agnus_ocs::DmaTransferTarget::Copper {
                instruction_word: WRAP_CELL_READ,
            },
            address: 0,
        })
    }

    /// Retire the actual word read from the immutable address-stage entry.
    pub fn service_dma_fetch(
        &mut self,
        instruction_word: u8,
        address: u32,
        value: u16,
    ) -> Option<(u16, u16)> {
        self.bus_used_this_cck = true;
        // COPJMP may have invalidated the decode state after admission; its
        // already-owned physical cell still retires, without decoding the word.
        if self.pending_dma_fetch != Some((instruction_word, address)) {
            return None;
        }
        self.pending_dma_fetch = None;
        if self.cck_phase >= RESTART_FIRST {
            self.retire_restart_word(instruction_word, address);
            return None;
        }
        self.accept_fetch_word(address, value)
    }

    fn restart_word(&mut self, free_cell: bool, line_start: bool) -> Option<u8> {
        if self.cck_phase == VERTICAL_BLANK_RESTART {
            self.cck_phase = RESTART_SECOND;
            return None;
        }
        // WinUAE 6.1.0 DMA traces for the five-plane jump1 loop show
        // bitplane DMA can displace the first read without delaying the
        // second. The second read retries until it can own a cell.
        let first = self.cck_phase < RESTART_SECOND;
        if !free_cell {
            if first {
                self.cck_phase += RESTART_SECOND - RESTART_FIRST;
            }
            return None;
        }
        // A first read that owns the line's first Copper cell completes the
        // jump: WinUAE skips the second read once the restart has crossed
        // into a new line, and vAmiga's jump1 loop gains the same slot.
        Some(if first && !line_start { 1 } else { 2 })
    }

    fn retire_restart_word(&mut self, word: u8, address: u32) {
        // Restart reads use the old list's addresses and feed neither
        // instruction word. A displaced first read leaves the old PC alone.
        if word == 1 {
            self.pc = address.wrapping_add(2);
            self.cck_phase += RESTART_SECOND - RESTART_FIRST;
        } else {
            self.strobe_jump(1 + (self.cck_phase & 1), true);
        }
    }

    fn advance_decisions(
        &mut self,
        beam_vp: u16,
        comparator_hp: u16,
        copper_slot_granted: bool,
        blitter_busy: bool,
    ) -> bool {
        // Halted by a dangerous MOVE? Sit still until the next
        // COPJMP1/COPJMP2 strobe (which the VBL auto-fires).
        if self.stopped {
            return false;
        }

        // If waiting, only resume when the masked beam position reaches
        // the masked target AND — for a BFD=0 WAIT — the blitter has
        // finished (#33). `wait_bfd` true means BFD=1, i.e. the WAIT
        // ignores the blitter (the common case); BFD=0 is the
        // BltWait/copper-blitter-sync idiom that blocks the copper until
        // the in-flight blit drains.
        if self.waiting {
            let beam_ready = beam_match(self.wait_target, self.wait_mask, beam_vp, comparator_hp);
            if beam_ready && !self.wait_bfd && blitter_busy {
                self.wait_blitter_blocked = true;
            }
            if beam_ready && (self.wait_bfd || !blitter_busy) {
                self.waiting = false;
                self.cck_phase = 0;
                if self.wait_blitter_blocked {
                    // Completion wakes COP_bltwait into the comparison stage,
                    // not into instruction fetch. Reuse the saved post-decode
                    // comparison; the original first idle is already spent.
                    self.pending_wait_delay = true;
                    self.pending_wait_idle = false;
                    self.pending_wait_is_skip = false;
                    self.pending_wait_target = self.wait_target;
                    self.pending_wait_mask = self.wait_mask;
                    self.pending_wait_bfd = self.wait_bfd;
                }
                self.wait_blitter_blocked = false;
            }
            return false;
        }

        // Copper-eligible CCK: Agnus granted this cell to the copper.
        // The driver feeds `copper_slot_granted` from `current_slot`
        // — true on the even free cells the copper takes after disk /
        // refresh / audio / bitplane / sprite resolve (#30). A WAIT
        // release / `stopped` check above runs every CCK (matching the
        // old behaviour); only the fetch/execute cadence is gated here.
        if !copper_slot_granted {
            return false;
        }

        // WAIT and SKIP compare after the instruction-pair fetch rather
        // than at decode. When this flag is set, the current eligible
        // cell consumes WAIT idle first, then samples the stashed condition
        // against the live beam and visible blitter-busy inputs.
        if self.pending_wait_delay {
            if self.pending_wait_idle {
                self.pending_wait_idle = false;
                return false;
            }
            // This is the modeled WAITSKIP decision phase. The beam
            // comparison happens HERE, after the word-pair fetch, not
            // at fetch time.
            // Evaluating it here is what makes the $FFDF line-255
            // crossing behave (#458): a WAIT fetched late on line 255
            // has its compare deferred to a couple of CCKs later, by
            // which the beam has wrapped to line 256 (V[7:0] = 0),
            // instead of seeing the still-$FF V[7:0] of line 255.
            let is_skip = self.pending_wait_is_skip;
            self.pending_wait_delay = false;
            self.pending_wait_is_skip = false;
            let satisfied = beam_match(
                self.pending_wait_target,
                self.pending_wait_mask,
                beam_vp,
                comparator_hp,
            ) && (self.pending_wait_bfd || !blitter_busy);
            if is_skip {
                if satisfied {
                    self.pc = self.pc.wrapping_add(4);
                }
                self.cck_phase = 0;
            } else if satisfied {
                // Beam already at/past target (and, for BFD=0, blitter
                // idle): the WAIT completes and the copper proceeds to
                // fetch the next instruction.
                self.cck_phase = 0;
            } else {
                self.waiting = true;
                self.wait_blitter_blocked = !self.pending_wait_bfd
                    && blitter_busy
                    && beam_match(
                        self.pending_wait_target,
                        self.pending_wait_mask,
                        beam_vp,
                        comparator_hp,
                    );
                self.wait_target = self.pending_wait_target;
                self.wait_mask = self.pending_wait_mask;
                self.wait_bfd = self.pending_wait_bfd;
            }
            return false;
        }

        true
    }

    fn accept_fetch_word(&mut self, address: u32, value: u16) -> Option<(u16, u16)> {
        self.cck_phase = self.cck_phase.wrapping_add(1);
        self.pc = address.wrapping_add(2);
        if self.cck_phase < 2 {
            self.instruction_word1 = value;
            return None;
        }
        self.cck_phase = 0;
        let word1 = self.instruction_word1;
        let word2 = value;
        if word1 & 1 == 0 {
            // MOVE: reg = word1 & $1FE; val = word2.
            let reg = word1 & 0x1FE;
            // "Dangerous" MOVE per HRM Appendix A / WinUAE
            // test_copper_dangerous: a MOVE to a register address
            // below $80 halts the copper unless CDANG (COPCON bit 1)
            // has been set. CDANG defaults clear at reset; KS 1.3 boot
            // never sets it.
            //
            // This is the mechanism that rescues real 512K-chip-only
            // A500s when VBL leaves COP2LC = ExecBase: the first
            // ExecBase longword (ln_Succ = 0) decodes as MOVE $000,
            // which halts the copper immediately, preventing it from
            // executing ExecBase struct bytes as instructions.
            if reg < 0x80 && !self.cdang {
                self.stopped = true;
                return None;
            }
            // A Copper MOVE to COPJMP starts the two restart reads. The
            // current list remains the bus address source until reload.
            match reg {
                0x088 | 0x08A => {
                    self.cck_phase = RESTART_FIRST + u8::from(reg == 0x08A);
                    None
                }
                _ => Some((reg, word2)),
            }
        } else {
            // WAIT or SKIP — distinguished by word2 bit 0.
            let target = word1 & 0xFFFE;
            // Enable mask: word2 bits 14-1 come from the instruction.
            // Bit 15 (BFD) is NOT part of the mask (separate
            // semantics). Bit 0 (WAIT/SKIP flag) is not a position
            // bit. VP bit 7 is ALWAYS compared per HRM — force mask
            // bit 15 = 1.
            let mask = (word2 & 0x7FFE) | 0x8000;
            let bfd = (word2 & 0x8000) != 0;

            // WAIT and SKIP share the deferred comparison phase. BFD has
            // the same blitter synchronization meaning for both: with BFD=0
            // the beam condition is insufficient while externally visible
            // BBUSY is asserted; BFD=1 ignores the blitter. Stashing the
            // instruction kind is necessary because visible busy can change
            // between decode and the decision CCK.
            self.pending_wait_delay = true;
            self.pending_wait_target = target;
            self.pending_wait_mask = mask;
            self.pending_wait_bfd = bfd;
            self.pending_wait_is_skip = word2 & 1 != 0;
            self.pending_wait_idle = !self.pending_wait_is_skip;
            None
        }
    }
}

/// Compare the current beam position against a WAIT/SKIP target
/// using the enable mask defined by IR2. Returns true when the
/// masked current position is `>=` the masked target — the condition
/// WAIT releases on and SKIP skips on.
///
/// Position semantics:
/// - Per the Amiga Hardware Reference Manual 3rd ed., "Coprocessor
///   Hardware", HP bit 0 is NOT used in the comparison (step of 2 CCKs).
/// - `comparator_hp` is the horizontal counter projection supplied by Agnus,
///   rather than the physical beam position.
/// - Per the manual, VP bit 7 is always compared (the mask's bit 15 is
///   forced on).
/// - Per the manual, only the low 8 bits of vpos are used — vpos > 255
///   wraps to 0 for comparison purposes.
#[must_use]
pub fn beam_match(target: u16, mask: u16, beam_vp: u16, comparator_hp: u16) -> bool {
    let current = ((beam_vp & 0x00FF) << 8) | (comparator_hp & 0x00FE);
    (current & mask) >= (target & mask)
}

#[cfg(test)]
mod tests {
    use super::*;
    // Test the copper against the concrete OCS Denise — the copper
    // is chipset-agnostic so any DeniseChip impl would do, but
    // DeniseOcs is the canonical reference.
    use crate::denise::Denise;
    use emu198x_commodore_denise_ocs::DeniseOcs;
    type TestDenise = Denise<DeniseOcs>;

    /// Record a Denise-owned MOVE without advancing the separate display
    /// clock. These tests use palette entries only as a convenient sink for
    /// Copper control-flow assertions; board-level RGA propagation is covered
    /// by the programmable-HBLANK write-timing integration test.
    fn record_denise_move_without_output_tick(denise: &mut TestDenise, register: u16, value: u16) {
        denise.ocs.write_word(register, value);
    }

    fn build_test_memory_with_list(list: &[(u16, u16)], at: u32) -> Memory {
        let mut mem = Memory::new(vec![0u8; 256 * 1024]);
        // Drop overlay so chip RAM writes via this mem helper land
        // in chip RAM (Memory's overlay default is true).
        mem.set_overlay(false);
        for (i, (w1, w2)) in list.iter().enumerate() {
            let off = at + (i as u32) * 4;
            mem.write_byte(off, (*w1 >> 8) as u8);
            mem.write_byte(off + 1, *w1 as u8);
            mem.write_byte(off + 2, (*w2 >> 8) as u8);
            mem.write_byte(off + 3, *w2 as u8);
        }
        mem
    }

    /// Mirror of the driver's copper grant for a copper-only test
    /// (no bitplane / sprite DMA): the even free cells, minus the
    /// `0xE0` block, are the copper's slots (#30, `current_slot`).
    fn copper_slot_granted(hpos: u16) -> bool {
        hpos.is_multiple_of(2) && hpos != 0xE0
    }

    /// Project one PAL physical position onto the horizontal counter value
    /// supplied by Agnus in production.
    fn pal_comparator_hpos(hpos: u16) -> u16 {
        (hpos + 2) % 0x00E2
    }

    /// Tick the copper for `ccks` wall-CCKs, advancing hpos each
    /// tick and holding vpos fixed. Grants the copper its even free
    /// cells so it sees unconstrained availability. MOVEs returned by
    /// the copper are recorded in Denise's register mirror. These tests do not
    /// advance the display clock, so they intentionally bypass the board-level
    /// RGA propagation stage. The machine layer wires production MOVEs through
    /// the full `dispatch_custom_write` path.
    fn run_ccks(copper: &mut Copper, mem: &Memory, denise: &mut TestDenise, vpos: u16, ccks: u16) {
        for i in 0..ccks {
            let hpos = i % 227;
            if let Some((reg, val)) = copper.tick_cck(
                mem,
                vpos,
                pal_comparator_hpos(hpos),
                copper_slot_granted(hpos),
                false,
            ) {
                record_denise_move_without_output_tick(denise, reg, val);
            }
        }
    }

    #[test]
    fn move_writes_chipset_register() {
        let mem = build_test_memory_with_list(&[(0x0180, 0x0F0F), (0xFFFF, 0xFFFE)], 0x1000);
        let mut denise = TestDenise::new();
        let mut copper = Copper::new();
        copper.cop1lc = 0x1000;
        copper.jump1();

        // Copper instruction = 2 odd-CCK memory cycles = 4 wall CCKs
        // when unconstrained. Run 4 wall CCKs with hpos cycling 0..3.
        run_ccks(&mut copper, &mem, &mut denise, 0, 4);
        assert_eq!(denise.color(0), 0x0F0F);
    }

    #[test]
    fn both_instruction_fetch_cells_are_reported_as_bus_use() {
        let mem = build_test_memory_with_list(&[(0x0180, 0x0F0F)], 0x1000);
        let mut copper = Copper::new();
        copper.cop1lc = 0x1000;
        copper.jump1();

        assert_eq!(copper.tick_cck(&mem, 0, 0, true, false), None);
        assert_eq!(copper.cck_phase, 1);
        assert!(
            copper.bus_used_this_cck,
            "the first modeled word-fetch cell belongs to the Copper",
        );

        copper.bus_used_this_cck = false;
        assert_eq!(
            copper.tick_cck(&mem, 0, 2, true, false),
            Some((0x0180, 0x0F0F)),
        );
        assert_eq!(copper.cck_phase, 0);
        assert!(
            copper.bus_used_this_cck,
            "the second modeled word-fetch cell belongs to the Copper",
        );
    }

    #[test]
    fn move_does_not_run_when_slot_never_granted() {
        // Agnus never grants the copper a slot (e.g. every cell taken
        // by a higher-priority channel): the copper gets zero memory
        // cycles and must not execute.
        let mem = build_test_memory_with_list(&[(0x0180, 0x0F0F), (0xFFFF, 0xFFFE)], 0x1000);
        let mut denise = TestDenise::new();
        let mut copper = Copper::new();
        copper.cop1lc = 0x1000;
        copper.jump1();

        for i in 0..40u16 {
            let write = copper.tick_cck(&mem, 0, pal_comparator_hpos(i % 227), false, false);
            if let Some((reg, val)) = write {
                record_denise_move_without_output_tick(&mut denise, reg, val);
            }
        }
        assert_eq!(
            denise.color(0),
            0x0000,
            "copper must not run when its slot is never granted",
        );
    }

    #[test]
    fn move_blocked_when_bitplane_steals_every_copper_cell() {
        // Copper MOVE needs 2 granted cells. Agnus withholds the grant
        // on the even cells (simulating bitplane / sprite DMA claiming
        // every cell the copper would otherwise take), so the copper
        // never completes.
        let mem = build_test_memory_with_list(&[(0x0180, 0x0F0F), (0xFFFF, 0xFFFE)], 0x1000);
        let mut denise = TestDenise::new();
        let mut copper = Copper::new();
        copper.cop1lc = 0x1000;
        copper.jump1();

        for i in 0..40u16 {
            // Grant nothing: every potential copper cell is contended.
            if let Some((reg, val)) =
                copper.tick_cck(&mem, 0, pal_comparator_hpos(i % 227), false, false)
            {
                record_denise_move_without_output_tick(&mut denise, reg, val);
            }
        }
        assert_eq!(
            denise.color(0),
            0x0000,
            "copper must yield when bitplane DMA steals its cells",
        );
    }

    #[test]
    fn wait_pauses_until_beam_target() {
        // WAIT line 5, full mask, then MOVE COLOR00=$0FFF.
        let mem = build_test_memory_with_list(
            &[
                (0x0501, 0xFFFE), // WAIT v=5, h=0, full mask
                (0x0180, 0x0FFF), // MOVE COLOR00 = $0FFF (after wait)
                (0xFFFF, 0xFFFE),
            ],
            0x1000,
        );
        let mut denise = TestDenise::new();
        let mut copper = Copper::new();
        copper.cop1lc = 0x1000;
        copper.jump1();

        // Two fetch cells, then two free idle cells before comparison.
        run_ccks(&mut copper, &mem, &mut denise, 0, 8);
        assert!(copper.waiting);

        // Tick more with beam still below target — MOVE doesn't run.
        for i in 0..50u16 {
            let hpos = i % 227;
            if let Some((reg, val)) = copper.tick_cck(
                &mem,
                4,
                pal_comparator_hpos(hpos),
                copper_slot_granted(hpos),
                false,
            ) {
                record_denise_move_without_output_tick(&mut denise, reg, val);
            }
        }
        assert_eq!(denise.color(0), 0);

        // Tick with beam at target — the WAIT releases on the first
        // CCK (the release check runs every cycle), then the copper
        // needs 2 granted even cells to fetch + execute the MOVE.
        // 6 wall CCKs covers the release plus those two grants.
        run_ccks(&mut copper, &mem, &mut denise, 5, 6);
        assert_eq!(denise.color(0), 0x0FFF, "MOVE after WAIT release");
    }

    #[test]
    fn wait_fetches_then_consumes_two_idle_cells_before_pausing() {
        let mem = build_test_memory_with_list(&[(0x0501, 0xFFFE), (0xFFFF, 0xFFFE)], 0x1000);
        let mut denise = TestDenise::new();
        let mut copper = Copper::new();
        copper.cop1lc = 0x1000;
        copper.jump1();
        run_ccks(&mut copper, &mem, &mut denise, 0, 4);
        assert!(!copper.waiting);
        assert!(copper.pending_wait_delay);
        assert!(copper.pending_wait_idle);
        run_ccks(&mut copper, &mem, &mut denise, 0, 2);
        assert!(!copper.waiting, "first idle cell cannot commit comparison");
        assert!(copper.pending_wait_delay);
        assert!(!copper.pending_wait_idle);
        run_ccks(&mut copper, &mem, &mut denise, 0, 2);
        assert!(
            copper.waiting,
            "second idle cell samples the unmatched beam"
        );
        assert!(!copper.pending_wait_delay);
    }

    /// Direct beam_match coverage of the mask semantics in the HRM.
    #[test]
    fn beam_match_masks_per_hrm() {
        // Target $9600 (line 150, hp 0), VE = $7F (all vpos bits),
        // HE = $00 (hpos ignored) → mask after force-bit-15 = $FF00.
        let target = 0x9600;
        let mask = (0xFF00u16 & 0x7FFE) | 0x8000;

        // vpos=149: below, shouldn't match.
        assert!(!beam_match(target, mask, 149, 0));
        assert!(!beam_match(target, mask, 149, 0xE2));
        // vpos=150: matches regardless of hpos (hpos masked out).
        assert!(beam_match(target, mask, 150, 0));
        assert!(beam_match(target, mask, 150, 0xE2));
        // vpos=200: past, matches.
        assert!(beam_match(target, mask, 200, 0));
    }

    #[test]
    fn beam_match_vp_bit7_is_always_compared() {
        // Even with VE=$00 (target tries to mask all vpos bits) the
        // HRM says VP bit 7 is ALWAYS compared. So if target has
        // VP bit 7 = 1 and current has VP bit 7 = 0, WAIT never
        // releases.
        let target = 0x8000; // VP=128, HP=0
        // All low bits masked out; bit 15 forced per HRM.
        let mask = 0x8000u16;

        assert!(!beam_match(target, mask, 127, 0));
        assert!(!beam_match(target, mask, 10, 0xE2));
        assert!(beam_match(target, mask, 128, 0));
        assert!(beam_match(target, mask, 200, 0));
    }

    #[test]
    fn beam_match_hp_bit0_is_ignored() {
        // Target IR1 = $0005: WAIT flag (bit 0) + HP bit 1 (bit 1) +
        // HP bit 2 (bit 2) → HP field value 2, which in HRM's
        // "horizontal position" terms is beam_hp = 4.
        //   target (after clearing flag) = $0004
        //   mask bits 7-1 set → mask = $80FE
        let target = 0x0004;
        let mask = (0x00FEu16 & 0x7FFE) | 0x8000;

        // comparator HP = 3 clears to 2 and remains below the target.
        assert!(!beam_match(target, mask, 0, 3));
        // Comparator positions 4 and 5 both compare as 4.
        assert!(beam_match(target, mask, 0, 4));
        assert!(beam_match(target, mask, 0, 5));
        assert!(beam_match(target, mask, 0, 6));
    }

    #[test]
    fn beam_match_uses_the_comparator_visible_horizontal_position() {
        let target_e0 = 0x00E0;
        let target_00 = 0x0000;
        let mask = 0x80FE;

        // Agnus owns physical-to-comparator projection. Copper consumes the
        // projected value literally, then clears HP bit 0.
        assert!(!beam_match(target_e0, mask, 0, 0x00DE));
        assert!(beam_match(target_e0, mask, 0, 0x00E0));
        assert!(!beam_match(target_e0, mask, 0, 0x0000));
        assert!(beam_match(target_00, mask, 0, 0x0000));
    }

    #[test]
    fn wait_with_horizontal_mask_ignores_hpos() {
        // WAIT line 10 with HE=0 (horizontal ignored). MOVE runs as
        // soon as vpos == 10 regardless of hpos.
        // IR1 = $0A01 (VP=10, HP=0, flag=1)
        // IR2 = $FF00 (BFD=1, VE=$7F, HE=$00, flag=0)
        let mem = build_test_memory_with_list(
            &[(0x0A01, 0xFF00), (0x0180, 0x0ABC), (0xFFFF, 0xFFFE)],
            0x2000,
        );
        let mut denise = TestDenise::new();
        let mut copper = Copper::new();
        copper.cop1lc = 0x2000;
        copper.jump1();

        // Execute both fetch cells and both free idle cells at vpos=0.
        run_ccks(&mut copper, &mem, &mut denise, 0, 8);
        assert!(copper.waiting);
        assert_eq!(copper.wait_target, 0x0A00);
        // Mask: (0xFF00 & 0x7FFE) | 0x8000 = 0xFF00.
        assert_eq!(copper.wait_mask, 0xFF00);

        // Advance beam to vpos=10 — the WAIT releases on the first
        // CCK, then the copper takes 2 granted even cells to fetch +
        // execute the MOVE. 6 wall CCKs covers it without overrunning
        // into end-of-list.
        run_ccks(&mut copper, &mem, &mut denise, 10, 6);
        assert_eq!(denise.color(0), 0x0ABC, "MOVE after horizontal-masked WAIT");
    }

    #[test]
    fn skip_consumes_next_instruction_when_condition_met() {
        // SKIP if vpos >= 5 (full mask), followed by two MOVEs.
        // IR1 = $0501 (WAIT/SKIP flag), IR2 = $FFFF (SKIP, full mask).
        let mem = build_test_memory_with_list(
            &[
                (0x0501, 0xFFFF), // SKIP if beam >= (5, 0)
                (0x0180, 0x0F00), // COLOR00 = $F00
                (0x0182, 0x00F0), // COLOR01 = $0F0
                (0xFFFF, 0xFFFE),
            ],
            0x3000,
        );
        let mut denise = TestDenise::new();
        let mut copper = Copper::new();
        copper.cop1lc = 0x3000;
        copper.jump1();

        // Beam past target → SKIP consumes COLOR00 MOVE, only COLOR01
        // runs. Sixteen wall CCKs cover the SKIP decision phase and
        // the following MOVE fetch without reaching the sentinel.
        run_ccks(&mut copper, &mem, &mut denise, 100, 16);
        assert_eq!(denise.color(0), 0x0000);
        assert_eq!(denise.color(1), 0x00F0);
    }

    #[test]
    fn copjmp2_strobe_inside_list_jumps_to_cop2lc() {
        // A copper list can chain to another list mid-flight by
        // writing to COPJMP1 ($088) or COPJMP2 ($08A). Real Agnus
        // treats these writes as strobes that reload the copper PC.
        // Chipset::write_word doesn't handle them (they're not
        // stored registers), so Copper must handle them directly.
        //
        // List at $1000:
        //   MOVE COLOR00 = $0F00   (sets color marker #1)
        //   MOVE $08A = 0          (COPJMP2 — jumps to COP2LC)
        //   MOVE COLOR01 = $00F0   (should NOT run — jumped past)
        //   ...
        // List at $2000 (COP2LC target):
        //   MOVE COLOR02 = $00FF   (runs after the jump)
        //   ...
        let mem = build_test_memory_with_list(
            &[
                (0x0180, 0x0F00), // MOVE COLOR00
                (0x008A, 0x0000), // MOVE COPJMP2 strobe
                (0x0182, 0x00F0), // MOVE COLOR01 (should be skipped)
                (0xFFFF, 0xFFFE), // end
            ],
            0x1000,
        );
        // Stash the COP2LC target list at $2000. Re-use a fresh
        // memory helper call that appends to the same chip RAM.
        let mut mem = mem;
        let target_list = [(0x0184u16, 0x00FFu16), (0xFFFF, 0xFFFE)];
        for (i, (w1, w2)) in target_list.iter().enumerate() {
            let off = 0x2000 + (i as u32) * 4;
            mem.write_byte(off, (*w1 >> 8) as u8);
            mem.write_byte(off + 1, *w1 as u8);
            mem.write_byte(off + 2, (*w2 >> 8) as u8);
            mem.write_byte(off + 3, *w2 as u8);
        }

        let mut denise = TestDenise::new();
        let mut copper = Copper::new();
        copper.cop1lc = 0x1000;
        copper.cop2lc = 0x2000;
        copper.jump1();

        // Plenty of cycles to run through MOVE + COPJMP2 + MOVE.
        run_ccks(&mut copper, &mem, &mut denise, 10, 20);
        assert_eq!(
            denise.color(0),
            0x0F00,
            "first MOVE before COPJMP2 should run"
        );
        assert_eq!(
            denise.color(1),
            0x0000,
            "MOVE after COPJMP2 in list-1 must NOT run (jumped past)",
        );
        assert_eq!(
            denise.color(2),
            0x00FF,
            "MOVE in list-2 (at COP2LC) should run after the jump",
        );
    }

    #[test]
    fn dangerous_move_stops_copper() {
        // MOVE to BLTDDAT (reg $000) with CDANG=0 must halt the
        // copper. The write is discarded and subsequent instructions
        // do not execute until a COPJMP strobe restarts it.
        let mem = build_test_memory_with_list(
            &[
                (0x0000, 0x1234), // MOVE BLTDDAT (dangerous)
                (0x0180, 0x0F00), // MOVE COLOR00=$F00 (must NOT run)
                (0xFFFF, 0xFFFE),
            ],
            0x5000,
        );
        let mut denise = TestDenise::new();
        let mut copper = Copper::new();
        copper.cop1lc = 0x5000;
        copper.jump1();

        run_ccks(&mut copper, &mem, &mut denise, 0, 40);
        assert_eq!(
            denise.color(0),
            0x0000,
            "COLOR00 must NOT have been written — dangerous MOVE halts copper"
        );
        assert!(
            copper.stopped,
            "copper should be stopped after dangerous MOVE"
        );

        // Restart via COPJMP1: COP1LC unchanged → copper re-runs the
        // same dangerous MOVE and halts again. But if we reset COP1LC
        // to a safe list first, it resumes.
        let mem2 = build_test_memory_with_list(&[(0x0180, 0x0ABC), (0xFFFF, 0xFFFE)], 0x6000);
        copper.cop1lc = 0x6000;
        copper.jump1();
        assert!(!copper.stopped, "COPJMP1 must clear stopped");
        run_ccks(&mut copper, &mem2, &mut denise, 0, 8);
        assert_eq!(denise.color(0), 0x0ABC, "copper restarts after COPJMP1");
    }

    #[test]
    fn safe_register_threshold_is_exactly_dollar_80() {
        // Reg $7E is still dangerous ($< $80); reg $80 is safe.
        for (reg, should_halt) in [(0x007E, true), (0x0080, false)] {
            let mem = build_test_memory_with_list(&[(reg, 0x1234), (0xFFFF, 0xFFFE)], 0x7000);
            let mut denise = TestDenise::new();
            let mut copper = Copper::new();
            copper.cop1lc = 0x7000;
            copper.jump1();
            run_ccks(&mut copper, &mem, &mut denise, 0, 8);
            assert_eq!(
                copper.stopped,
                should_halt,
                "reg ${reg:03X} should {} the copper",
                if should_halt { "halt" } else { "NOT halt" }
            );
        }
    }

    #[test]
    fn skip_does_not_consume_when_beam_before_target() {
        let mem = build_test_memory_with_list(
            &[
                (0x6401, 0xFFFF), // SKIP if beam >= (100, 0)
                (0x0180, 0x0F00), // COLOR00 = $F00 (should run)
                (0xFFFF, 0xFFFE),
            ],
            0x4000,
        );
        let mut denise = TestDenise::new();
        let mut copper = Copper::new();
        copper.cop1lc = 0x4000;
        copper.jump1();

        run_ccks(&mut copper, &mem, &mut denise, 10, 12);
        assert_eq!(denise.color(0), 0x0F00);
    }

    /// Drive a real beam across the line-255 → 256 wrap through the
    /// canonical PAL-bottom sequence and report the line on which the
    /// post-crossing MOVE fires. Returns `Some(line)` or `None` if the
    /// copper never reached the MOVE within the frame.
    fn ffdf_crossing_fire_line() -> Option<u16> {
        // WAIT $FFDF (cross line 255), WAIT $1C01 (target line 284),
        // MOVE COLOR00, end. Full PAL line = 227 CCKs (hpos 0..=226).
        let mem = build_test_memory_with_list(
            &[
                (0xFFDF, 0xFFFE),
                (0x1C01, 0xFFFE),
                (0x0180, 0x0F00),
                (0xFFFF, 0xFFFE),
            ],
            0x1000,
        );
        let mut denise = TestDenise::new();
        let mut copper = Copper::new();
        copper.cop1lc = 0x1000;
        copper.jump1();

        for vpos in 250u16..312 {
            for hpos in 0u16..227 {
                if let Some((reg, val)) = copper.tick_cck(
                    &mem,
                    vpos,
                    pal_comparator_hpos(hpos),
                    copper_slot_granted(hpos),
                    false,
                ) {
                    record_denise_move_without_output_tick(&mut denise, reg, val);
                    if reg == 0x0180 {
                        return Some(vpos);
                    }
                }
            }
        }
        None
    }

    #[test]
    fn ffdf_line255_crossing_waits_for_the_real_target_line() {
        // Regression for #458. After `WAIT $FFDF` crosses line 255
        // (V[7:0] = $FF), a following `WAIT $1C01` must wait for the
        // beam to wrap to line 256 (V[7:0] = 0) and count up to $1C —
        // i.e. fire at line 284 — NOT fire immediately at the crossing.
        //
        // The bug fired it at line 256 because the copper evaluated the
        // second WAIT's beam comparison at fetch time (still V[7:0]=$FF,
        // and $FF >= $1C), instead of at the hardware WAITSKIP2 point a
        // couple of CCKs later, by which the beam has wrapped.
        let line = ffdf_crossing_fire_line();
        assert_eq!(
            line,
            Some(284),
            "post-crossing MOVE must fire at line 284, not at the crossing"
        );
    }

    #[test]
    fn bfd0_wait_blocks_until_blitter_idle() {
        // Regression for #33. A WAIT with BFD=0 (word2 bit 15 clear) is
        // the copper↔blitter sync idiom: it must NOT release while the
        // blitter is busy, even once the beam position is reached.
        let mem = build_test_memory_with_list(
            &[
                (0x0001, 0x7FFE), // WAIT vp=0, BFD=0 (bit 15 clear)
                (0x0180, 0x0F00), // MOVE COLOR00 = $0F00
                (0xFFFF, 0xFFFE),
            ],
            0x1000,
        );
        let mut denise = TestDenise::new();
        let mut copper = Copper::new();
        copper.cop1lc = 0x1000;
        copper.jump1();

        // Beam already past the target, but the blitter is busy: the
        // WAIT must hold, so the MOVE never runs.
        for i in 0..40u16 {
            let hpos = i % 227;
            if let Some((reg, val)) = copper.tick_cck(
                &mem,
                0,
                pal_comparator_hpos(hpos),
                copper_slot_granted(hpos),
                true,
            ) {
                record_denise_move_without_output_tick(&mut denise, reg, val);
            }
        }
        assert_eq!(
            denise.color(0),
            0x0000,
            "BFD=0 WAIT must hold while the blitter is busy"
        );
        assert!(copper.waiting, "copper stays parked at the BFD=0 WAIT");

        // Blitter goes idle: the WAIT releases and the MOVE runs.
        for i in 0..8u16 {
            let hpos = i % 227;
            if let Some((reg, val)) = copper.tick_cck(
                &mem,
                0,
                pal_comparator_hpos(hpos),
                copper_slot_granted(hpos),
                false,
            ) {
                record_denise_move_without_output_tick(&mut denise, reg, val);
            }
        }
        assert_eq!(
            denise.color(0),
            0x0F00,
            "BFD=0 WAIT releases once the blitter is idle"
        );
    }

    fn color_after_matching_skip(skip_word2: u16, blitter_busy: bool) -> u16 {
        let mem = build_test_memory_with_list(
            &[
                (0x0001, skip_word2), // matching SKIP at vp=0
                (0x0180, 0x0F00),     // skipped only when the full condition is true
                (0xFFFF, 0xFFFE),
            ],
            0x1000,
        );
        let mut denise = TestDenise::new();
        let mut copper = Copper::new();
        copper.cop1lc = 0x1000;
        copper.jump1();

        for hpos in 0..40u16 {
            if let Some((reg, val)) = copper.tick_cck(
                &mem,
                0,
                pal_comparator_hpos(hpos),
                copper_slot_granted(hpos),
                blitter_busy,
            ) {
                record_denise_move_without_output_tick(&mut denise, reg, val);
            }
        }
        denise.color(0)
    }

    #[test]
    fn skip_applies_the_same_bfd_blitter_condition_as_wait() {
        assert_eq!(
            color_after_matching_skip(0x7FFF, true),
            0x0F00,
            "BFD=0 SKIP must not skip while externally visible BBUSY is set",
        );
        assert_eq!(
            color_after_matching_skip(0x7FFF, false),
            0x0000,
            "BFD=0 SKIP must skip once the blitter is externally idle",
        );
        assert_eq!(
            color_after_matching_skip(0xFFFF, true),
            0x0000,
            "BFD=1 SKIP must ignore blitter busy",
        );
    }

    #[test]
    fn skip_samples_visible_busy_in_its_deferred_comparison_phase() {
        let mem = build_test_memory_with_list(
            &[
                (0x0001, 0x7FFF), // matching SKIP, BFD=0
                (0x0180, 0x0F00), // retained only when comparison sees busy
                (0xFFFF, 0xFFFE),
            ],
            0x1000,
        );

        let mut became_busy = Copper::new();
        became_busy.cop1lc = 0x1000;
        became_busy.jump1();
        assert_eq!(became_busy.tick_cck(&mem, 0, 0, true, false), None);
        assert_eq!(became_busy.tick_cck(&mem, 0, 2, true, false), None);
        assert!(became_busy.pending_wait_delay);
        assert!(became_busy.pending_wait_is_skip);
        assert_eq!(
            became_busy.pc, 0x1004,
            "SKIP must not consume the next pair at decode",
        );

        assert_eq!(became_busy.tick_cck(&mem, 0, 4, true, true), None);
        assert!(!became_busy.pending_wait_delay);
        assert_eq!(
            became_busy.pc, 0x1004,
            "BBUSY asserted after decode must prevent the pending SKIP",
        );
        assert_eq!(became_busy.tick_cck(&mem, 0, 6, true, true), None);
        assert_eq!(
            became_busy.tick_cck(&mem, 0, 8, true, true),
            Some((0x0180, 0x0F00)),
            "the retained MOVE must execute",
        );

        let mut became_idle = Copper::new();
        became_idle.cop1lc = 0x1000;
        became_idle.jump1();
        assert_eq!(became_idle.tick_cck(&mem, 0, 0, true, true), None);
        assert_eq!(became_idle.tick_cck(&mem, 0, 2, true, true), None);
        assert!(became_idle.pending_wait_is_skip);
        assert_eq!(became_idle.tick_cck(&mem, 0, 4, true, false), None);
        assert_eq!(
            became_idle.pc, 0x1008,
            "BBUSY cleared after decode must let the pending SKIP consume the next pair",
        );
    }
    #[test]
    fn satisfied_wait_has_two_free_idle_cells_before_next_move() {
        let memory = build_test_memory_with_list(&[(0x0001, 0xFFFE), (0x0180, 0x0F00)], 0x1000);
        let mut copper = Copper::new();
        copper.cop1lc = 0x1000;
        copper.jump1();
        let mut moves = Vec::new();
        let mut owned = Vec::new();
        for cck in 0..12 {
            copper.bus_used_this_cck = false;
            if let Some(value) = copper.tick_cck(&memory, 0, cck + 2, cck % 2 == 0, false) {
                moves.push((cck, value));
            }
            if copper.bus_used_this_cck {
                owned.push(cck);
            }
            if cck == 4 {
                assert!(copper.pending_wait_delay);
                assert!(!copper.pending_wait_idle);
            }
        }
        assert_eq!(moves, [(10, (0x0180, 0x0F00))]);
        assert_eq!(owned, [0, 2, 8, 10], "both idle stages yield the bus");
    }

    #[test]
    fn wait_idle_stalls_without_a_free_cell_and_comparison_samples_live_busy() {
        let memory = build_test_memory_with_list(&[(0x0001, 0x7FFE)], 0x1000);
        let mut copper = Copper::new();
        copper.cop1lc = 0x1000;
        copper.jump1();
        assert_eq!(copper.tick_cck(&memory, 0, 2, true, false), None);
        assert_eq!(copper.tick_cck(&memory, 0, 4, true, false), None);
        assert!(copper.pending_wait_idle);
        assert_eq!(copper.tick_cck(&memory, 0, 6, false, false), None);
        assert!(
            copper.pending_wait_idle,
            "an occupied cell cannot consume idle"
        );
        copper.bus_used_this_cck = false;
        assert_eq!(copper.tick_cck(&memory, 0, 8, true, false), None);
        assert!(!copper.pending_wait_idle);
        assert!(copper.pending_wait_delay);
        assert!(!copper.waiting, "idle must not evaluate the condition");
        assert!(!copper.bus_used_this_cck);
        assert_eq!(copper.tick_cck(&memory, 0, 10, false, true), None);
        assert!(
            copper.pending_wait_delay,
            "comparison also requires a free cell"
        );
        assert_eq!(copper.tick_cck(&memory, 0, 12, true, true), None);
        assert!(
            copper.waiting,
            "the second cell must observe newly asserted busy"
        );
        assert!(!copper.pending_wait_delay);
        assert!(!copper.bus_used_this_cck);
        copper.jump1();
        assert!(!copper.pending_wait_idle);
    }

    #[test]
    fn a_jump_strobed_with_copper_dma_off_loads_the_list_pointer_when_dma_returns() {
        // vAmigaTS Agnus/Copper/lc/lc1 (A500 photo): DMA off at vertical
        // blank, COP1LC changed in the handler, then DMA on. The Copper runs
        // the new list.
        let mut copper = Copper::new();
        copper.cop1lc = 0x1000;
        copper.pc = 0x3000;
        copper.waiting = true;
        copper.strobe_jump(1, false);
        assert_eq!(copper.pc, 0x3000, "no load while Copper DMA is off");
        assert!(copper.waiting);

        copper.cop1lc = 0x2000;
        copper.complete_pending_jump(false);
        assert_eq!(copper.pc, 0x3000);
        copper.complete_pending_jump(true);
        assert_eq!(
            copper.pc, 0x2000,
            "loads COP1LC as it stands when DMA returns"
        );
        assert!(!copper.waiting);
        assert_eq!(copper.pending_jump, None);

        // lc4: once taken, the jump is spent. A pointer changed afterwards
        // does nothing until the next strobe.
        copper.cop1lc = 0x4000;
        copper.complete_pending_jump(true);
        assert_eq!(copper.pc, 0x2000);
    }

    #[test]
    fn a_later_strobe_replaces_a_pending_jump() {
        // vAmigaTS lc1b (A500 photo): the vertical-blank restart is pending
        // when the handler strobes COPJMP2 and then changes COP2LC. The
        // Copper runs the new COP2LC target.
        let mut copper = Copper::new();
        copper.cop1lc = 0x1000;
        copper.cop2lc = 0x2000;
        copper.strobe_jump(1, false);
        copper.strobe_jump(2, false);
        copper.cop2lc = 0x2800;
        copper.complete_pending_jump(true);
        assert_eq!(copper.pc, 0x2800);

        // A strobe taken with DMA on clears anything still pending.
        copper.strobe_jump(2, false);
        copper.strobe_jump(1, true);
        assert_eq!(copper.pc, 0x1000);
        assert_eq!(copper.pending_jump, None);
    }

    #[test]
    fn a_jump_strobed_with_copper_dma_on_loads_at_once() {
        let mut copper = Copper::new();
        copper.cop2lc = 0x2000;
        copper.waiting = true;
        copper.strobe_jump(2, true);
        assert_eq!(copper.pc, 0x2000);
        assert!(!copper.waiting);
        assert_eq!(copper.pending_jump, None);
    }
}
