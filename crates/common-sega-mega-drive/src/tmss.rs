//! TMSS, the licence check of the later consoles.
//!
//! From the 1991 boards on, a chip between the 68000 and the cartridge keeps
//! the VDP locked until a program writes `SEGA` to `$A14000`. Sega told
//! developers to do that whenever the version register's low nibble is not
//! zero, and games from before then do not, so they do not run.
//!
//! | Address | Contents |
//! |---|---|
//! | `$A14000`, `$A14002` | The key, `SE` then `GA`, written and read a word at a time |
//! | `$A14101` | Bit 0: 1 puts the cartridge on the bus, 0 the boot ROM |
//!
//! At power-on the chip's 2 KB boot ROM is on the bus in place of the
//! cartridge. It looks for `SEGA` in the cartridge's header, shows the licence
//! message, and starts the cartridge.
//!
//! The lock is not a closed door but a trap: the end of any bus cycle to the
//! VDP's addresses while the key is wrong pulls the 68000's RESET and HALT,
//! which then hold until the console is switched off. The reset button
//! neither frees it, nor clears the key, nor brings back the boot ROM. The
//! chip has a strap for a console sold in Japan, which never locks.
//!
//! What the chip does is read from the gate-level description of it in
//! Nuked-MD-FPGA, and was checked by running programs on a simulation of that
//! board. The key and the nibble to test are in the Genesis Software Manual
//! (Sega, 1989, with the addendum on U.S. security software).
//!
//! # Without a boot ROM
//!
//! The ROM is Sega's, so it is the player's to supply. Without it the console
//! starts with the cartridge on the bus and the VDP locked, as the ROM leaves
//! a console whose cartridge does not unlock it.

use serde::{Deserialize, Serialize};

/// The boot ROM's length in bytes.
pub const BOOT_ROM_LEN: usize = 0x800;

const KEY: [u16; 2] = [0x5345, 0x4741]; // "SEGA"

/// The licence-check chip.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tmss {
    boot_rom: Option<Vec<u8>>,
    key: [u16; 2],
    /// Whether the cartridge is on the bus rather than the boot ROM.
    cartridge: bool,
    /// Whether the chip is holding the 68000 in reset.
    tripped: bool,
}

impl Tmss {
    /// The chip at power-on without its boot ROM, so with the cartridge on
    /// the bus.
    #[must_use]
    pub fn without_boot_rom() -> Self {
        Self {
            boot_rom: None,
            key: [0; 2],
            cartridge: true,
            tripped: false,
        }
    }

    /// The chip at power-on, with the boot ROM the player has supplied.
    ///
    /// # Errors
    ///
    /// Returns a message if the ROM is not [`BOOT_ROM_LEN`] bytes long.
    pub fn with_boot_rom(boot_rom: Vec<u8>) -> Result<Self, String> {
        if boot_rom.len() != BOOT_ROM_LEN {
            return Err(format!(
                "a TMSS boot ROM is {BOOT_ROM_LEN} bytes, not {}",
                boot_rom.len()
            ));
        }
        Ok(Self {
            boot_rom: Some(boot_rom),
            cartridge: false,
            ..Self::without_boot_rom()
        })
    }

    /// The boot ROM, if the player has supplied one.
    #[must_use]
    pub fn boot_rom(&self) -> Option<&[u8]> {
        self.boot_rom.as_deref()
    }

    /// Whether the chip has stopped the console.
    #[must_use]
    pub fn tripped(&self) -> bool {
        self.tripped
    }

    /// Whether a chip read from a save could be a real one.
    pub(crate) fn is_valid(&self) -> bool {
        let fits = |rom: &Vec<u8>| rom.len() == BOOT_ROM_LEN;
        self.boot_rom.as_ref().is_none_or(fits) && (self.cartridge || self.boot_rom.is_some())
    }

    /// The word at `address` in the cartridge's space, if the boot ROM is on
    /// the bus in its place. It repeats through the whole space.
    pub(crate) fn boot_word(&self, address: u32) -> Option<u16> {
        let rom = self.boot_rom.as_ref().filter(|_| !self.cartridge)?;
        let at = address as usize & (BOOT_ROM_LEN - 2);
        Some(u16::from_be_bytes([rom[at], rom[at + 1]]))
    }

    /// The key's word at `$A14000` or `$A14002`.
    pub(crate) fn key_word(&self, address: u32) -> u16 {
        self.key[usize::from(address & 2 != 0)]
    }

    pub(crate) fn write_key(&mut self, address: u32, value: u16) {
        self.key[usize::from(address & 2 != 0)] = value;
    }

    /// A write to `$A14101`.
    pub(crate) fn select(&mut self, value: u8) {
        self.cartridge = value & 1 != 0 || self.boot_rom.is_none();
    }

    /// The end of a bus cycle to the VDP's addresses, on a console sold
    /// overseas. Returns whether the chip stops the console for it.
    pub(crate) fn vdp_cycle(&mut self) -> bool {
        self.tripped |= self.key != KEY;
        self.tripped
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MegaDriveBoard, MegaDriveCore, MegaDriveState, Region};

    struct Fitted;
    impl MegaDriveBoard for Fitted {
        const REGION: Region = Region::Americas;
        const MACHINE_ID: &'static str = "test";
        const TMSS: bool = true;
    }

    /// A damaged save is refused, rather than read past its boot ROM.
    #[test]
    fn a_chip_with_a_short_boot_rom_does_not_restore() {
        let restores = |tmss: Option<Tmss>| {
            let mut state = MegaDriveState::new(vec![0; 0x200], Region::Americas);
            state.tmss = tmss;
            MegaDriveCore::<Fitted>::from_state(state).is_ok()
        };
        let whole = Tmss::with_boot_rom(vec![0; BOOT_ROM_LEN]).expect("size");
        let mut short = whole.clone();
        short.boot_rom = Some(vec![0; 16]);
        assert!(restores(Some(whole)));
        assert!(restores(Some(Tmss::without_boot_rom())));
        assert!(!restores(Some(short)));
        assert!(!restores(None));
    }
}
