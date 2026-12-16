//! Motherboard bus-cycle state for a stock 68000 synchronised to C1.
//!
//! See `decisions/amiga-cpu-bus-cycles-sync-to-c1.md`. A cycle that the board
//! synchronises to C1 makes its access in its own bus cell, where DMA would
//! make one, and is answered on the next system tick. The response therefore
//! spans two ticks, and the pending answer is machine state.

use motorola_68000::Cpu68000;
use motorola_68000::bus::BusStatus;
use motorola_68000::cpu::State;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::cell::Cell;

/// The CCK half (`cck_phase`) on which a C1-synchronised access happens: the
/// half in which DMA and the Copper use the cell.
pub const C1_ACCESS_CCK_PHASE: u8 = 0;

/// Whether the processor is a stock 68000 on the motherboard clock with no
/// accelerator bridge: the only one whose cycles synchronise to C1.
#[must_use]
pub fn stock_c1_processor(cpu: &Cpu68000, bridged: bool, clock: crate::clock::CpuClock) -> bool {
    cpu.variant_min_bus_clocks == 4 && !bridged && clock.numerator() == clock.denominator()
}

/// C1 bus-cycle state carried between system ticks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct C1BusSync {
    /// The answer to an access already made, delivered on the next tick.
    pending_answer: Option<BusStatus>,
}

impl C1BusSync {
    /// Rebuild the state an older save carried: the answer to an access made
    /// on the tick before the save.
    #[must_use]
    pub const fn with_pending_answer(pending_answer: Option<BusStatus>) -> Self {
        Self { pending_answer }
    }

    /// Retain the answer to an access made on this tick.
    pub fn defer_answer(&mut self, status: BusStatus) {
        debug_assert!(self.pending_answer.is_none(), "two C1 answers pending");
        self.pending_answer = Some(status);
    }

    /// Take the answer to the access made on the previous tick, if any.
    pub fn take_answer(&mut self) -> Option<BusStatus> {
        self.pending_answer.take()
    }

    /// Whether an access has been made and its answer is still to come.
    #[must_use]
    pub const fn answer_pending(&self) -> bool {
        self.pending_answer.is_some()
    }

    /// Whether a pending answer can belong to the processor's current state:
    /// an answer is only ever pending inside a bus cycle that is still waiting.
    #[must_use]
    pub fn coherent_with(&self, cpu: &Cpu68000) -> bool {
        self.pending_answer.is_none()
            || (matches!(cpu.state, State::BusCycle { .. })
                && matches!(cpu.bus_status, BusStatus::Wait))
    }
}

thread_local! {
    static CARRIED_BY_ENVELOPE: Cell<bool> = const { Cell::new(false) };
}

/// While alive, a machine snapshot's C1 field serializes as nothing and
/// deserializes as the default, because the Amiga runtime envelope carries it
/// as a trailing field instead. That keeps the envelope's version-66 to
/// version-68 machine payload byte for byte, while a machine snapshot encoded
/// on its own still carries the field.
#[must_use = "the envelope layout only applies while the guard is alive"]
pub struct EnvelopeCarriesC1Sync(());

impl EnvelopeCarriesC1Sync {
    pub fn enter() -> Self {
        CARRIED_BY_ENVELOPE.with(|carried| carried.set(true));
        Self(())
    }
}

impl Drop for EnvelopeCarriesC1Sync {
    fn drop(&mut self) {
        CARRIED_BY_ENVELOPE.with(|carried| carried.set(false));
    }
}

/// `serialize_with` for a machine snapshot's C1 field.
///
/// # Errors
/// Propagates the serializer's error.
pub fn serialize_in_machine<S: Serializer>(
    sync: &C1BusSync,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if CARRIED_BY_ENVELOPE.with(Cell::get) {
        serializer.serialize_unit()
    } else {
        sync.serialize(serializer)
    }
}

/// `deserialize_with` for a machine snapshot's C1 field.
///
/// # Errors
/// Propagates the deserializer's error.
pub fn deserialize_in_machine<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<C1BusSync, D::Error> {
    if CARRIED_BY_ENVELOPE.with(Cell::get) {
        <()>::deserialize(deserializer)?;
        Ok(C1BusSync::default())
    } else {
        C1BusSync::deserialize(deserializer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Serialize, Deserialize)]
    struct Machine {
        #[serde(
            serialize_with = "serialize_in_machine",
            deserialize_with = "deserialize_in_machine"
        )]
        sync: C1BusSync,
        after: u8,
    }

    #[test]
    fn machine_encoding_carries_the_field_unless_the_envelope_does() {
        let mut sync = C1BusSync::default();
        sync.defer_answer(BusStatus::Ready(7));
        let machine = Machine { sync, after: 0xAA };
        let alone = postcard::to_allocvec(&machine).expect("encode alone");
        let decoded: Machine = postcard::from_bytes(&alone).expect("decode alone");
        assert_eq!(decoded.sync, sync);
        let in_envelope = {
            let _guard = EnvelopeCarriesC1Sync::enter();
            postcard::to_allocvec(&machine).expect("encode in envelope")
        };
        assert_eq!(in_envelope, vec![0xAA], "the field adds no bytes");
        let _guard = EnvelopeCarriesC1Sync::enter();
        let decoded: Machine = postcard::from_bytes(&in_envelope).expect("decode in envelope");
        assert_eq!(decoded.sync, C1BusSync::default());
        assert_eq!(decoded.after, 0xAA);
    }

    #[test]
    fn answer_is_delivered_once() {
        let mut sync = C1BusSync::default();
        sync.defer_answer(BusStatus::Ready(0x1234));
        assert_eq!(sync.take_answer(), Some(BusStatus::Ready(0x1234)));
        assert_eq!(sync.take_answer(), None);
    }
}
