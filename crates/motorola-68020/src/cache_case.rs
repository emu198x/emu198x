//! Clocks per instruction from the manual's "cache case" column: the
//! instruction is in the cache and overlaps nothing (MC68020 User's Manual,
//! section 8.2, tables 8.2.1 to 8.2.16).
//!
//! The figures assume three-clock data cycles. The core adds any longer waits
//! and treats each figure as a minimum, so three groups may read low here and
//! still be charged for their own bus cycles and address arithmetic:
//!
//! * full-format indexed modes, which use the brief-format figure;
//! * memory bit fields, which use the figure for fewer than five bytes;
//! * instructions that enter or leave an exception, which return 0.
//!
//! A figure is a minimum, so it can't shorten an instruction whose own steps
//! take longer. The 68020 finishes some writes alongside other work, and the
//! core runs them one after another, so `BSR`, `LINK` and some stores take one
//! to four clocks more than the manual gives.

use motorola_68000::Cpu68000;

/// The manual's groups of effective address, in its own order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ea {
    Register,
    Indirect,
    PostIncrement,
    PreDecrement,
    Displacement,
    Index,
    AbsoluteWord,
    AbsoluteLong,
    Immediate,
}

impl Ea {
    const fn new(field: u16) -> Self {
        match (field >> 3 & 7, field & 7) {
            (0 | 1, _) => Self::Register,
            (2, _) => Self::Indirect,
            (3, _) => Self::PostIncrement,
            (4, _) => Self::PreDecrement,
            (5, _) | (7, 2) => Self::Displacement,
            (6, _) | (7, 3) => Self::Index,
            (7, 0) => Self::AbsoluteWord,
            (7, 1) => Self::AbsoluteLong,
            _ => Self::Immediate,
        }
    }

    fn is_memory(self) -> bool {
        !matches!(self, Self::Register | Self::Immediate)
    }

    /// 8.2.1, fetch effective address.
    fn fetch(self, long: bool) -> u16 {
        match self {
            Self::Register => 0,
            Self::Indirect | Self::PostIncrement | Self::AbsoluteWord | Self::AbsoluteLong => 4,
            Self::PreDecrement | Self::Displacement => 5,
            Self::Index => 7,
            Self::Immediate if long => 4,
            Self::Immediate => 2,
        }
    }

    /// 8.2.2, fetch immediate effective address.
    fn fetch_after_immediate(self, long: bool) -> u16 {
        let word = match self {
            Self::Indirect => return 4,
            Self::Register => 2,
            Self::Immediate => 4,
            Self::PreDecrement | Self::Displacement | Self::AbsoluteWord => 5,
            Self::PostIncrement | Self::AbsoluteLong => 6,
            Self::Index => 9,
        };
        word + 2 * u16::from(long)
    }

    /// 8.2.3, calculate effective address.
    fn calculate(self) -> u16 {
        match self {
            Self::Register | Self::Immediate => 0,
            Self::AbsoluteLong | Self::Index => 4,
            _ => 2,
        }
    }

    /// 8.2.4, calculate immediate effective address, for a word immediate.
    fn calculate_after_word(self) -> u16 {
        match self {
            Self::Register | Self::Indirect | Self::Immediate => 2,
            Self::Index => 6,
            _ => 4,
        }
    }

    /// 8.2.5, jump effective address.
    fn jump(self) -> u16 {
        match self {
            Self::Displacement => 4,
            Self::Index => 6,
            _ => 2,
        }
    }
}

/// 8.2.6, the MOVE table.
fn move_clocks(source: Ea, destination: Ea, long: bool) -> u16 {
    let fetch = source.fetch(long);
    if source.is_memory() {
        fetch
            + match destination {
                Ea::Register => 2,
                Ea::AbsoluteLong => 5,
                Ea::Index => 5,
                _ => 3,
            }
    } else {
        fetch
            + match destination {
                Ea::Register => 2,
                Ea::PreDecrement | Ea::Displacement => 5,
                Ea::AbsoluteLong => 6,
                // The table gives an immediate word no more than a register.
                Ea::Index if source == Ea::Immediate => 5,
                Ea::Index => 7,
                _ => 4,
            }
    }
}

