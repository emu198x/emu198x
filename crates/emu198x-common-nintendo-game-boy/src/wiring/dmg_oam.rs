//! DMG OAM row corruption during CPU accesses.
//!
//! Blargg's OAM suite exercises the address range, scan window and
//! instruction patterns. The DMG read patterns depend on the scanned row.
//! See the umbrella reference's `2026-blargg-oam-interrupt-observations.md`.

use super::GameBoyState;

impl GameBoyState {
    pub(super) fn apply_dmg_oam_cpu_signals(&mut self) -> bool {
        if !self.dmg_oam_corruption || self.oam_dma_active() {
            return false;
        }
        let in_oam = |address| (0xfe00..=0xfeff).contains(&address);
        let memory_access = self.cpu.mreq && in_oam(self.cpu.addr);
        let idu = self.cpu.idu_addr.is_some_and(in_oam);
        if !memory_access && !idu {
            return false;
        }
        let Some(row) = self.ppu.dmg_oam_cpu_row() else {
            return false;
        };
        if memory_access && self.cpu.rd {
            self.corrupt_oam_read(row);
        } else if idu || self.cpu.wr {
            self.corrupt_oam_write(row);
        }
        memory_access
    }

    fn oam_word(&self, offset: usize) -> u16 {
        u16::from_le_bytes([self.oam[offset], self.oam[offset + 1]])
    }

    fn set_oam_word(&mut self, offset: usize, value: u16) {
        self.oam[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn corrupt_oam_write(&mut self, row: usize) {
        let current = self.oam_word(row);
        let prev_first = self.oam_word(row - 8);
        let prev_third = self.oam_word(row - 4);
        self.set_oam_word(
            row,
            ((current ^ prev_third) & (prev_first ^ prev_third)) ^ prev_third,
        );
        self.oam.copy_within(row - 6..row, row + 2);
    }

    fn corrupt_oam_read(&mut self, row: usize) {
        let current = self.oam_word(row);
        let prev_first = self.oam_word(row - 8);
        let prev_third = self.oam_word(row - 4);

        match row & 0x18 {
            0x10 => {
                let older = self.oam_word(row - 16);
                let result =
                    (prev_first & (older | current | prev_third)) | (older & current & prev_third);
                self.set_oam_word(row - 8, result);
                self.oam.copy_within(row - 8..row, row - 16);
            }
            0 => {
                let older = self.oam_word(row - 16);
                let oldest = self.oam_word(row - 32);
                let result = match row {
                    0x20 => {
                        (prev_first & (current | prev_third | older | oldest))
                            | (current & prev_third & older & oldest)
                    }
                    0x40 => {
                        let prev_second = self.oam_word(row - 6);
                        let older_second = self.oam_word(row - 14);
                        (prev_first
                            & (oldest
                                | older
                                | (!prev_second & older_second)
                                | prev_third
                                | current))
                            | (prev_third & older & oldest)
                    }
                    0x60 => {
                        (prev_first & (current | prev_third | older | oldest))
                            | (prev_third & older & oldest)
                    }
                    _ => prev_first | (current & prev_third & older & oldest),
                };
                self.set_oam_word(row - 8, result);
                self.oam.copy_within(row - 8..row, row - 16);
                self.oam.copy_within(row - 8..row, row - 32);
            }
            _ => self.set_oam_word(row - 8, prev_first | (current & prev_third)),
        }
        self.oam.copy_within(row - 8..row, row);
        if row == 0x80 {
            self.oam.copy_within(row..row + 8, 0);
        }
    }
}
