//! Paula's interrupt-priority output stage.
//!
//! Paula encodes its enabled requests (INTENA & INTREQ) as an interrupt
//! priority level on the 68000's IPL pins. Every change reaches the pins a
//! fixed number of system ticks late, whether a register write or the
//! hardware itself made it. No published source I have found documents the
//! delay. It is fitted to vAmigaTS tests that Dirk W. Hoffmann's A500
//! photographs confirm (see
//! `decisions/motorola-68000-interrupt-sample-point.md`).

use std::cell::Cell;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// System ticks (half colour clocks) between a change to the level Paula
/// encodes and that level reaching the CPU's IPL pins. Fitted, not sourced.
pub const PAULA_IPL_DELAY_TICKS: u32 = 5;

const _: () = assert!(
    PAULA_IPL_DELAY_TICKS >= 1 && PAULA_IPL_DELAY_TICKS <= 21,
    "the stage holds 1 to 21 levels"
);

/// Paula's IPL output: the levels it encoded at the end of each of the last
/// [`PAULA_IPL_DELAY_TICKS`] system ticks, newest in the low three bits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaulaIplStage {
    history: u64,
}

impl PaulaIplStage {
    /// A stage whose every slot holds `level`: no change in flight.
    #[must_use]
    pub fn settled(level: u8) -> Self {
        let mut stage = Self::default();
        for _ in 0..PAULA_IPL_DELAY_TICKS {
            stage.end_system_tick(level);
        }
        stage
    }

    /// The level on the IPL pins: what Paula encoded
    /// [`PAULA_IPL_DELAY_TICKS`] ticks ago.
    #[must_use]
    pub fn output(&self) -> u8 {
        ((self.history >> (3 * (PAULA_IPL_DELAY_TICKS - 1))) & 7) as u8
    }

    /// Record the level Paula encodes as a system tick ends.
    pub fn end_system_tick(&mut self, level: u8) {
        debug_assert!(level <= 7, "IPL levels are three bits");
        let mask = (1u64 << (3 * PAULA_IPL_DELAY_TICKS)) - 1;
        self.history = ((self.history << 3) | u64::from(level & 7)) & mask;
    }
}

thread_local! {
    static BEFORE_PAULA_IPL_STAGE: Cell<bool> = const { Cell::new(false) };
}

/// Restores the previous scope when the closure returns or unwinds.
struct Scope {
    previous: bool,
}

impl Drop for Scope {
    fn drop(&mut self) {
        BEFORE_PAULA_IPL_STAGE.with(|flag| flag.set(self.previous));
    }
}

/// Run `f` with the machine snapshots' serde layout as it was before the
/// Paula IPL output stage was saved.
///
/// The stage is then neither read nor written. A decoded snapshot holds an
/// empty stage until the runtime's migration replaces it with
/// [`PaulaIplStage::settled`] at Paula's current level: an older save drove
/// the pins with that level directly, so no change was in flight.
pub fn with_layout_before_paula_ipl_stage<R>(f: impl FnOnce() -> R) -> R {
    let _scope = Scope {
        previous: BEFORE_PAULA_IPL_STAGE.with(|flag| flag.replace(true)),
    };
    f()
}

/// Whether [`with_layout_before_paula_ipl_stage`] is in force.
pub(crate) fn in_layout_before_paula_ipl_stage() -> bool {
    BEFORE_PAULA_IPL_STAGE.with(Cell::get)
}

/// Serde for a machine snapshot's Paula IPL stage, which the older layout
/// does not contain. Use with `#[serde(with = "...::paula_ipl::stage_field")]`.
pub mod stage_field {
    use super::{
        BEFORE_PAULA_IPL_STAGE, Deserialize, Deserializer, PaulaIplStage, Serialize, Serializer,
    };

    /// Write the stage, or nothing in the older layout.
    pub fn serialize<S: Serializer>(
        stage: &PaulaIplStage,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        if BEFORE_PAULA_IPL_STAGE.with(std::cell::Cell::get) {
            // A unit occupies no bytes in a postcard payload.
            serializer.serialize_unit()
        } else {
            stage.serialize(serializer)
        }
    }

    /// Read the stage, or an empty one in the older layout.
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<PaulaIplStage, D::Error> {
        if BEFORE_PAULA_IPL_STAGE.with(std::cell::Cell::get) {
            Ok(PaulaIplStage::default())
        } else {
            PaulaIplStage::deserialize(deserializer)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_reaches_the_pins_after_the_delay() {
        let mut stage = PaulaIplStage::settled(0);
        for tick in 1..=PAULA_IPL_DELAY_TICKS {
            assert_eq!(stage.output(), 0, "before tick {tick} ends");
            stage.end_system_tick(3);
        }
        assert_eq!(stage.output(), 3);
    }
}
