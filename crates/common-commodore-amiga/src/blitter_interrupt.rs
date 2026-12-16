//! The blitter's interrupt on its way from Agnus to Paula.
//!
//! Agnus has one signal for the end of a blit's main cycles. It clears the
//! busy flag, and it sets the latch that drives Agnus's `INT3*` pin into
//! Paula (*Agnus MOS Logic*, Amiga Corporation, 1983, sheet 6, "Blitter
//! status"). The final D write has no part in it, so a blit whose last write
//! is still waiting for the bus interrupts no later than any other.
//!
//! INTREQ shows the request [`BLITTER_INTERRUPT_DELAY_CCKS`] colour clocks
//! after the blit's last main cycle is admitted. That figure is measured, not
//! documented (see `decisions/amiga-blitter-completion-pipeline.md`).

use serde::{Deserialize, Serialize};

/// Colour clocks from admitting a blit's last main cycle to INTREQ's BLIT
/// bit. Measured from Dirk W. Hoffmann's A500 ECS photos of vAmigaTS
/// `Agnus/Blitter/irqtim`.
pub const BLITTER_INTERRUPT_DELAY_CCKS: u8 = 3;

/// Blitter interrupts that Agnus has raised and INTREQ does not show yet.
/// Bit `n` is a request due as the CCK after `n` more begins.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlitterInterruptStage {
    due: u8,
}

impl BlitterInterruptStage {
    /// Agnus finished a blit's main cycles, `elapsed` CCKs after admitting
    /// the last of them.
    pub fn finish(&mut self, elapsed: u8) {
        debug_assert!(elapsed < BLITTER_INTERRUPT_DELAY_CCKS);
        self.due |= 1 << (BLITTER_INTERRUPT_DELAY_CCKS - 1 - elapsed);
    }

    /// Start a CCK. Returns whether a request reaches INTREQ in it.
    #[must_use]
    pub fn begin_cck(&mut self) -> bool {
        let arrives = self.due & 1 != 0;
        self.due >>= 1;
        arrives
    }
}

/// Serde for a machine snapshot's stage. The layout from before Paula's IPL
/// stage was saved leaves this out too, and restores it empty.
pub mod stage_field {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::BlitterInterruptStage;
    use crate::paula_ipl::in_layout_before_paula_ipl_stage;

    /// Write the stage, or nothing in the older layout.
    pub fn serialize<S: Serializer>(
        stage: &BlitterInterruptStage,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        if in_layout_before_paula_ipl_stage() {
            // A unit occupies no bytes in a postcard payload.
            serializer.serialize_unit()
        } else {
            stage.serialize(serializer)
        }
    }

    /// Read the stage, or an empty one in the older layout.
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BlitterInterruptStage, D::Error> {
        if in_layout_before_paula_ipl_stage() {
            Ok(BlitterInterruptStage::default())
        } else {
            BlitterInterruptStage::deserialize(deserializer)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finish_arrives_once_after_the_delay_however_late_agnus_reports_it() {
        for elapsed in 0..BLITTER_INTERRUPT_DELAY_CCKS {
            let mut stage = BlitterInterruptStage::default();
            stage.finish(elapsed);
            for cck in elapsed + 1..=BLITTER_INTERRUPT_DELAY_CCKS + 4 {
                assert_eq!(
                    stage.begin_cck(),
                    cck == BLITTER_INTERRUPT_DELAY_CCKS,
                    "reported {elapsed} late, CCK {cck}"
                );
            }
        }
    }
}