/// 8.2.12, shifts and rotates.
fn shift_clocks(opcode: u16) -> u16 {
    let ea = Ea::new(opcode & 0x3F);
    let left = opcode & 0x0100 != 0;
    if opcode & 0x00C0 == 0x00C0 {
        return ea.fetch(false)
            + match (opcode >> 9 & 3, left) {
                (0, true) => 6,
                (3, _) => 7,
                _ => 5,
            };
    }
    match (opcode >> 3 & 3, left) {
        (0, true) | (3, _) => 8,
        (0, false) => 6,
        (1, _) if opcode & 0x20 == 0 => 4,
        (1, _) => 6,
        _ => 12,
    }
}

/// 8.2.14, bit fields: `(register, memory)`.
fn bit_field_clocks(opcode: u16) -> u16 {
    let ea = Ea::new(opcode & 0x3F);
    let (register, memory) = match opcode >> 8 & 7 {
        0 => (6, 11),
        1 | 3 => (8, 13),
        5 => (18, 24),
        7 => (10, 14),
        _ => (12, 16),
    };
    if ea == Ea::Register {
        register
    } else {
        memory + ea.calculate_after_word()
    }
}

/// Opcodes `$0xxx`: immediates, bit operations, MOVEP, MOVES, CAS, CHK2.
fn immediate_clocks(opcode: u16, next: u16) -> u16 {
    let ea = Ea::new(opcode & 0x3F);
    let size = opcode >> 6 & 3;
    if opcode & 0x0138 == 0x0108 {
        return match size {
            0 => 12,
            1 => 18,
            2 => 11,
            _ => 17,
        };
    }
    if opcode & 0x0100 != 0 {
        return 4 + ea.fetch(false);
    }
    if opcode & 0x0F00 == 0x0800 {
        return if ea == Ea::Register {
            4
        } else {
            4 + ea.fetch_after_immediate(false)
        };
    }
    if opcode & 0x0F00 == 0x0E00 && size != 3 {
        return ea.calculate_after_word() + if next & 0x0800 != 0 { 5 } else { 7 };
    }
    if size == 3 {
        return match opcode & 0x0FFF {
            0x0CFC | 0x0EFC => 22,
            _ if opcode & 0x0800 != 0 => 12 + ea.calculate_after_word(),
            // CHK2 and CMP2. CALLM and RTM share the size, and run longer.
            _ => 18 + ea.fetch_after_immediate(false),
        };
    }
    if matches!(opcode, 0x003C | 0x007C | 0x023C | 0x027C | 0x0A3C | 0x0A7C) {
        return 12;
    }
    let operation = if ea.is_memory() && opcode & 0x0F00 != 0x0C00 {
        4
    } else {
        2
    };
    operation + ea.fetch_after_immediate(size == 2)
}

/// The operand of a long multiply or divide, fetched after its extension
/// word. The manual's own example gives `DIVS.L #$10000,D3:D4` 6 clocks here.
fn long_operand(ea: Ea) -> u16 {
    if ea == Ea::Immediate {
        6
    } else {
        ea.fetch_after_immediate(false)
    }
}

/// Opcodes `$4xxx`.
fn miscellaneous_clocks(opcode: u16, next: u16) -> u16 {
    let field = opcode & 0x3F;
    let ea = Ea::new(field);
    let mode = field >> 3;
    let long = opcode & 0x00C0 == 0x0080;
    // One operand, read and perhaps written back.
    let single = |address: u16| if ea.is_memory() { 4 + address } else { 2 };
    match opcode {
        0x4E71 => return 2,
        // TRAPV that does not trap.
        0x4E76 => return 4,
        0x4E74 | 0x4E75 => return 10,
        0x4E77 => return 14,
        0x4E7A => return 6,
        0x4E7B => return 12,
        _ => {}
    }
    match opcode & 0xFFF8 {
        0x4840 | 0x4880 | 0x48C0 | 0x49C0 => return 4,
        0x4808 => return 6,
        0x4E50 => return 5,
        0x4E58 => return 6,
        0x4E60 | 0x4E68 => return 2,
        _ => {}
    }
    match opcode & 0xF1C0 {
        0x41C0 => return 2 + ea.calculate(),
        0x4180 => return 8 + ea.fetch(false),
        0x4100 => return 8 + ea.fetch(true),
        _ => {}
    }
    match opcode & 0xFFC0 {
        0x40C0 | 0x42C0 if mode == 0 => 4,
        0x40C0 | 0x42C0 => 5 + ea.calculate(),
        0x44C0 => 4 + ea.fetch(false),
        0x46C0 => 8 + ea.fetch(false),
        0x4800 if mode == 0 => 6,
        0x4800 => 6 + ea.fetch(false),
        0x4840 => 5 + ea.calculate(),
        0x4880 | 0x48C0 => 4 + 3 * next.count_ones() as u16 + ea.calculate_after_word(),
        0x4C80 | 0x4CC0 => 8 + 4 * next.count_ones() as u16 + ea.calculate_after_word(),
        0x4AC0 if opcode == 0x4AFC => 0,
        0x4AC0 if mode == 0 => 4,
        0x4AC0 => 12 + ea.calculate(),
        0x4C00 => 43 + long_operand(ea),
        0x4C40 => {
            let operation = if next & 0x0800 != 0 { 90 } else { 78 };
            operation + long_operand(ea)
        }
        0x4E80 => 5 + ea.jump(),
        0x4EC0 => 4 + ea.jump(),
        _ => match opcode & 0xFF00 {
            0x4200 => single(ea.calculate()),
            0x4000 | 0x4400 | 0x4600 => single(ea.fetch(long)),
            0x4A00 => 2 + ea.fetch(long),
            _ => 0,
        },
    }
}

