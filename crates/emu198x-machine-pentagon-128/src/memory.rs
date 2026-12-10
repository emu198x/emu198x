use emu198x_common_sinclair_zx_spectrum::memory::{Bank16K, MemoryBus};
use emu198x_common_sinclair_zx_spectrum::snapshot::Paged128kMemory;
use std::path::Path;

/// Pentagon 128 memory: 2 × 16K ROM + 8 × 16K RAM banks + TR-DOS ROM.
///
/// Same paging as the Sinclair 128K via port $7FFD. The critical
/// difference: **no contention**. The Pentagon ULA never competes
/// with the CPU for the memory bus.
///
/// The TR-DOS ROM lives in a separate slot and is paged in by the
/// Beta disk interface (not by $7FFD), so it can replace either of
/// the two normal ROMs transparently.
/// Banks live behind `Vec<Bank16K>` so that `serde`'s deserializer
/// processes one 16 KB chunk at a time into heap memory rather than
/// materialising the whole 176 KB of inline arrays on the caller's
/// stack.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct MemoryPentagon {
    rom: Vec<Bank16K>,
    trdos_rom: Bank16K,
    ram: Vec<Bank16K>,
    paging: u8,
    locked: bool,
}

impl MemoryPentagon {
    pub fn new() -> Self {
        Self {
            rom: vec![Bank16K::zeroed(); 2],
            trdos_rom: Bank16K::zeroed(),
            ram: vec![Bank16K::zeroed(); 8],
            paging: 0,
            locked: false,
        }
    }

    pub fn load_roms(&mut self, rom0: &[u8], rom1: &[u8]) {
        let len0 = rom0.len().min(16384);
        self.rom[0][..len0].copy_from_slice(&rom0[..len0]);
        let len1 = rom1.len().min(16384);
        self.rom[1][..len1].copy_from_slice(&rom1[..len1]);
    }

    pub fn load_rom0(&mut self, path: &Path) -> std::io::Result<()> {
        let data = std::fs::read(path)?;
        if data.len() != 16384 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("ROM should be 16384 bytes, got {}", data.len()),
            ));
        }
        self.rom[0].copy_from_slice(&data);
        Ok(())
    }

    pub fn load_rom1(&mut self, path: &Path) -> std::io::Result<()> {
        let data = std::fs::read(path)?;
        if data.len() != 16384 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("ROM should be 16384 bytes, got {}", data.len()),
            ));
        }
        self.rom[1].copy_from_slice(&data);
        Ok(())
    }

    pub fn load_trdos_rom(&mut self, path: &Path) -> std::io::Result<()> {
        let data = std::fs::read(path)?;
        let rom = data.as_slice().try_into().map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("TR-DOS ROM should be 16384 bytes, got {}", data.len()),
            )
        })?;
        self.set_trdos_rom(rom);
        Ok(())
    }

    /// Install an already validated TR-DOS ROM.
    pub fn set_trdos_rom(&mut self, rom: &[u8; 16384]) {
        self.trdos_rom.copy_from_slice(rom);
    }

    /// Whether the otherwise empty TR-DOS ROM bank has been populated.
    pub fn has_trdos_rom(&self) -> bool {
        self.trdos_rom.iter().any(|byte| *byte != 0)
    }

    /// Keep a host-supplied TR-DOS ROM when an older snapshot has an empty bank.
    pub fn retain_trdos_rom_from(&mut self, live: &Self) {
        if !self.has_trdos_rom() {
            self.trdos_rom = live.trdos_rom.clone();
        }
    }

    /// Read from the TR-DOS ROM — used when Beta disk is paged in.
    pub fn read_trdos_rom(&self, addr: u16) -> u8 {
        self.trdos_rom[addr as usize & 0x3FFF]
    }

    pub fn write_7ffd(&mut self, val: u8) {
        if self.locked {
            return;
        }
        self.paging = val;
        if val & 0x20 != 0 {
            self.locked = true;
        }
    }

    pub fn current_bank(&self) -> u8 {
        self.paging & 0x07
    }

    pub fn current_rom(&self) -> u8 {
        (self.paging >> 4) & 0x01
    }

    pub fn screen_bank(&self) -> u8 {
        if self.paging & 0x08 != 0 { 7 } else { 5 }
    }

    /// Reads one byte from a specific ROM bank, ignoring the current
    /// `$7FFD` paging. Used by the runtime's screen-text decoder to
    /// reach the standard glyph table at `$3D00` of ROM 1
    /// (48 BASIC) regardless of which ROM is currently mapped at
    /// `$0000-$3FFF`. Returns `0` for out-of-range bank indices.
    #[must_use]
    pub fn read_rom_byte(&self, bank: usize, addr: u16) -> u8 {
        self.rom
            .get(bank)
            .and_then(|rom| rom.get(addr as usize))
            .copied()
            .unwrap_or(0)
    }
}

impl Default for MemoryPentagon {
    fn default() -> Self {
        Self::new()
    }
}

impl Paged128kMemory for MemoryPentagon {
    fn write_7ffd(&mut self, val: u8) {
        MemoryPentagon::write_7ffd(self, val)
    }
}

impl MemoryBus for MemoryPentagon {
    #[inline]
    fn read(&self, addr: u16) -> u8 {
        match addr {
            0x0000..=0x3FFF => self.rom[self.current_rom() as usize][addr as usize],
            0x4000..=0x7FFF => self.ram[5][(addr - 0x4000) as usize],
            0x8000..=0xBFFF => self.ram[2][(addr - 0x8000) as usize],
            0xC000..=0xFFFF => self.ram[self.current_bank() as usize][(addr - 0xC000) as usize],
        }
    }

    #[inline]
    fn write(&mut self, addr: u16, val: u8) {
        match addr {
            0x0000..=0x3FFF => {} // ROM
            0x4000..=0x7FFF => self.ram[5][(addr - 0x4000) as usize] = val,
            0x8000..=0xBFFF => self.ram[2][(addr - 0x8000) as usize] = val,
            0xC000..=0xFFFF => {
                let bank = self.current_bank() as usize;
                self.ram[bank][(addr - 0xC000) as usize] = val;
            }
        }
    }

    #[inline]
    fn is_contended(&self, _addr: u16) -> bool {
        false // Pentagon has no contention
    }

    #[inline]
    fn read_screen(&self, addr: u16) -> u8 {
        let bank = self.screen_bank() as usize;
        self.ram[bank][(addr & 0x3FFF) as usize]
    }
}
