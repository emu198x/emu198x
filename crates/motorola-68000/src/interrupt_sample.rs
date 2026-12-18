//! Where an instruction takes the interrupt level it compares with the mask.
//!
//! An instruction compares the level the input synchronizer held when its
//! final prefetch began (MC68000 User's Manual 5.3). On a 68010 some
//! instructions take it earlier: a set number of clocks before that prefetch.
//! The CPU keeps the synchronized level of each recent clock so the final
//! prefetch can latch the one from that many clocks back.
//!
//! No Motorola document gives the 68010's sample points. They come from
//! photographs of an A500 with a 68010 running vAmigaTS's `CPU/IPL` programs,
//! where a raised level is taken straight after the instruction or one
//! instruction later. vAmiga's 68010 core samples at the same points and
//! draws the same pictures. With the 68000's sample point the 68010 takes
//! those interrupts one instruction early.

use serde::{Deserialize, Serialize};

/// The furthest back an instruction takes its level, in clocks.
pub const MAX_LOOKBACK: u8 = 10;

/// Bits one synchronized level occupies in [`InterruptLevelHistory::levels`].
const LEVEL_BITS: u32 = 3;

/// The synchronized level of each recent clock, and how far back the current
/// instruction's final prefetch looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterruptLevelHistory {
    /// The levels of the last [`MAX_LOOKBACK`] clocks, three bits each, the
    /// most recent in the lowest bits.
    levels: u32,
    /// Clocks before its final prefetch at which the current instruction
    /// takes its level; 0 takes the level as the prefetch begins.
    lookback: u8,
}

impl InterruptLevelHistory {
    const LEVELS_MASK: u32 = (1 << (LEVEL_BITS * MAX_LOOKBACK as u32)) - 1;

    /// Build a history from saved parts.
    ///
    /// # Errors
    /// The levels must fit [`MAX_LOOKBACK`] clocks, and the look-back must not
    /// exceed it.
    pub fn new(levels: u32, lookback: u8) -> Result<Self, String> {
        if levels & !Self::LEVELS_MASK != 0 {
            return Err(format!(
                "a 68000 interrupt level history holds {MAX_LOOKBACK} clocks"
            ));
        }
        if lookback > MAX_LOOKBACK {
            return Err(format!(
                "a 68000 instruction looks back at most {MAX_LOOKBACK} clocks for its interrupt level"
            ));
        }
        Ok(Self { levels, lookback })
    }

    /// The levels of the last [`MAX_LOOKBACK`] clocks, most recent lowest.
    #[must_use]
    pub const fn levels(self) -> u32 {
        self.levels
    }

    /// Clocks before its final prefetch at which the current instruction
    /// takes its level.
    #[must_use]
    pub const fn lookback(self) -> u8 {
        self.lookback
    }

    /// Record the level that was valid during the clock now ending.
    pub(crate) fn push(&mut self, level: u8) {
        self.levels = (self.levels << LEVEL_BITS | u32::from(level)) & Self::LEVELS_MASK;
    }

    pub(crate) fn set_lookback(&mut self, clocks: u8) {
        debug_assert!(clocks <= MAX_LOOKBACK);
        self.lookback = clocks;
    }

    /// The level to latch as a prefetch begins: `current`, the level valid
    /// now, or the one from [`Self::lookback`] clocks before.
    pub(crate) fn level_to_latch(self, current: u8) -> u8 {
        match self.lookback {
            0 => current,
            clocks => {
                let shift = LEVEL_BITS * (u32::from(clocks) - 1);
                (self.levels >> shift) as u8 & 7
            }
        }
    }
}

