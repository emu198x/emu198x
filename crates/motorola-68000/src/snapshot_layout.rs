//! Reading saves made before a field joined the CPU's serde layout.
//!
//! Runtimes save the CPU inside a positional postcard envelope, so a field
//! added to [`Cpu68000`](crate::Cpu68000) shifts every byte after it. A
//! runtime that still accepts an older envelope version decodes it inside
//! [`with_layout_before_prefetch_latch`]; the missing field is then neither
//! read nor written, and takes the value it has after reset.
//!
//! The scope is per thread and covers only the closure, so a decode on one
//! thread cannot change how another thread reads or writes a CPU.

use std::cell::Cell;

thread_local! {
    static BEFORE_PREFETCH_LATCH: Cell<bool> = const { Cell::new(false) };
}

/// Restores the previous scope when the closure returns or unwinds.
struct Scope {
    previous: bool,
}

impl Drop for Scope {
    fn drop(&mut self) {
        BEFORE_PREFETCH_LATCH.with(|flag| flag.set(self.previous));
    }
}

/// Run `f` with the CPU's serde layout as it was before the prefetch
/// interrupt latch was saved.
///
/// A CPU decoded here has no latched level, as after reset: its next
/// instruction boundary compares the synchronized level, and its next
/// prefetch latches one. A CPU encoded here omits the latch, which is how
/// tests compare a migrated save with the original bytes.
pub fn with_layout_before_prefetch_latch<R>(f: impl FnOnce() -> R) -> R {
    let _scope = Scope {
        previous: BEFORE_PREFETCH_LATCH.with(|flag| flag.replace(true)),
    };
    f()
}

fn before_prefetch_latch() -> bool {
    BEFORE_PREFETCH_LATCH.with(Cell::get)
}

/// Serde for [`Cpu68000::prefetch_ipl`](crate::Cpu68000), which the older
/// layout does not contain.
pub(crate) mod prefetch_ipl {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub(crate) fn serialize<S: Serializer>(
        level: &Option<u8>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        if super::before_prefetch_latch() {
            // A unit occupies no bytes in a postcard payload.
            serializer.serialize_unit()
        } else {
            level.serialize(serializer)
        }
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<u8>, D::Error> {
        if super::before_prefetch_latch() {
            return Ok(None);
        }
        let level = Option::<u8>::deserialize(deserializer)?;
        if level.is_some_and(|level| level > 7) {
            return Err(serde::de::Error::custom(
                "a latched 68000 interrupt level must fit in three bits",
            ));
        }
        Ok(level)
    }
}

impl crate::Cpu68000 {
    /// The level the most recent prefetch latched, for a runtime that saves
    /// it outside the CPU's own layout.
    #[must_use]
    pub const fn prefetch_interrupt_level(&self) -> Option<u8> {
        self.prefetch_ipl
    }

    /// Install a latched level read from outside the CPU's own layout.
    ///
    /// # Errors
    /// A level above 7 does not fit the three IPL lines.
    pub fn restore_prefetch_interrupt_level(&mut self, level: Option<u8>) -> Result<(), String> {
        if level.is_some_and(|level| level > 7) {
            return Err("a latched 68000 interrupt level must fit in three bits".to_owned());
        }
        self.prefetch_ipl = level;
        Ok(())
    }
}
