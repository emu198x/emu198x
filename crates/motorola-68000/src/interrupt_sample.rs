//! Where an instruction takes the interrupt level it compares with the mask.
//!
//! An instruction compares the level the input synchronizer held when its
//! final prefetch began (MC68000 User's Manual 5.3). Some instructions take
//! it earlier: a set number of clocks before that prefetch, as a bus cycle
//! or an internal step begins. The CPU keeps the synchronized level of each
//! recent clock so the final prefetch can latch the one from that many clocks
//! back.
//!
//! No Motorola document gives these sample points. A real 68000 latches a
//! pending interrupt in an instruction's last microinstruction, which most
//! instructions spend starting their final prefetch. The 68000's times come
//! from fx68k, a core built from the 68000's microcode, run against every
//! instruction form; photographs of an A500 running vAmigaTS's `CPU/IPL`
//! programs agree with them. The 68010's come from photographs of an A500
//! fitted with one and from vAmiga's Moira core, which draws the same
//! pictures; where no program tests a form, they follow Moira.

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

/// Whose sample points an instruction follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SamplePoints {
    Mc68000,
    Mc68010,
}

/// How many clocks before its final prefetch an instruction takes the
/// interrupt level; 0 for every instruction that takes it as the prefetch
/// begins.
///
/// Both CPUs:
///
/// - `ABCD`, `SBCD`, and byte and word `ADDX` and `SUBX`, between `-(An)`
///   operands: 4 on the 68000, 6 on the 68010.
/// - `MOVEP` from memory to a register: 4 on the 68000, 6 on the 68010.
/// - `UNLK`: 4, during the second word of its pop.
/// - `LINK`: 8 on the 68000, 10 on the 68010.
/// - `MOVE.L` from a register or an immediate to `d16(An)` or `d8(An,Xn)`: 4,
///   during the second word of its write.
///
/// The 68000 only:
///
/// - `MOVE` to `(An)+`, and `MOVE.L` from a register or an immediate to
///   `(An)`: 4, during the write, or the second word of a long's.
/// - `CMPM`: 4, or 8 for a long.
/// - `ADDX.L` and `SUBX.L` between `-(An)` operands: 4, during the low word's
///   write.
/// - `PEA` to an indexed address: 2.
///
/// The 68010 only:
///
/// - `ADD`, `SUB`, `AND` and `OR` into a data register, and `ADDX` and `SUBX`
///   between registers: 2, or 4 for a long, whose two idle clocks come first.
/// - `CMP` into a data register, `CMPA` and `CMPM`: 2.
/// - `ADDA` and `SUBA`: 4 from a word, a register or an immediate, which add
///   two idle clocks after the sample, otherwise 2.
/// - `CLR` to `(An)`, `(An)+` or `-(An)`: 4, during its write.
/// - `MOVE` from a register or an immediate to `(An)` or `(An)+`: before its
///   write, so 6, or 10 for a long. From memory to `(An)+`: 4, during it.
/// - `BSR` and `JSR`: 8, during the second word of the push.
/// - `PEA` to an absolute address: 10, before the push.
///
/// The byte and word forms of the 68010's register arithmetic, and its
/// `CMPM`, pass their programs with either sample point; the rest do not.
pub(crate) const fn lookback(opcode: u16, cpu: SamplePoints) -> u8 {
    let mc68010 = matches!(cpu, SamplePoints::Mc68010);
    let opmode = (opcode >> 6) & 7;
    let mode = (opcode >> 3) & 7;
    let reg = opcode & 7;
    let register_or_immediate = mode <= 1 || (mode == 7 && reg == 4);
    match opcode & 0xF000 {
        // MOVEP from memory to a register.
        0x0000 if mode == 1 && matches!(opmode, 4 | 5) => {
            if mc68010 {
                6
            } else {
                4
            }
        }
        0x1000 | 0x2000 | 0x3000 => {
            let long = opcode & 0xF000 == 0x2000;
            match opmode {
                // (An) and (An)+ from a register or an immediate.
                2 | 3 if mc68010 && register_or_immediate => {
                    if long {
                        10
                    } else {
                        6
                    }
                }
                2 if long && register_or_immediate => 4,
                3 => 4,
                5 | 6 if long && register_or_immediate => 4,
                _ => 0,
            }
        }
        0x4000 => {
            if opcode & 0xFFF8 == 0x4E50 {
                // LINK.
                if mc68010 { 10 } else { 8 }
            } else if opcode & 0xFFF8 == 0x4E58 {
                // UNLK.
                4
            } else if opcode & 0xFFFE == 0x4878 {
                // PEA (xxx).W or (xxx).L.
                if mc68010 { 10 } else { 0 }
            } else if opcode & 0xFFF8 == 0x4870 || opcode == 0x487B {
                // PEA d8(An,Xn) or d8(PC,Xn).
                if mc68010 { 0 } else { 2 }
            } else if mc68010 && opcode & 0xFFC0 == 0x4E80 {
                // JSR.
                8
            } else if mc68010 && opcode & 0xFF00 == 0x4200 && opmode != 3 && mode >= 2 && mode <= 4
            {
                // CLR (An), (An)+ or -(An).
                4
            } else {
                0
            }
        }
        // BSR.
        0x6000 if mc68010 && opcode & 0x0F00 == 0x0100 => 8,
        // OR and AND into Dn; SBCD and ABCD.
        0x8000 | 0xC000 => match opmode {
            2 if mc68010 => 4,
            0 | 1 if mc68010 => 2,
            4 if mode == 1 => {
                if mc68010 {
                    6
                } else {
                    4
                }
            }
            _ => 0,
        },
        // ADD and SUB into Dn, ADDA and SUBA, ADDX and SUBX.
        0x9000 | 0xD000 => match opmode {
            2 | 3 if mc68010 => 4,
            0 | 1 if mc68010 => 2,
            7 if mc68010 && register_or_immediate => 4,
            7 if mc68010 => 2,
            4..=6 if mode == 0 && mc68010 => {
                if opmode == 6 {
                    4
                } else {
                    2
                }
            }
            4 | 5 if mode == 1 => {
                if mc68010 {
                    6
                } else {
                    4
                }
            }
            6 if mode == 1 && !mc68010 => 4,
            _ => 0,
        },
        // CMP into Dn and CMPA; CMPM.
        0xB000 => match opmode {
            0..=3 | 7 if mc68010 => 2,
            4..=6 if mode == 1 => {
                if mc68010 {
                    2
                } else if opmode == 6 {
                    8
                } else {
                    4
                }
            }
            _ => 0,
        },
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
    fn the_tables_match_the_instruction_forms() {
        use SamplePoints::{Mc68000, Mc68010};
        let cases: &[(u16, u8, u8, &str)] = &[
            (0xB8C4, 0, 2, "CMPA.W D4,A4"),
            (0xDA84, 0, 4, "ADD.L D4,D5"),
            (0xDA44, 0, 2, "ADD.W D4,D5"),
            (0xD8C4, 0, 4, "ADDA.W D4,A4"),
            (0xD9D4, 0, 2, "ADDA.L (A4),A4"),
            (0xDB84, 0, 4, "ADDX.L D4,D5"),
            (0xDB4C, 4, 6, "ADDX.W -(A4),-(A5)"),
            (0xDB8C, 4, 0, "ADDX.L -(A4),-(A5)"),
            (0x9B0C, 4, 6, "SUBX.B -(A4),-(A5)"),
            (0xCB0C, 4, 6, "ABCD -(A4),-(A5)"),
            (0x8B0C, 4, 6, "SBCD -(A4),-(A5)"),
            (0xCB04, 0, 0, "ABCD D4,D5"),
            (0xDB54, 0, 0, "ADD.W D5,(A4)"),
            (0x3A84, 0, 6, "MOVE.W D4,(A5)"),
            (0x2A84, 4, 10, "MOVE.L D4,(A5)"),
            (0x2ABC, 4, 10, "MOVE.L #imm,(A5)"),
            (0x2A94, 0, 0, "MOVE.L (A4),(A5)"),
            (0x2AC4, 4, 10, "MOVE.L D4,(A5)+"),
            (0x1AD4, 4, 4, "MOVE.B (A4),(A5)+"),
            (0x2B44, 4, 4, "MOVE.L D4,d16(A5)"),
            (0x2B84, 4, 4, "MOVE.L D4,d8(A5,Xn)"),
            (0x3B44, 0, 0, "MOVE.W D4,d16(A5)"),
            (0x2B54, 0, 0, "MOVE.L (A4),d16(A5)"),
            (0x3A94, 0, 0, "MOVE.W (A4),(A5)"),
            (0x3A44, 0, 0, "MOVEA.W D4,A5"),
            (0x090C, 4, 6, "MOVEP.W d16(A4),D4"),
            (0x094C, 4, 6, "MOVEP.L d16(A4),D4"),
            (0x098C, 0, 0, "MOVEP.W D4,d16(A4)"),
            (0x0904, 0, 0, "BTST D4,D4"),
            (0xBB4C, 4, 2, "CMPM.W (A4)+,(A5)+"),
            (0xBB8C, 8, 2, "CMPM.L (A4)+,(A5)+"),
            (0xB945, 0, 0, "EOR.W D4,D5"),
            (0x4878, 0, 10, "PEA $2000.W"),
            (0x4874, 2, 0, "PEA d8(A4,Xn)"),
            (0x4854, 0, 0, "PEA (A4)"),
            (0x4E56, 8, 10, "LINK A6"),
            (0x4E5E, 4, 4, "UNLK A6"),
            (0x4E94, 0, 8, "JSR (A4)"),
            (0x4254, 0, 4, "CLR.W (A4)"),
            (0x4244, 0, 0, "CLR.W D4"),
            (0x6100, 0, 8, "BSR"),
            (0x6000, 0, 0, "BRA"),
            (0xCAC4, 0, 0, "MULU"),
            (0x4E71, 0, 0, "NOP"),
        ];
        let wrong: Vec<_> = cases
            .iter()
            .filter(|&&(opcode, m68000, m68010, _)| {
                (lookback(opcode, Mc68000), lookback(opcode, Mc68010)) != (m68000, m68010)
            })
            .map(|&(opcode, _, _, name)| {
                format!(
                    "{name}: {} and {}",
                    lookback(opcode, Mc68000),
                    lookback(opcode, Mc68010)
                )
            })
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}
