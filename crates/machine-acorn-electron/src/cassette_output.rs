//! Electron ULA cassette output at the master clock's granularity.

use serde::{Deserialize, Serialize};

// Electron Service Manual §3.5 specifies 1200-baud CUTS; Elkulator's
// writeula/polltape model the start bit, LSB-first shift and idle mark.
const MASTER_HZ: u64 = 2_000_000;
const BAUD: u64 = 1_200;
const FRAME_BITS: u8 = 10;

/// Live Electron cassette transmitter and the CUTS bits captured by the deck.
#[derive(Default, Serialize, Deserialize)]
pub struct CassetteOutput {
    frame: Option<Frame>,
    /// Fraction of one CUTS bit, in units of 1 / MASTER_HZ.
    phase: u64,
    bits: Vec<bool>,
    /// A host or guest control change broke a frame while the tape was moving.
    interrupted: bool,
}

#[derive(Serialize, Deserialize)]
struct Frame {
    byte: u8,
    next_bit: u8,
}

impl CassetteOutput {
    pub(super) fn write(&mut self, byte: u8, recording: bool) {
        self.check_interruption(recording);
        self.frame = Some(Frame { byte, next_bit: 0 });
    }

    pub(super) fn leave_output_mode(&mut self) {
        self.frame = None;
        self.phase = 0;
    }

    pub(super) const fn check_interruption(&mut self, recording: bool) {
        if recording && matches!(&self.frame, Some(frame) if frame.next_bit > 0) {
            self.interrupted = true;
        }
    }

    pub(super) fn clear_recording(&mut self, recording: bool) {
        self.bits.clear();
        self.interrupted = false;
        self.check_interruption(recording);
    }

    /// Completed bits in order. Returns `None` if capture lost part of a byte.
    #[must_use]
    pub fn recorded_bits(&self) -> Option<&[bool]> {
        (!self.interrupted).then_some(&self.bits)
    }

    /// Check the clock and bit cursor before installing deserialized state.
    #[must_use]
    pub fn valid(&self) -> bool {
        self.phase < MASTER_HZ
            && self
                .frame
                .as_ref()
                .is_none_or(|frame| frame.next_bit < FRAME_BITS)
    }

    /// Advance the serializer. The relay and deck gate recording, but the ULA
    /// keeps shifting and signaling transmit-empty with the deck stopped.
    pub(super) fn advance(&mut self, ticks: u64, recording: bool) -> bool {
        self.phase += ticks * BAUD;
        while self.phase >= MASTER_HZ {
            self.phase -= MASTER_HZ;
            let bit = match &mut self.frame {
                None => true, // idle mark, the 2400 Hz leader
                Some(frame) => {
                    let bit = match frame.next_bit {
                        0 => false,
                        9 => true,
                        index => frame.byte & (1 << (index - 1)) != 0,
                    };
                    frame.next_bit += 1;
                    if frame.next_bit == FRAME_BITS {
                        self.frame = None;
                    }
                    bit
                }
            };
            if recording {
                self.bits.push(bit);
            }
        }
        self.frame.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::CassetteOutput;

    #[test]
    fn serializes_a_cuts_frame_and_idle_carrier() {
        let mut output = CassetteOutput::default();
        output.advance(1_667, true);
        output.write(0xA6, true);
        output.advance(16_667, true);
        output.advance(1_667, false);
        assert_eq!(
            output.bits,
            [
                true, // idle mark
                false, false, true, true, false, false, true, false, true, true,
            ],
        );
    }
}
