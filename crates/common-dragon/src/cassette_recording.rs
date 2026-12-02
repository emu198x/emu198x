//! Timed DAC output from the Dragon cassette motor windows.

use serde::{Deserialize, Serialize};

/// One held PIA1 DAC level, in SAM master-clock ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CassetteDacRun {
    /// The DAC value on PA7–PA2 (low two bits are zero).
    pub level: u8,
    /// How long the level was held.
    pub ticks: u64,
}

/// Active and completed output from the Dragon cassette port.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CassetteRecording {
    active: Vec<CassetteDacRun>,
    completed: Vec<Vec<CassetteDacRun>>,
}

impl CassetteRecording {
    pub(crate) fn sample(&mut self, moving: bool, level: u8, ticks: u64) {
        if !moving {
            if self.active.len() > 1 {
                self.completed.push(std::mem::take(&mut self.active));
            } else {
                // An unchanged DAC during a motor window carries no signal.
                self.active.clear();
            }
        } else if let Some(last) = self.active.last_mut().filter(|last| last.level == level) {
            last.ticks = last.ticks.saturating_add(ticks);
        } else {
            self.active.push(CassetteDacRun { level, ticks });
        }
    }

    /// Whether the motor and deck are currently carrying a signal window.
    #[must_use]
    pub fn is_active(&self) -> bool {
        !self.active.is_empty()
    }

    /// Completed motor windows with DAC transitions, in recording order.
    #[must_use]
    pub fn completed(&self) -> &[Vec<CassetteDacRun>] {
        &self.completed
    }
}
