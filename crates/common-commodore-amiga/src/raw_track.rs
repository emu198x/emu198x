//! A raw track passing under the head, one cell at a time.
//!
//! A track encoded from sectors is a whole number of words, and every sync mark
//! in it starts on a word, so the machines feed Paula a word at a time. A raw
//! track promises neither. Its length is any number of cells, and a sync mark
//! can start at any of them. Here each cell goes into Paula's shift register as
//! it arrives, and a word leaves when 16 have, or when the register matches
//! DSKSYNC and WORDSYNC is on.
//!
//! The *Amiga Hardware Reference Manual* (3rd edition, chapter 8) gives the
//! rules: with WORDSYNC on, "DMA will start with the following word and will
//! resync every time the word match is found", and the DSKSYN interrupt "is
//! independent of the WORDSYNC enable". WinUAE (`disk.cpp`) shows the detail:
//! the comparator looks at every cell, a match restarts the count of 16, the
//! interrupt comes on the first cell of a match, and MSBSYNC turns the
//! comparator off.
//!
//! The disk makes one turn between index pulses, 200 ms, whatever is written on
//! it. So a raw track's cells are spread evenly over that turn, and a longer
//! track passes them faster. WinUAE scales its cell time by the track length in
//! the same way (`get_floppy_speed_from_image`).
//!
//! Three things are simpler than the hardware. The cells arrive at the spacing
//! of the track even with ADKCON's FAST bit clear, where Paula would sample them
//! at half the rate. MSBSYNC, the Apple GCR sync, does not frame words. And
//! DSKBYTR shows WORDEQUAL only for a match that ends a word.

use emu198x_commodore_paula_8364::{IntSource, Paula8364, bits};
use emu198x_peripheral_commodore_amiga_floppy::{AmigaFloppyDrive, index_pulse_ticks};

use crate::board::{CIA_E_CLOCK_DIVISOR, TICKS_PER_CCK};

const CCKS_PER_E_CLOCK: u64 = CIA_E_CLOCK_DIVISOR / TICKS_PER_CCK;

/// How far the cell count may stray from the drive's own angle, in cells. The
/// drive counts whole E clocks, up to about one cell each. Anything beyond that
/// means the head moved, or the disk stopped or was not selected.
const MAX_SLIP: u32 = 4;

/// The next cell to arrive, and how many cells of the current word have.
///
/// A machine keeps this in the cursor that counts words on an ordinary track,
/// so a save needs no new field for it.
#[derive(Clone, Copy)]
struct Head {
    cell: u32,
    framed: u32,
}

impl Head {
    fn from_cursor(cursor: usize) -> Self {
        Self {
            cell: u32::try_from(cursor >> 4).unwrap_or(u32::MAX),
            framed: (cursor & 15) as u32,
        }
    }

    fn cursor(self) -> usize {
        ((self.cell as usize) << 4) | self.framed as usize
    }

    /// Go to the cell at `angle`, unless the count already agrees with it. The
    /// cell being shifted in has just passed, so the angle is one further on.
    fn follow(&mut self, angle: u32, cells: u32) {
        let slip = (self.cell % cells + 1).abs_diff(angle);
        if self.cell >= cells || slip.min(cells.saturating_sub(slip)) > MAX_SLIP {
            self.cell = angle;
        }
    }

    /// Shift this cell into Paula.
    fn shift(&mut self, track: &[u8], cells: u32, paula: &mut Paula8364) {
        let register = register_at(track, self.cell, cells);
        self.framed += 1;

        let comparing = paula.adkcon() & bits::ADKCON_MSBSYNC == 0;
        let matched = comparing && register == paula.dsksync();
        let writing = paula.dsklen() & bits::DSKLEN_WRITE != 0;
        if matched && !writing {
            let before = (self.cell + cells - 1) % cells;
            if register_at(track, before, cells) != paula.dsksync() {
                paula.raise(IntSource::DskSyn);
            }
        }

        let resync = matched && paula.adkcon() & bits::ADKCON_WORDSYNC != 0;
        if self.framed == 16 {
            paula.receive_disk_read_word(register);
            self.framed = 0;
        } else if resync {
            // A match part-way through a word starts a waiting transfer. One
            // that is already running drops the part word, and stores nothing
            // until 16 more cells have arrived.
            let disk = paula.disk_diagnostic_snapshot();
            if disk.disk_dma_pending && disk.disk_dma_wordsync_waiting {
                paula.receive_disk_read_word(register);
            } else {
                paula.note_disk_read_word(register);
            }
            self.framed = 0;
        }
    }
}

