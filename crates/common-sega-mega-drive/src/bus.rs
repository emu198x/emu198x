//! Who has the 68000's bus, and what each access to it waits for.
//!
//! Three things share the bus with the 68000 and cost it time:
//!
//! - **The Z80**, whose window at `$8000-$FFFF` and VDP ports at
//!   `$7F00-$7FFF` are on the 68000's bus. Each access there borrows the bus
//!   with the 68000's own request and grant pins. The Z80 waits for the
//!   68000 to finish the cycle it is in, and the 68000 then waits for the Z80.
//! - **Cartridge refresh.** Every 128 68000 clocks the bus controller leaves
//!   room for a refresh. The next access takes it: two clocks longer below
//!   `$800000`, and no longer at all above, where the two do not meet.
//! - **Work RAM refresh.** The VDP refreshes the work RAM about as often. An
//!   access to RAM once one is due carries it, three clocks longer. If none
//!   comes the VDP refreshes by itself, and an access then waits for it.
//!
//! An access to the Z80's side of the bus, `$A00000-$A0FFFF`, is a clock
//! longer than others whether or not the 68000 has been granted it.
//!
//! # Where the figures come from
//!
//! The pace is the one measured on consoles in "SEGA Mega Drive / Genesis
//! hardware notes" (Kabuto, 2018, version 1.5): a window access delays the
//! Z80 by two to five of its clocks, 3.3 on average, and the 68000 by about
//! eleven of its own; cartridge refresh takes two clocks of every 128, and
//! none when it meets a VDP write. The clock on which each step happens, and
//! the work RAM's refresh, are read from a simulation of the gate-level
//! description of the FC1004 in Nuked-MD-FPGA, traced from the chip in the
//! Mega Drive 2 and late Model 1 boards.
//!
//! # Left out
//!
//! - The FC1004 drops an opcode fetch from the window that has to wait more
//!   than about two clocks, and the Z80 reads `$FF`. Here it waits and reads
//!   the cartridge, as it always has.
//! - The 68000's cycle after an interrupt acknowledge, a read-modify-write
//!   cycle's unbroken strobe, and a refresh that meets an access to the
//!   Z80's side are all a clock or two out.
//! - Sega warns that a 68000 access to the I/O ports can cut short a Z80 bus
//!   cycle that follows it. That is not modelled.

use crate::{MCLKS_PER_68K, MCLKS_PER_Z80};
use serde::{Deserialize, Serialize};

/// 68000 clocks between cartridge refreshes, and the clocks each adds.
pub(crate) const CARTRIDGE_REFRESH_INTERVAL: u32 = 128;
const CARTRIDGE_REFRESH_WAIT: u8 = 2;
/// The last clock after a refresh falls due on which an access carries it. On
/// the clock after, one still meets the end of it and waits a clock.
const CARTRIDGE_REFRESH_LAST: u32 = 16;
/// Accesses from here up are refreshed behind for nothing.
const NO_CARTRIDGE_REFRESH: u32 = 0x80_0000;

/// 68000 clocks from one work RAM refresh to the next if the RAM is idle.
const RAM_REFRESH_INTERVAL: u8 = 133;
/// With this many clocks left or fewer, an access to RAM carries the refresh.
const RAM_REFRESH_DUE: u8 = 21;
const RAM_REFRESH_WAIT: u8 = 3;
/// With this many left or fewer, the VDP has begun to refresh by itself.
const RAM_REFRESH_BEGUN: u8 = 6;
/// An access that carries the refresh is on its strobe's clock, four clocks
/// before the count starts again.
const RAM_REFRESH_CARRIED: u8 = RAM_REFRESH_INTERVAL + 4;

/// 68000 clocks from taking the Z80's request to granting the bus.
const GRANT_CLOCKS: u8 = 2;
/// 68000 clocks from the grant taking effect to the Z80's strobe.
const STROBE_CLOCKS: u8 = 2;
/// Master clocks by which the Z80's `/WAIT` follows the end of the transfer.
const WAIT_RELEASE_MCLKS: u64 = 2;
/// Master clocks from the end of the Z80's `/MREQ`, on the fall of T3, to the
/// bus being given back: the next rise of its clock, less the half 68000
/// clock by which that leads the next fall.
const RETURN_MCLKS: u64 = (MCLKS_PER_Z80 / 2 - MCLKS_PER_68K / 2) as u64;
/// 68000 clocks from the bus being given back to the 68000 starting a cycle.
const RETURN_CLOCKS: u8 = 3;

/// A Z80 access to the 68000's bus, from its `/MREQ` falling to its rising.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Access {
    #[default]
    None,
    /// Asked for, this many 68000 clocks ago.
    Asked(u8),
    /// The 68000 starts no more cycles, and may be finishing one.
    Granted,
    /// The Z80 has had the bus for this many 68000 clocks, and its transfer
    /// waits this many more than the least it could.
    Owned { clocks: u8, wait: u8 },
    /// The transfer is over, and `/WAIT` is released at this master clock.
    Done { release: u64 },
}

/// What the board does for the Z80 on this 68000 clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Nothing,
    /// The Z80's address strobe falls.
    Strobe,
    /// The Z80's transfer is due; call [`BusTiming::transferred`] when it
    /// has been made.
    Transfer,
}

/// The state behind the waits, saved alongside the machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusTiming {
    access: Access,
    /// The master clock from which the bus is on its way back to the 68000,
    /// and the 68000 clocks since; `None` once it is back.
    returning: Option<(u64, u8)>,
    /// 68000 clocks until the VDP refreshes the work RAM by itself.
    ram_refresh: u8,
}

