//! A battery-backed RAM card for the PCMCIA slot.
//!
//! The card is a run of RAM in common memory, and a description of it in
//! attribute memory for `card.resource` to find. The description is a device
//! tuple and an end tuple, the least that Commodore's `card.resource` autodocs
//! ask for (*Amiga NDK 3.9*, 1999: `CopyTuple` and `DeviceTuple`).

use emu198x_commodore_gayle::{PCMCIA_OPEN_BUS, PcmciaCard, PcmciaCardStatus, PcmciaSpace};

/// The smallest card, 64 KiB.
pub const RAM_CARD_MIN_BYTES: usize = 64 * 1024;
/// The largest card: the 4 MiB that the slot can address.
pub const RAM_CARD_MAX_BYTES: usize = 4 * 1024 * 1024;

/// Device tuple code.
const CISTPL_DEVICE: u8 = 0x01;
/// The tuple that ends the description.
const CISTPL_END: u8 = 0xFF;
/// Static RAM, 100 ns, with a write-protect switch that covers all of it.
const SRAM_100_NS: u8 = 0x64;

/// A RAM card and its contents.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RamCard {
    bytes: Vec<u8>,
    writable: bool,
}

/// A size that no card here has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidRamCardSize;

impl std::fmt::Display for InvalidRamCardSize {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a memory card is 64 KiB, 128 KiB, 256 KiB, 512 KiB, 1 MiB, 2 MiB or 4 MiB")
    }
}

impl std::error::Error for InvalidRamCardSize {}

impl RamCard {
    /// A card holding `bytes`. `writable` is its write-protect switch.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidRamCardSize`] unless the size is a power of two from
    /// 64 KiB to 4 MiB.
    pub fn new(bytes: Vec<u8>, writable: bool) -> Result<Self, InvalidRamCardSize> {
        let card = Self { bytes, writable };
        if card.is_valid() {
            Ok(card)
        } else {
            Err(InvalidRamCardSize)
        }
    }

    /// Whether a card decoded from a save has a size that exists.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.bytes.len().is_power_of_two()
            && (RAM_CARD_MIN_BYTES..=RAM_CARD_MAX_BYTES).contains(&self.bytes.len())
    }

    /// What the card holds now.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The description, one byte to each even address.
    fn description(&self) -> [u8; 6] {
        [
            CISTPL_DEVICE,
            3, // bytes to the next tuple
            SRAM_100_NS,
            self.size_code(),
            0xFF, // ends the device list
            CISTPL_END,
        ]
    }

    /// The size as a count of units, less one, over a unit code. The units
    /// go up in fours: 512 bytes, 2 KiB, 8 KiB and so on to 2 MiB.
    fn size_code(&self) -> u8 {
        let mut unit = 0;
        let mut count = self.bytes.len() / 512;
        while count > 32 {
            count /= 4;
            unit += 1;
        }
        (count as u8 - 1) << 3 | unit
    }
}

impl PcmciaCard for RamCard {
    /// The battery is good, and a RAM card is always ready.
    fn status(&self) -> PcmciaCardStatus {
        PcmciaCardStatus {
            card_detected: true,
            battery_voltage_detect_1: true,
            battery_voltage_detect_2: true,
            writable: self.writable,
            // Pin 16 is READY on a memory card. Gayle's Card Status bit for it
            // reads 1 when the pin is low, which means busy.
            irq_pending: false,
            common_memory_size_bytes: Some(self.bytes.len() as u64),
            attribute_memory_size_bytes: Some(self.description().len() as u64 * 2),
            io_space_size_bytes: None,
        }
    }

    /// Past the end of the RAM or the description, nothing answers. A real
    /// card may repeat its RAM there instead: I have no evidence either way.
    fn read_byte(&self, space: PcmciaSpace, offset: u32) -> u8 {
        let offset = offset as usize;
        match space {
            PcmciaSpace::CommonMemory => self.bytes.get(offset).copied(),
            PcmciaSpace::AttributeMemory if offset.is_multiple_of(2) => {
                self.description().get(offset / 2).copied()
            }
            PcmciaSpace::AttributeMemory | PcmciaSpace::Io => None,
        }
        .unwrap_or(PCMCIA_OPEN_BUS)
    }

    fn write_byte(&mut self, space: PcmciaSpace, offset: u32, val: u8) {
        if space == PcmciaSpace::CommonMemory
            && self.writable
            && let Some(byte) = self.bytes.get_mut(offset as usize)
        {
            *byte = val;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_size_describes_itself() {
        for (kib, code) in [
            (64, 0xF9),
            (128, 0x7A),
            (256, 0xFA),
            (512, 0x7B),
            (1024, 0xFB),
            (2048, 0x7C),
            (4096, 0xFC),
        ] {
            let card = RamCard::new(vec![0; kib * 1024], true).expect("a real size");
            let size = card.read_byte(PcmciaSpace::AttributeMemory, 6);
            assert_eq!(size, code, "{kib} KiB");
            let unit = 512 << (2 * (size & 7));
            assert_eq!((usize::from(size >> 3) + 1) * unit, kib * 1024);
        }
    }

    #[test]
    fn other_sizes_are_refused() {
        for size in [0, 1, 32 * 1024, 100_000, 8 * 1024 * 1024] {
            assert!(RamCard::new(vec![0; size], true).is_err(), "{size} bytes");
        }
    }

    #[test]
    fn a_protected_card_ignores_writes() {
        for (writable, expected) in [(true, 0x55), (false, 0)] {
            let mut card = RamCard::new(vec![0; 65_536], writable).expect("a real size");
            card.write_byte(PcmciaSpace::CommonMemory, 7, 0x55);
            card.write_byte(PcmciaSpace::AttributeMemory, 0, 0x55);
            assert_eq!(card.read_byte(PcmciaSpace::CommonMemory, 7), expected);
            assert_eq!(card.read_byte(PcmciaSpace::AttributeMemory, 0), 1);
            assert_eq!(card.status().writable, writable);
        }
    }

    #[test]
    fn nothing_answers_outside_the_card() {
        let card = RamCard::new(vec![0; 65_536], true).expect("a real size");
        for (space, offset) in [
            (PcmciaSpace::CommonMemory, 65_536),
            (PcmciaSpace::AttributeMemory, 1),
            (PcmciaSpace::AttributeMemory, 12),
            (PcmciaSpace::Io, 0),
        ] {
            assert_eq!(card.read_byte(space, offset), 0xFF);
        }
    }
}
