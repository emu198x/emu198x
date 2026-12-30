//! The RAM some cartridges carry beside their ROM, usually kept alive by a
//! battery to hold saved games.
//!
//! The Genesis Software Manual's "Indication of external RAM information"
//! gives the header field that describes it, at `$1B0`:
//!
//! | Offset | Contents |
//! |---|---|
//! | `$1B0` | `RA` |
//! | `$1B2` | `%1x1yz000`: `x` is 1 if it keeps its data without power; `yz` is `10` for even bytes only, `11` for odd bytes only, `00` for words and `01` for anything else, such as a serial EEPROM |
//! | `$1B3` | `%abc00000`: the device, `001` for SRAM and `010` for EEPROM |
//! | `$1B4` | The first address, then the last at `$1B8` |
//!
//! RAM beyond the end of the ROM is always there. RAM at addresses the ROM
//! also covers shares them through the register at `$A130F1`, which Sega's
//! 1993 note on Mega Drive bank switching describes: bit 0 puts the RAM in
//! place of the ROM and bit 1 protects it from writes. A reset clears both.
//!
//! # Not modelled
//!
//! Serial EEPROMs, whose wiring the header does not give, so a cartridge
//! with one has no RAM here. Neither does a cartridge whose header leaves
//! its RAM out or gives addresses outside the cartridge's.

use serde::{Deserialize, Serialize};

/// The header's external RAM field.
const FIELD: std::ops::Range<usize> = 0x1B0..0x1BC;
/// The last address of the cartridge's part of the 68000's map.
const LAST_ADDRESS: u32 = 0x3F_FFFF;
/// Sega cleared most battery RAM to `$FF` at the factory.
const UNWRITTEN: u8 = 0xFF;

/// Which halves of the data bus the RAM is wired to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lanes {
    /// The high byte, at even addresses.
    Even,
    /// The low byte, at odd addresses.
    Odd,
    /// Both.
    Word,
}

/// The part of a [`CartridgeRam`] that changes as it is used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CartridgeRamState {
    bytes: Vec<u8>,
    selected: bool,
    write_protected: bool,
}

/// A cartridge's RAM.
#[derive(Clone, Debug)]
pub struct CartridgeRam {
    /// The even address of the first word it answers.
    start: u32,
    /// The odd address of the last.
    end: u32,
    lanes: Lanes,
    battery: bool,
    /// Whether the ROM answers the same addresses, so `$A130F1` chooses.
    shares_rom_addresses: bool,
    state: CartridgeRamState,
    dirty: bool,
}

impl CartridgeRam {
    /// The RAM `rom`'s header describes, as it is when the console is
    /// switched on for the first time.
    #[must_use]
    pub fn from_header(rom: &[u8]) -> Option<Self> {
        let &[b'R', b'A', kind, _, ref addresses @ ..] = rom.get(FIELD)? else {
            return None;
        };
        let (addresses, _) = addresses.as_chunks::<4>();
        let &[first, last] = addresses else {
            return None;
        };
        let (first, last) = (u32::from_be_bytes(first), u32::from_be_bytes(last));
        if first >= last || last > LAST_ADDRESS {
            return None;
        }
        let lanes = match kind >> 3 & 0b11 {
            0b10 => Lanes::Even,
            0b11 => Lanes::Odd,
            // Some headers say words of a RAM that starts at an odd address.
            0b00 if first & 1 == 1 => Lanes::Odd,
            0b00 => Lanes::Word,
            _ => return None,
        };
        let (start, end) = (first & !1, last | 1);
        let addresses = (end - start + 1) as usize;
        let len = if lanes == Lanes::Word {
            addresses
        } else {
            addresses / 2
        };
        let mut ram = Self {
            start,
            end,
            lanes,
            battery: kind & 0x40 != 0,
            shares_rom_addresses: rom.len() > start as usize,
            state: CartridgeRamState {
                bytes: vec![UNWRITTEN; len],
                selected: false,
                write_protected: false,
            },
            dirty: false,
        };
        ram.reset();
        Some(ram)
    }

    /// The console's reset line: the ROM comes back to any addresses it
    /// shares, and writes are allowed. The contents stay.
    pub fn reset(&mut self) {
        self.state.selected = !self.shares_rom_addresses;
        self.state.write_protected = false;
    }

    /// A write to the register at `$A130F1`. A board whose RAM has its
    /// addresses to itself does not have one.
    pub(crate) fn write_register(&mut self, value: u8) {
        if self.shares_rom_addresses {
            self.state.selected = value & 1 != 0;
            self.state.write_protected = value & 2 != 0;
        }
    }

    /// Whether the RAM, and not the ROM, answers `address`.
    fn answers(&self, address: u32) -> bool {
        self.state.selected && (self.start..=self.end).contains(&address)
    }

    /// Where `address`'s byte is, if the RAM is wired to its half of the bus.
    fn index(&self, address: u32) -> Option<usize> {
        let offset = (address - self.start) as usize;
        match self.lanes {
            Lanes::Word => Some(offset),
            Lanes::Even => (offset & 1 == 0).then_some(offset / 2),
            Lanes::Odd => (offset & 1 == 1).then_some(offset / 2),
        }
    }

    /// The word at `address`, or `None` where the RAM does not answer. A
    /// half of the bus the RAM is not wired to keeps what is on it from
    /// `open_bus`.
    pub(crate) fn read_word(&self, address: u32, open_bus: u16) -> Option<u16> {
        let address = address & !1;
        self.answers(address).then(|| {
            let [high, low] = open_bus.to_be_bytes();
            let byte = |address, floating| {
                self.index(address)
                    .map_or(floating, |index| self.state.bytes[index])
            };
            u16::from_be_bytes([byte(address, high), byte(address + 1, low)])
        })
    }

    /// A write of one byte. One the RAM does not answer, is not wired for or
    /// is protected from is lost.
    pub(crate) fn write(&mut self, address: u32, value: u8) {
        if !self.state.write_protected {
            self.poke(address, value);
        }
    }

    /// Store a byte whatever the write protection says, for a debugger.
    pub(crate) fn poke(&mut self, address: u32, value: u8) {
        if self.answers(address)
            && let Some(index) = self.index(address)
        {
            let byte = &mut self.state.bytes[index];
            self.dirty |= *byte != value;
            *byte = value;
        }
    }

    /// Whether the RAM keeps its data while the console is off.
    #[must_use]
    pub fn battery(&self) -> bool {
        self.battery
    }

    /// The RAM chip's contents.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.state.bytes
    }

    /// Whether the contents have changed since they were last loaded.
    #[must_use]
    pub fn dirty(&self) -> bool {
        self.dirty
    }

    /// Load the contents. False, with nothing done, if `bytes` is not the
    /// size of the chip.
    pub fn load(&mut self, bytes: &[u8]) -> bool {
        if bytes.len() != self.state.bytes.len() {
            return false;
        }
        self.state.bytes.copy_from_slice(bytes);
        self.dirty = false;
        true
    }

    /// What a save state holds.
    #[must_use]
    pub fn state(&self) -> &CartridgeRamState {
        &self.state
    }

    /// Go back to a saved `state`. False, with nothing done, if it is not a
    /// state of this chip.
    pub fn restore(&mut self, state: CartridgeRamState) -> bool {
        if state.bytes.len() != self.state.bytes.len() {
            return false;
        }
        self.dirty |= state.bytes != self.state.bytes;
        self.state = state;
        true
    }
}
