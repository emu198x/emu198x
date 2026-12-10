//! Nintendo PxROM and FxROM boards (mappers 9 and 10).
//!
//! https://www.nesdev.org/wiki/MMC2 and https://www.nesdev.org/wiki/MMC4
//! describe the latch ranges. Mesen2 defers a new bank until after the
//! triggering fetch, which still reads the previous bank.
use serde::{Deserialize, Serialize};

use crate::mapper::{Mapper, Mirroring, PpuCartridge};
use crate::snapshot::MapperSnapshot;

const CHR_BANK_SIZE: usize = 0x1000;
const PRG_RAM_SIZE: usize = 0x2000;

/// The shared MMC2 and MMC4 register layout, with board-specific banking.
#[derive(Clone, Serialize, Deserialize)]
pub struct Mmc2Mmc4 {
    prg_rom: Vec<u8>,
    chr_rom: Vec<u8>,
    prg_ram: Vec<u8>,
    mmc4: bool,
    mirroring: Mirroring,
    prg_bank: u8,
    chr_banks: [[u8; 2]; 2],
    latch_fe: [bool; 2],
}

impl Mmc2Mmc4 {
    pub(crate) fn new(
        prg_rom: Vec<u8>,
        chr_rom: Vec<u8>,
        mirroring: Mirroring,
        mmc4: bool,
    ) -> Result<Self, String> {
        let max_prg = if mmc4 { 256 } else { 128 } * 1024;
        if !(0x8000..=max_prg).contains(&prg_rom.len())
            || !prg_rom.len().is_power_of_two()
            || !(0x2000..=0x20000).contains(&chr_rom.len())
            || !chr_rom.len().is_power_of_two()
        {
            let mapper = if mmc4 { "MMC4" } else { "MMC2" };
            return Err(format!(
                "unsupported {mapper} ROM layout: {} PRG bytes and {} CHR bytes; standard boards require banked PRG and CHR ROM",
                prg_rom.len(),
                chr_rom.len()
            ));
        }

        Ok(Self {
            prg_rom,
            chr_rom,
            prg_ram: if mmc4 {
                vec![0; PRG_RAM_SIZE]
            } else {
                Vec::new()
            },
            mmc4,
            mirroring,
            prg_bank: 0,
            chr_banks: [[0; 2]; 2],
            latch_fe: [true; 2],
        })
    }
}

impl PpuCartridge for Mmc2Mmc4 {
    fn chr_read(&mut self, addr: u16) -> u8 {
        let addr = addr & 0x1fff;
        let half = usize::from(addr >> 12);
        let bank = usize::from(self.chr_banks[half][usize::from(self.latch_fe[half])]);
        let index = bank * CHR_BANK_SIZE + (usize::from(addr) & (CHR_BANK_SIZE - 1));
        let byte = self.chr_rom[index % self.chr_rom.len()];

        match addr {
            0x0fd8 | 0x1fd8..=0x1fdf => self.latch_fe[half] = false,
            0x0fe8 | 0x1fe8..=0x1fef => self.latch_fe[half] = true,
            0x0fd9..=0x0fdf if self.mmc4 => self.latch_fe[half] = false,
            0x0fe9..=0x0fef if self.mmc4 => self.latch_fe[half] = true,
            _ => {}
        }
        byte
    }

    fn chr_write(&mut self, _addr: u16, _value: u8) {}

    fn mirroring(&self) -> Mirroring {
        self.mirroring
    }
}

impl Mapper for Mmc2Mmc4 {
    fn cpu_read(&self, addr: u16) -> u8 {
        let addr = usize::from(addr);
        let switch_end = if self.mmc4 { 0xc000 } else { 0xa000 };
        match addr {
            0x6000..=0x7fff if self.mmc4 => self.prg_ram[addr - 0x6000],
            0x8000..=0xffff if addr < switch_end => {
                let index = usize::from(self.prg_bank) * (switch_end - 0x8000) + addr - 0x8000;
                self.prg_rom[index % self.prg_rom.len()]
            }
            0x8000..=0xffff => self.prg_rom[self.prg_rom.len() - (0x10000 - addr)],
            _ => 0,
        }
    }

    fn cpu_write(&mut self, addr: u16, value: u8) {
        match addr >> 12 {
            0x6 | 0x7 if self.mmc4 => self.prg_ram[usize::from(addr - 0x6000)] = value,
            0xa => self.prg_bank = value & 0x0f,
            0xb => self.chr_banks[0][0] = value & 0x1f,
            0xc => self.chr_banks[0][1] = value & 0x1f,
            0xd => self.chr_banks[1][0] = value & 0x1f,
            0xe => self.chr_banks[1][1] = value & 0x1f,
            0xf => {
                self.mirroring = if value & 1 == 0 {
                    Mirroring::Vertical
                } else {
                    Mirroring::Horizontal
                };
            }
            _ => {}
        }
    }

    fn snapshot(&self) -> MapperSnapshot {
        if self.mmc4 {
            MapperSnapshot::Mmc4(self.clone())
        } else {
            MapperSnapshot::Mmc2(self.clone())
        }
    }

    fn save_ram(&self) -> &[u8] {
        &self.prg_ram
    }

    fn restore_save_ram(&mut self, bytes: &[u8]) {
        let len = self.prg_ram.len().min(bytes.len());
        self.prg_ram[..len].copy_from_slice(&bytes[..len]);
    }
}