/// Colour clocks from the index pulse to the start of `cell`.
fn cell_start(cell: u32, cells: u32, e_clock_hz: u64) -> u64 {
    let turn = index_pulse_ticks(e_clock_hz) * CCKS_PER_E_CLOCK;
    u64::from(cell) * turn / u64::from(cells)
}

/// The 16 cells ending with `cell`, going back past the index if need be.
fn register_at(track: &[u8], cell: u32, cells: u32) -> u16 {
    (0..16).fold(0, |word, back| {
        let at = (cell + cells - back % cells) % cells;
        let byte = track.get(at as usize / 8).copied().unwrap_or(0);
        word | u16::from(byte >> (7 - at % 8) & 1) << back
    })
}

/// Shift the raw track's next cell into Paula. Returns the colour clocks until
/// the one after it.
///
/// `track` holds `cells` cells, the first in the top bit of its first byte.
/// `cells` is at least 16.
pub fn feed_raw_cell(
    cursor: &mut usize,
    track: &[u8],
    cells: u32,
    drive: &AmigaFloppyDrive,
    e_clock_hz: u64,
    paula: &mut Paula8364,
) -> u16 {
    let mut head = Head::from_cursor(*cursor);
    head.follow(drive.position_in(cells, e_clock_hz), cells);
    head.shift(track, cells, paula);
    let start = cell_start(head.cell + 1, cells, e_clock_hz);
    let end = cell_start(head.cell + 2, cells, e_clock_hz);
    head.cell = (head.cell + 1) % cells;
    *cursor = head.cursor();
    u16::try_from(end - start).unwrap_or(u16::MAX)
}

