//! How often an A1200's processor can use the chip bus.
//!
//! See `decisions/amiga-chip-bus-register-wait.md`. Its processor can use at
//! most one chip-bus slot in two: after a cycle in one colour clock (CCK), the
//! next CCK is never the processor's, even if DMA leaves it free.

/// The last CCK in which the processor used the chip bus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChipBusSpacing {
    last_cck: Option<u64>,
}

impl ChipBusSpacing {
    /// CCKs from one processor chip-bus cycle to the earliest next one.
    pub const MINIMUM_CCKS: u64 = 2;

    /// Rebuild the state a save carried. CCKs count from power-on.
    #[must_use]
    pub const fn with_last_cck(last_cck: Option<u64>) -> Self {
        Self { last_cck }
    }

    /// The last CCK the processor used, if it has used any.
    #[must_use]
    pub const fn last_cck(self) -> Option<u64> {
        self.last_cck
    }

    /// Record that the processor used the chip bus in this CCK.
    pub const fn record(&mut self, cck: u64) {
        self.last_cck = Some(cck);
    }

    /// Whether the processor must let this CCK pass, whoever else wants it.
    #[must_use]
    pub fn blocks(self, cck: u64) -> bool {
        self.ccks_open(cck) == 0
    }

    /// How many CCKs, this one included, have been open to the processor
    /// since its last chip-bus cycle. Only those can count as refused by DMA.
    #[must_use]
    pub fn ccks_open(self, cck: u64) -> u64 {
        self.last_cck.map_or(u64::MAX, |last| {
            (cck + 1).saturating_sub(last + Self::MINIMUM_CCKS)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::ChipBusSpacing;

    #[test]
    fn the_processor_can_use_one_cck_in_two() {
        let mut spacing = ChipBusSpacing::default();
        assert!(!spacing.blocks(0));
        spacing.record(10);
        assert!(spacing.blocks(10));
        assert!(spacing.blocks(11));
        assert!(!spacing.blocks(12));
        assert_eq!(spacing.ccks_open(11), 0);
        assert_eq!(spacing.ccks_open(12), 1);
        assert_eq!(spacing.ccks_open(14), 3);
    }
}
