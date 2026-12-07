//! Motherboard bus-cycle state for a stock 68000 synchronised to C1.
//!
//! See `knowledge/decisions/amiga-cpu-bus-cycles-sync-to-c1.md`. A cycle that
//! the board synchronises to C1 makes its access on one half of the CCK and is
//! answered on the next system tick, so the response spans two ticks. DMA cells
//! are numbered one CCK behind CPU ticks, so an access needs the DMA occupancy
//! of the previous CCK. Both are deterministic machine state and serialized.

use motorola_68000::Cpu68000;
use motorola_68000::bus::BusStatus;
use motorola_68000::cpu::State;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::cell::Cell;

/// The CCK half (`cck_phase`) on which a C1-synchronised access happens.
pub const C1_ACCESS_CCK_PHASE: u8 = 1;

/// DMA occupancy recorded for one CCK.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct RecordedCell {
    hpos: u16,
    held_by_dma: bool,
}

/// C1 bus-cycle state carried between system ticks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct C1BusSync {
    /// The answer to an access already made, delivered on the next tick.
    pending_answer: Option<BusStatus>,
    /// DMA occupancy of the most recent access-phase CCK.
    last_cell: Option<RecordedCell>,
}

impl C1BusSync {
    /// Record this access-phase CCK's DMA occupancy and return whether DMA
    /// held the cell before it: the cell a CPU access on this tick uses.
    ///
    /// Only an adjacent CCK counts. After a line wrap the previous cell is
    /// the last one of the old line, so any recorded cell is accepted at
    /// hpos 0.
    pub fn record_cell(&mut self, hpos: u16, held_by_dma: bool) -> bool {
        let previous = self.last_cell.replace(RecordedCell { hpos, held_by_dma });
        previous.is_some_and(|cell| {
            cell.held_by_dma && (cell.hpos.wrapping_add(1) == hpos || hpos == 0)
        })
    }

    /// DMA occupancy of the cell before `hpos`, if it was recorded on the
    /// previous access-phase CCK.
    #[must_use]
    pub fn cell_before(&self, hpos: u16) -> Option<bool> {
        self.last_cell
            .filter(|cell| cell.hpos.wrapping_add(1) == hpos || (hpos == 0 && cell.hpos != 0))
            .map(|cell| cell.held_by_dma)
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

    #[test]
    fn previous_cell_must_be_adjacent() {
        let mut sync = C1BusSync::default();
        assert!(!sync.record_cell(10, true), "no previous cell yet");
        assert!(sync.record_cell(11, false), "cell 10 was held");
        assert!(!sync.record_cell(12, true), "cell 11 was free");
        assert!(
            !sync.record_cell(14, false),
            "cell 12 is not adjacent to 14"
        );
    }

    #[test]
    fn cell_before_reads_only_an_adjacent_record() {
        let mut sync = C1BusSync::default();
        assert_eq!(sync.cell_before(5), None);
        sync.record_cell(4, false);
        assert_eq!(sync.cell_before(5), Some(false));
        assert_eq!(sync.cell_before(6), None);
    }

    #[test]
    fn line_wrap_uses_the_last_cell_of_the_old_line() {
        let mut sync = C1BusSync::default();
        sync.record_cell(226, true);
        assert!(sync.record_cell(0, false));
    }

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