/// The cursor and the average time per word, as an ordinary track counts them:
/// whole words, and colour clocks.
#[must_use]
pub fn raw_track_words(cursor: usize, cells: u32, e_clock_hz: u64) -> (usize, u16) {
    let interval = cell_start(16, cells, e_clock_hz);
    (
        Head::from_cursor(cursor).cell as usize / 16,
        u16::try_from(interval).unwrap_or(u16::MAX),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu198x_peripheral_commodore_amiga_floppy::Adf;

    const E_CLOCK_HZ: u64 = 709_379;
    const SYNC: u16 = 0xA245;

    /// A drive turning with one raw track of `cells` cells under the head.
    fn drive(cells: u32) -> AmigaFloppyDrive {
        let len = cells.div_ceil(8);
        let mut image = b"UAE-1ADF\0\0\0\x01\0\0\0\x01".to_vec();
        image.extend(len.to_be_bytes());
        image.extend(cells.to_be_bytes());
        image.resize(image.len() + len as usize, 0);
        let mut drive = AmigaFloppyDrive::new();
        drive.insert_disk(Adf::from_bytes(image).expect("a sound image"));
        drive.update_control(false, false, false, true, true);
        while !drive.motor_spinning() {
            drive.tick(E_CLOCK_HZ);
        }
        drive
    }

    /// A track holding each word at the cell given, and 0 elsewhere.
    fn track(cells: u32, words: &[(u32, u16)]) -> Vec<u8> {
        let mut track = vec![0; cells.div_ceil(8) as usize];
        for &(at, word) in words {
            for bit in 0..16 {
                if word << bit & 0x8000 != 0 {
                    let cell = (at + bit) % cells;
                    track[cell as usize / 8] |= 0x80 >> (cell % 8);
                }
            }
        }
        track
    }

    fn paula(adkcon: u16) -> Paula8364 {
        let mut paula = Paula8364::new();
        paula.set_dsksync(SYNC);
        paula.write_adkcon(0x8000 | adkcon);
        paula
    }

    fn take_dsksyn(paula: &mut Paula8364) -> bool {
        let raised = paula.intreq() & bits::INT_DSKSYN != 0;
        paula.write_intreq(bits::INT_DSKSYN);
        raised
    }

    /// Turn the disk for `ccks`, feeding cells as a machine does, and return
    /// how many arrived.
    fn turn(
        drive: &mut AmigaFloppyDrive,
        track: &[u8],
        cells: u32,
        paula: &mut Paula8364,
        cursor: &mut usize,
        ccks: u64,
    ) -> u32 {
        let (mut wait, mut count) = (0, 0);
        for cck in 1..=ccks {
            if wait <= 1 {
                wait = feed_raw_cell(cursor, track, cells, drive, E_CLOCK_HZ, paula);
                count += 1;
            } else {
                wait -= 1;
            }
            if cck % CCKS_PER_E_CLOCK == 0 {
                drive.tick(E_CLOCK_HZ);
            }
        }
        count
    }

    #[test]
    fn a_turn_passes_every_cell_once_whatever_the_length() {
        let ccks = index_pulse_ticks(E_CLOCK_HZ) * CCKS_PER_E_CLOCK;
        for cells in [50_003, 101_344, 105_605, 160_000] {
            let mut drive = drive(cells);
            let track = track(cells, &[]);
            let mut cursor = 0;
            for _ in 0..3 {
                let count = turn(&mut drive, &track, cells, &mut paula(0), &mut cursor, ccks);
                assert!(count.abs_diff(cells) <= 1, "{count} of {cells} cells");
            }
            // Three turns on, the count and the drive still agree.
            let head = Head::from_cursor(cursor).cell;
            assert!(head <= 1 || cells - head <= 1, "at cell {head} of {cells}");
        }
    }

    #[test]
    fn the_comparator_sees_a_sync_word_at_any_cell() {
        const CELLS: u32 = 1_003;
        for at in 0..CELLS {
            let track = track(CELLS, &[(at, SYNC)]);
            let last = Head {
                cell: (at + 15) % CELLS,
                framed: 6,
            };
            for (adkcon, matches, framed) in [
                (0, true, 7),
                (bits::ADKCON_WORDSYNC, true, 0),
                (bits::ADKCON_WORDSYNC | bits::ADKCON_MSBSYNC, false, 7),
            ] {
                let mut paula = paula(adkcon);
                let mut head = last;
                head.shift(&track, CELLS, &mut paula);
                assert_eq!(take_dsksyn(&mut paula), matches, "sync at {at}");
                assert_eq!(head.framed, framed, "sync at {at}");
                assert_eq!(paula.dskdatr() == SYNC, framed == 0, "sync at {at}");
            }
        }
    }

    #[test]
    fn a_match_that_lasts_interrupts_once() {
        let track = vec![0xFF; 8];
        let mut paula = paula(0);
        paula.set_dsksync(0xFFFF);
        let mut head = Head { cell: 0, framed: 0 };
        for _ in 0..64 {
            head.shift(&track, 64, &mut paula);
            assert!(!take_dsksyn(&mut paula));
            head.cell = (head.cell + 1) % 64;
        }
    }

    /// DMA starts with the word after the first match. A later match, here five
    /// cells into a word, drops the part word and starts another after itself.
    #[test]
    fn a_running_transfer_realigns_on_each_sync_word() {
        const CELLS: u32 = 200;
        let track = track(
            CELLS,
            &[
                (3, SYNC),
                (19, 0x1111),
                (40, SYNC),
                (56, 0x5151),
                (72, 0x4444),
            ],
        );
        let mut paula = paula(bits::ADKCON_WORDSYNC);
        paula.write_dsklen(0x8000 | 4);
        paula.write_dsklen(0x8000 | 4);
        let mut head = Head { cell: 0, framed: 9 };
        let mut stored = Vec::new();
        for cell in 0..100 {
            head.cell = cell;
            head.shift(&track, CELLS, &mut paula);
            stored.extend(paula.service_disk_read_dma_slot());
        }
        assert_eq!(stored, [0x1111, 0x0512, 0x5151, 0x4444]);
        assert_ne!(paula.intreq() & bits::INT_DSKBLK, 0);
    }

    #[test]
    fn a_head_that_moved_picks_up_the_angle_of_the_disk() {
        let mut head = Head {
            cell: 99,
            framed: 3,
        };
        head.follow(0, 100);
        assert_eq!(head.cell, 99, "the turn wraps");
        head.follow(4, 100);
        assert_eq!(head.cell, 99, "a small slip is the drive's coarser clock");
        head.follow(50, 100);
        assert_eq!(head.cell, 50);
        head.follow(20, 30);
        assert_eq!(head.cell, 20, "a shorter track");
    }
}
