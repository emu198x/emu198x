//! Which opcode words the 68000 rejects.
//!
//! The rules follow the addressing-mode tables of the MC68000 User's Manual.
//! They reject exactly the words that fx68k, Jorge Cwik's core built from the
//! 68000's own microcode, answers with the illegal-instruction exception.
//! Programs rely on it: the loader of European Demos (Overlanders, Atari ST,
//! 1991) uses `$19F3` to reach its illegal-instruction handler.

/// An effective address field.
#[derive(Clone, Copy)]
struct Ea {
    mode: u16,
    reg: u16,
}

impl Ea {
    /// Any mode the 68000 has.
    const fn any(self) -> bool {
        self.mode < 7 || self.reg <= 4
    }

    /// Any mode but an address register.
    const fn data(self) -> bool {
        self.any() && self.mode != 1
    }

    const fn immediate(self) -> bool {
        self.mode == 7 && self.reg == 4
    }

    /// Memory that can be written: no registers, PC-relative or immediate.
    const fn memory_alterable(self) -> bool {
        self.mode >= 2 && (self.mode < 7 || self.reg <= 1)
    }

    const fn data_alterable(self) -> bool {
        self.mode == 0 || self.memory_alterable()
    }

    const fn alterable(self) -> bool {
        self.mode == 1 || self.data_alterable()
    }

    /// Memory without a change of register, as `LEA` and `JMP` need.
    const fn control(self) -> bool {
        matches!(self.mode, 2 | 5 | 6) || self.mode == 7 && self.reg <= 3
    }
}

/// True if the 68000 takes the illegal-instruction exception for `opcode`.
/// Lines A and F have exceptions of their own and are not illegal here.
pub(crate) const fn is_illegal_on_68000(opcode: u16) -> bool {
    let ea = Ea {
        mode: opcode >> 3 & 7,
        reg: opcode & 7,
    };
    // Bits 11-9 are a register or an operation, bits 8-6 an operation mode.
    let high = opcode >> 9 & 7;
    let opmode = opcode >> 6 & 7;
    let legal = match opcode >> 12 {
        0x0 => immediate_or_bit(high, opmode, ea),
        0x1 => {
            let destination = Ea {
                mode: opmode,
                reg: high,
            };
            ea.data() && destination.data_alterable()
        }
        0x2 | 0x3 => {
            let destination = Ea {
                mode: opmode,
                reg: high,
            };
            ea.any() && destination.alterable()
        }
        0x4 => miscellaneous(opcode, high, opmode, ea),
        0x5 => match opmode {
            // Scc and DBcc.
            3 | 7 => ea.alterable(),
            0 | 4 => ea.data_alterable(),
            _ => ea.alterable(),
        },
        0x7 => opmode < 4,
        // OR, DIVU, DIVS and SBCD.
        0x8 => match opmode {
            4 => ea.mode < 2 || ea.memory_alterable(),
            5 | 6 => ea.memory_alterable(),
            _ => ea.data(),
        },
        // SUB and ADD, with their address and extend forms.
        0x9 | 0xD => match opmode {
            0 => ea.data(),
            4..=6 => ea.mode < 2 || ea.memory_alterable(),
            _ => ea.any(),
        },
        // CMP, CMPA, CMPM and EOR.
        0xB => match opmode {
            0 => ea.data(),
            4..=6 => ea.alterable(),
            _ => ea.any(),
        },
        // AND, MULU, MULS, ABCD and EXG.
        0xC => match opmode {
            4 | 5 => ea.mode < 2 || ea.memory_alterable(),
            6 => ea.mode == 1 || ea.memory_alterable(),
            _ => ea.data(),
        },
        // Shifts of memory leave bit 11 clear.
        0xE => opmode & 3 != 3 || high < 4 && ea.memory_alterable(),
        _ => true,
    };
    !legal
}

/// Line 0: immediate arithmetic, bit operations and `MOVEP`.
const fn immediate_or_bit(high: u16, opmode: u16, ea: Ea) -> bool {
    if opmode >= 4 {
        // MOVEP, or a bit operation with the number in a register.
        return ea.mode == 1
            || if opmode == 4 {
                ea.data()
            } else {
                ea.data_alterable()
            };
    }
    match high {
        4 if opmode == 0 => ea.data() && !ea.immediate(),
        4 => ea.data_alterable(),
        7 => false,
        _ if opmode == 3 => false,
        // ORI, ANDI and EORI also reach CCR and SR.
        0 | 1 | 5 => ea.data_alterable() || ea.immediate() && opmode < 2,
        _ => ea.data_alterable(),
    }
}

/// Line 4: the single-operand and control instructions.
const fn miscellaneous(opcode: u16, high: u16, opmode: u16, ea: Ea) -> bool {
    match (high, opmode) {
        (_, 4 | 5) => false,
        // CHK and LEA.
        (_, 6) => ea.data(),
        (_, 7) => ea.control(),
        // MOVE from CCR came with the 68010.
        (1, 3) => false,
        // MOVE to CCR and SR.
        (2 | 3, 3) => ea.data(),
        // SWAP and PEA. BKPT came with the 68010.
        (4, 1) => ea.mode == 0 || ea.control(),
        // EXT, and MOVEM to memory.
        (4, 2 | 3) => ea.mode == 0 || ea.memory_alterable() && ea.mode != 3,
        (6, 0 | 1) => false,
        // MOVEM from memory.
        (6, _) => ea.control() || ea.mode == 3,
        (7, 0) => false,
        // TRAP, LINK, UNLK, MOVE USP, and RESET to RTR but for RTD.
        (7, 1) => opcode < 0x4E78 && opcode != 0x4E74,
        // JSR and JMP.
        (7, _) => ea.control(),
        _ => ea.data_alterable(),
    }
}