/// How many clocks before its final prefetch a 68010 instruction takes the
/// interrupt level; 0 for every instruction that takes it as the prefetch
/// begins, as the 68000 does.
///
/// - `ADD`, `SUB`, `AND` and `OR` into a data register, and `ADDX` and `SUBX`
///   between registers: 2 clocks, or 4 for a long, whose two idle clocks come
///   first.
/// - `CMP` into a data register and `CMPA`: 2.
/// - `ADDA` and `SUBA`: 4 from a word, a register or an immediate, which add
///   two idle clocks after the sample, otherwise 2.
/// - `CLR` to `(An)`, `(An)+` or `-(An)`: 4, before its write.
/// - `MOVE` from a register or an immediate to `(An)` or `(An)+`: before its
///   write, so 6, or 10 for a long.
/// - `BSR`: 8, during its push.
/// - `PEA` to an absolute address and `LINK`: 10, before the push.
///
/// The byte and word forms of the register arithmetic pass their programs
/// with either sample point; the rest do not.
pub(crate) const fn mc68010_lookback(opcode: u16) -> u8 {
    let opmode = (opcode >> 6) & 7;
    let mode = (opcode >> 3) & 7;
    let reg = opcode & 7;
    let register_or_immediate = mode <= 1 || (mode == 7 && reg == 4);
    match opcode & 0xF000 {
        // ADD and SUB into Dn, ADDA and SUBA, ADDX and SUBX between registers.
        0x9000 | 0xD000 => match opmode {
            2 => 4,
            0 | 1 => 2,
            3 => 4,
            7 if register_or_immediate => 4,
            7 => 2,
            4..=6 if opcode & 0x0038 == 0 => {
                if opmode == 6 {
                    4
                } else {
                    2
                }
            }
            _ => 0,
        },
        // OR and AND into Dn.
        0x8000 | 0xC000 => match opmode {
            2 => 4,
            0 | 1 => 2,
            _ => 0,
        },
        // CMP into Dn and CMPA.
        0xB000 => match opmode {
            0..=3 | 7 => 2,
            _ => 0,
        },
        // MOVE from a register or an immediate to (An) or (An)+.
        0x1000 | 0x2000 | 0x3000 if register_or_immediate && matches!(opmode, 2 | 3) => {
            if opcode & 0xF000 == 0x2000 { 10 } else { 6 }
        }
        0x4000 => {
            if opcode & 0xFFFE == 0x4878 || opcode & 0xFFF8 == 0x4E50 {
                // PEA (xxx).W or (xxx).L, and LINK.
                10
            } else if opcode & 0xFF00 == 0x4200 && opmode != 3 && mode >= 2 && mode <= 4 {
                // CLR (An), (An)+ or -(An).
                4
            } else {
                0
            }
        }
        // BSR.
        0x6000 if opcode & 0x0F00 == 0x0100 => 8,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_history_returns_the_level_from_the_chosen_clock() {
        let mut history = InterruptLevelHistory::default();
        for level in 1..=7 {
            history.push(level);
        }
        assert_eq!(history.level_to_latch(0), 0);
        history.set_lookback(1);
        assert_eq!(history.level_to_latch(0), 7);
        history.set_lookback(4);
        assert_eq!(history.level_to_latch(0), 4);
    }

    #[test]
    fn the_history_keeps_only_the_clocks_an_instruction_can_reach() {
        let mut history = InterruptLevelHistory::default();
        for _ in 0..20 {
            history.push(7);
        }
        assert!(InterruptLevelHistory::new(history.levels(), MAX_LOOKBACK).is_ok());
        assert!(InterruptLevelHistory::new(1 << 30, 0).is_err());
        assert!(InterruptLevelHistory::new(0, MAX_LOOKBACK + 1).is_err());
    }

    #[test]
    fn the_68010_table_matches_the_instruction_forms() {
        // CMPA.W D4,A4; ADD.L D4,D5; ADD.W D4,D5; ADDA.W D4,A4; ADDA.L (A4),A4.
        assert_eq!(mc68010_lookback(0xB8C4), 2);
        assert_eq!(mc68010_lookback(0xDA84), 4);
        assert_eq!(mc68010_lookback(0xDA44), 2);
        assert_eq!(mc68010_lookback(0xD8C4), 4);
        assert_eq!(mc68010_lookback(0xD9D4), 2);
        // ADDX.L D4,D5 and ADDX.L -(A4),-(A5); ADD.W D5,(A4).
        assert_eq!(mc68010_lookback(0xDB84), 4);
        assert_eq!(mc68010_lookback(0xDB8C), 0);
        assert_eq!(mc68010_lookback(0xDB54), 0);
        // MOVE.W D4,(A5); MOVE.L D4,(A5)+; MOVE.W (A4),(A5); MOVEA.W D4,A5.
        assert_eq!(mc68010_lookback(0x3A84), 6);
        assert_eq!(mc68010_lookback(0x2AC4), 10);
        assert_eq!(mc68010_lookback(0x3A94), 0);
        assert_eq!(mc68010_lookback(0x3A44), 0);
        // PEA (xxx).W, PEA (A4), LINK A6, CLR.W (A4), CLR.W D4, BSR, BRA.
        assert_eq!(mc68010_lookback(0x4878), 10);
        assert_eq!(mc68010_lookback(0x4854), 0);
        assert_eq!(mc68010_lookback(0x4E56), 10);
        assert_eq!(mc68010_lookback(0x4254), 4);
        assert_eq!(mc68010_lookback(0x4244), 0);
        assert_eq!(mc68010_lookback(0x6100), 8);
        assert_eq!(mc68010_lookback(0x6000), 0);
        // EOR.W D4,D5 and CMPM.W (A4)+,(A5)+; MULU and ABCD.
        assert_eq!(mc68010_lookback(0xB945), 0);
        assert_eq!(mc68010_lookback(0xBB4C), 0);
        assert_eq!(mc68010_lookback(0xCAC4), 0);
        assert_eq!(mc68010_lookback(0xCB04), 0);
    }
}
