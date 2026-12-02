//! Agnus wiring for the A1200 (AGA) machine.
//!
//! Mirror of `common-commodore-amiga-ecs/src/agnus.rs` but pinned to
//! the AGA Agnus (Alice) wrapper. `AgnusAga` from `emu198x-commodore-agnus-aga`
//! Derefs to `AgnusEcs`, which in turn Derefs to OCS Agnus — so all
//! slot allocation / DMA / copper / blitter logic passes through
//! unchanged. The Alice wrapper carries the FMODE register and the
//! AGA-only bus extensions (8-bitplane lowres, wide bitplane / sprite
//! DMA).

pub use emu198x_commodore_agnus_aga::AgnusAga;
pub use emu198x_commodore_agnus_ecs::AgnusEcs;
pub use emu198x_commodore_agnus_ocs::{
    Agnus, AgnusRegion, BlitterCckOutcome, CckBusPlan, NTSC_CCKS_PER_FRAME, NTSC_LINES_PER_FRAME,
    PAL_CCKS_PER_FRAME, PAL_CCKS_PER_LINE, PAL_LINES_PER_FRAME, SlotOwner, VBL_END_LINE, bits,
};
use emu198x_commodore_agnus_ocs::{NTSC_CCKS_PER_LINE_LONG, NTSC_CCKS_PER_LINE_SHORT};

/// PAL line length in CCKs — alias for the chip-crate constant under
/// the name the machine has historically used.
pub const PAL_LINE_CCKS: u16 = PAL_CCKS_PER_LINE;

/// PAL short-field line count. The long field adds one line.
pub const PAL_FRAME_LINES: u16 = PAL_LINES_PER_FRAME;

/// PAL line length in master/4 ticks (= lores pixels = 68000 CPU
/// clocks). One CCK = 2 ticks.
pub const PAL_LINE_TICKS: u16 = PAL_CCKS_PER_LINE * 2;

/// PAL frame length in master/4 ticks: one long field, 227 × 313 × 2 =
/// 142,102.
///
/// LOF selects the long field with or without interlace and is set from
/// reset, so a non-interlaced display repeats this field (49.92 Hz). See
/// `knowledge/decisions/amiga-long-fields.md`.
pub const PAL_FRAME_TICKS: u64 = (PAL_LINE_TICKS as u64) * (PAL_FRAME_LINES as u64 + 1);

/// NTSC frame length in master/4 ticks, averaged over two long fields:
/// 263 lines × 455 = 119,665.
///
/// NTSC alternates short (227 CCK) and long (228 CCK) lines per HRM
/// p. 785, so a line averages 455 ticks. The 263-line field is 59,832 or
/// 59,833 CCKs as its first line is short or long, and consecutive fields
/// alternate; the average is exact over every pair (59.83 Hz).
pub const NTSC_FRAME_TICKS: u64 = (NTSC_LINES_PER_FRAME as u64 + 1)
    * (NTSC_CCKS_PER_LINE_SHORT as u64 + NTSC_CCKS_PER_LINE_LONG as u64);