impl Default for BusTiming {
    fn default() -> Self {
        Self {
            access: Access::None,
            returning: None,
            ram_refresh: RAM_REFRESH_INTERVAL,
        }
    }
}

impl BusTiming {
    /// Whether `address` in the Z80's space is on the 68000's bus.
    pub(crate) fn in_window(address: u16) -> bool {
        address >= 0x7F00
    }

    /// The Z80's `/MREQ` falls with an address on the 68000's bus.
    pub(crate) fn ask(&mut self) {
        self.access = Access::Asked(0);
    }

    /// The Z80's `/MREQ` rises at the end of such an access.
    pub(crate) fn end(&mut self, mclk: u64) {
        if self.access != Access::None {
            self.access = Access::None;
            self.returning = Some((mclk + RETURN_MCLKS, 0));
        }
    }

    /// The Z80 goes into reset and lets go of the bus.
    pub(crate) fn abandon(&mut self) {
        self.access = Access::None;
        self.returning = None;
    }

    /// Whether the Z80 is part way through an access to the 68000's bus.
    pub(crate) fn z80_waiting(&self) -> bool {
        self.access != Access::None
    }

    /// The Z80's `/WAIT` pin.
    pub(crate) fn z80_wait(&self, mclk: u64) -> bool {
        match self.access {
            Access::None => false,
            Access::Done { release } => mclk < release,
            _ => true,
        }
    }

    /// Whether the Z80 is driving the 68000's bus.
    pub(crate) fn z80_owns(&self) -> bool {
        matches!(self.access, Access::Owned { .. } | Access::Done { .. })
    }

    /// Whether the Z80's side needs nothing from the 68000's next clock.
    pub(crate) fn quiet(&self) -> bool {
        self.access == Access::None && self.returning.is_none()
    }

    /// One 68000 clock of the Z80's claim on the bus. `cycle_count` is how
    /// far the 68000 is into a bus cycle, 0 if it is in none, and `vdp_owns`
    /// whether a DMA has the bus. Returns whether the 68000 may not start a
    /// cycle on this clock, and what the board is to do for the Z80.
    pub(crate) fn tick(&mut self, cycle_count: u8, vdp_owns: bool, mclk: u64) -> (bool, Step) {
        let mut held = false;
        if let Some((from, clocks)) = &mut self.returning
            && mclk >= *from
        {
            *clocks = clocks.saturating_add(1);
            if *clocks > RETURN_CLOCKS + 1 {
                self.returning = None;
            }
        }
        if self.returning.is_some() {
            held = true;
        }
        let mut step = Step::Nothing;
        match &mut self.access {
            Access::None | Access::Done { .. } => {}
            Access::Asked(clocks) => {
                // A cycle whose strobe falls on this clock puts the grant off.
                let strobe = cycle_count == 1 && !held;
                if *clocks < GRANT_CLOCKS {
                    *clocks += 1;
                } else if !strobe {
                    self.access = Access::Granted;
                }
            }
            Access::Granted => {}
            Access::Owned { clocks, wait } => {
                *clocks += 1;
                if *clocks == STROBE_CLOCKS {
                    step = Step::Strobe;
                } else if *clocks > STROBE_CLOCKS + *wait {
                    // A transfer the VDP is not ready for stays due.
                    *clocks = STROBE_CLOCKS + *wait;
                    step = Step::Transfer;
                }
            }
        }
        // A cycle the 68000 has not been let start has no strobe yet.
        if self.access == Access::Granted && cycle_count <= 1 && !vdp_owns {
            self.access = Access::Owned { clocks: 0, wait: 0 };
        }
        held |= matches!(
            self.access,
            Access::Granted | Access::Owned { .. } | Access::Done { .. }
        );
        (held, step)
    }

    /// Put the Z80's transfer off by `wait` clocks, at its strobe.
    pub(crate) fn delay_transfer(&mut self, by: u8) {
        if let Access::Owned { wait, .. } = &mut self.access {
            *wait = by;
        }
    }

    /// The Z80's transfer has been made.
    pub(crate) fn transferred(&mut self, mclk: u64) {
        self.access = Access::Done {
            release: mclk + WAIT_RELEASE_MCLKS,
        };
    }

    /// One 68000 clock of the work RAM's refresh. It stands still in a DMA.
    pub(crate) fn tick_ram_refresh(&mut self) {
        self.ram_refresh = match self.ram_refresh {
            0 | 1 => RAM_REFRESH_INTERVAL,
            clocks => clocks - 1,
        };
    }

    /// The clocks an access to work RAM waits, its strobe falling on this one.
    pub(crate) fn ram_wait(&mut self) -> u8 {
        if self.ram_refresh > RAM_REFRESH_DUE {
            0
        } else if self.ram_refresh > RAM_REFRESH_BEGUN {
            self.ram_refresh = RAM_REFRESH_CARRIED;
            RAM_REFRESH_WAIT
        } else {
            self.ram_refresh.saturating_sub(1)
        }
    }
}

/// The clocks an access to `address` waits for the cartridge's refresh, its
/// strobe falling `clocks` after a refresh became due. Clears `due` if the
/// access carries it.
pub(crate) fn cartridge_wait(address: u32, clocks: u32, due: &mut bool) -> u8 {
    if !*due {
        return 0;
    }
    let carried = clocks <= CARTRIDGE_REFRESH_LAST;
    *due = false;
    match (address < NO_CARTRIDGE_REFRESH, carried) {
        (true, true) => CARTRIDGE_REFRESH_WAIT,
        (true, false) => 1,
        (false, _) => 0,
    }
}

/// Whether a refresh due for `clocks` has passed with no access to carry it.
pub(crate) fn cartridge_refresh_over(clocks: u32) -> bool {
    clocks > CARTRIDGE_REFRESH_LAST + 1
}