/// Opcodes `$8xxx` to `$Dxxx`, less the shifts: two-operand arithmetic.
fn arithmetic_clocks(opcode: u16) -> u16 {
    let group = opcode >> 12;
    let ea = Ea::new(opcode & 0x3F);
    let mode = opcode >> 3 & 7;
    let opmode = opcode >> 6 & 7;
    if opmode & 3 == 3 {
        return match (group, opmode) {
            (0x8, 3) => 44 + ea.fetch(false),
            (0x8, _) => 56 + ea.fetch(false),
            (0xC, _) => 27 + ea.fetch(false),
            (0xB, _) => 4 + ea.fetch(opmode == 7),
            _ => 2 + ea.fetch(opmode == 7),
        };
    }
    if opmode >= 4 && mode <= 1 {
        let memory = mode == 1;
        match (group, opmode) {
            // ABCD and SBCD.
            (0x8 | 0xC, 4) => return if memory { 16 } else { 4 },
            // PACK and UNPK.
            (0x8, 5) => return if memory { 13 } else { 6 },
            (0x8, 6) => return if memory { 13 } else { 8 },
            // EXG.
            (0xC, _) => return 2,
            // ADDX and SUBX.
            (0x9 | 0xD, _) => return if memory { 12 } else { 2 },
            // CMPM.
            (0xB, _) if memory => return 9,
            _ => {}
        }
    }
    let to_memory = opmode >= 4 && ea.is_memory();
    2 + 2 * u16::from(to_memory) + ea.fetch(opmode & 3 == 2)
}

/// The least number of clocks the instruction about to execute can take.
pub(crate) fn clocks(cpu: &Cpu68000) -> u16 {
    let (opcode, next) = (cpu.ir, cpu.irc);
    let ea = Ea::new(opcode & 0x3F);
    match opcode >> 12 {
        0x0 => immediate_clocks(opcode, next),
        size @ 1..=3 => {
            let destination = (opcode >> 3 & 0x38) | (opcode >> 9 & 7);
            move_clocks(ea, Ea::new(destination), size == 2)
        }
        0x4 => miscellaneous_clocks(opcode, next),
        0x5 if opcode & 0x00F8 == 0x00C8 => {
            let holds = cpu.check_condition((opcode >> 8 & 15) as u8);
            let expires = cpu.regs.d[usize::from(opcode & 7)] & 0xFFFF == 0;
            if !holds && expires { 10 } else { 6 }
        }
        // Scc, and TRAPcc that does not trap, which shares its encoding.
        0x5 if opcode & 0x00C0 == 0x00C0 => match (ea, opcode & 0x3F) {
            (Ea::Register, _) | (_, 0x3C) => 4,
            (_, 0x3A) => 6,
            (_, 0x3B) => 8,
            _ => 6 + ea.calculate(),
        },
        0x5 if ea.is_memory() => 4 + ea.fetch(false),
        0x5 | 0x7 => 2,
        0x6 if opcode & 0x0F00 == 0x0100 => 7,
        0x6 => {
            let taken = cpu.check_condition((opcode >> 8 & 15) as u8);
            if !taken && !matches!(opcode & 0xFF, 0 | 0xFF) {
                4
            } else {
                6
            }
        }
        0xE if opcode & 0x08C0 == 0x08C0 => bit_field_clocks(opcode),
        0xE => shift_clocks(opcode),
        0x8 | 0x9 | 0xB..=0xD => arithmetic_clocks(opcode),
        _ => 0,
    }
}
