//! MC6850 transmit data register and serial ULA cassette output.

use serde::{Deserialize, Serialize};

/// 16 MHz oscillator ticks per serial-ULA transmit clock, after the
/// serial processor's divide-by-13 stage and its rate selector
/// (BBC Service Manual §3.5 and Advanced User Guide §20.9).
const CLOCK_DIVIDERS: [u32; 8] = [13, 26, 52, 104, 208, 832, 1664, 3328];
const MAX_RECORDING_BITS: usize = 8 * 1024 * 1024;

/// Transmit registers, clock phase and tape output saved with the BBC runtime.
#[derive(Default, Serialize, Deserialize)]
pub struct SerialOutput {
    holding: Option<u8>,
    frame: u16,
    remaining: u8,
    phase: u32,
    leader: usize,
    active: Option<Vec<bool>>,
    rejected: bool,
    completed: Option<Vec<bool>>,
}

impl SerialOutput {
    pub(super) fn ready(&self) -> bool {
        self.holding.is_none()
    }

    pub(super) fn reset_transmitter(&mut self) {
        // The MOS resets the ACIA after queuing its trailing padding bytes.
        // A partial UART frame has no byte to represent in a standard UEF.
        if let Some(bits) = &mut self.active
            && !self.rejected
            && self.remaining != 0
        {
            let transmitted = 10_u8.saturating_sub(self.remaining);
            bits.truncate(bits.len().saturating_sub(usize::from(transmitted)));
        }
        self.holding = None;
        self.remaining = 0;
        self.phase = 0;
    }

    pub(super) fn write(&mut self, byte: u8) {
        self.holding = Some(byte);
    }

    pub(super) fn tick(&mut self, control: u8, ula: u8, deck_running: bool) {
        let cassette = ula & 0xc0 == 0x80 && deck_running;
        if !cassette {
            if let Some(bits) = self.active.take()
                && !self.rejected
                && self.remaining == 0
                && self.holding.is_none()
            {
                self.completed = Some(bits);
            }
            self.leader = 0;
            self.rejected = false;
        }

        let clock = CLOCK_DIVIDERS[usize::from(ula & 7)];
        let period = match control & 3 {
            0 => clock,
            1 => clock * 16,
            2 => clock * 64,
            // With the ACIA reset, TxD idles high and the cassette ULA
            // continues to emit carrier. Count it in standard CUTS bits.
            _ if cassette => CLOCK_DIVIDERS[5] * 16,
            _ => return,
        };
        if !cassette && self.holding.is_none() && self.remaining == 0 {
            return;
        }
        // A BBC master tick is eight ticks of the serial ULA's 16 MHz clock.
        self.phase = self.phase % period + 8;
        if self.phase < period {
            return;
        }
        self.phase -= period;

        let bit = self.remaining == 0 || self.frame & 1 != 0;
        if self.remaining != 0 {
            self.frame >>= 1;
            self.remaining -= 1;
        }
        if cassette && !self.rejected {
            if let Some(bits) = &mut self.active {
                if bits.len() >= MAX_RECORDING_BITS {
                    self.rejected = true;
                } else {
                    bits.push(bit);
                }
            } else if self.remaining == 0 && self.holding.is_some() {
                // The idle mark ends at the same edge that loads the first frame.
                self.active = Some(vec![true; self.leader.min(MAX_RECORDING_BITS - 1) + 1]);
            } else {
                self.leader = (self.leader + 1).min(MAX_RECORDING_BITS - 1);
            }
        }

        // A data-register transfer frees TDRE while the frame shifts out.
        if self.remaining == 0 && control & 3 != 3 {
            if control & 0x60 == 0x60 {
                // Break holds TxD low until the control word changes.
                self.rejected |= cassette;
                self.frame = 0;
                self.remaining = 1;
            } else if let Some(byte) = self.holding.take() {
                // Cassette export covers 1200 baud, 8N1. The MOS may reset
                // the ACIA between the run-in and the payload, while idle.
                if cassette {
                    self.rejected |= !matches!((ula & 7, control & 0x1f), (5, 0x15) | (4, 0x16));
                }
                (self.frame, self.remaining) = transmit_frame(byte, control);
            }
        }
    }

    /// Standard-rate serial bits from the most recent complete recording.
    pub fn completed(&self) -> Option<&[bool]> {
        if self.active.is_some() || self.rejected {
            return None;
        }
        self.completed.as_deref()
    }
}

fn transmit_frame(byte: u8, control: u8) -> (u16, u8) {
    let format = (control >> 2) & 7;
    let (data_bits, parity, stop_bits) = match format {
        0 => (7, Some(false), 2),
        1 => (7, Some(true), 2),
        2 => (7, Some(false), 1),
        3 => (7, Some(true), 1),
        4 => (8, None, 2),
        5 => (8, None, 1),
        6 => (8, Some(false), 1),
        _ => (8, Some(true), 1),
    };
    let data = u16::from(byte) & ((1 << data_bits) - 1);
    let mut frame = data << 1;
    let mut length = 1 + data_bits;
    if let Some(odd) = parity {
        frame |= u16::from((data.count_ones() % 2 != 0) ^ odd) << length;
        length += 1;
    }
    frame |= ((1 << stop_bits) - 1) << length;
    (frame, length + stop_bits)
}

#[cfg(test)]
mod tests {
    use super::SerialOutput;

    #[test]
    fn data_register_empties_on_the_serial_clock_and_the_bits_reach_the_tape() {
        let mut output = SerialOutput::default();
        output.write(0xa3);
        for _ in 0..1663 {
            output.tick(0x35, 0x85, true);
        }
        assert!(!output.ready());
        output.tick(0x35, 0x85, true);
        assert!(output.ready());
        assert!(output.completed().is_none());

        for _ in 0..16_640 {
            output.tick(0x35, 0x85, true);
        }
        output.reset_transmitter();
        output.tick(0x03, 0x05, true);
        assert_eq!(
            output.completed(),
            Some(
                [
                    true, false, true, true, false, false, false, true, false, true, true
                ]
                .as_slice()
            )
        );
    }

    #[test]
    fn serial_port_writes_never_record_to_the_cassette_even_with_the_relay_on() {
        let mut output = SerialOutput::default();
        output.write(0xa3);
        for _ in 0..20_000 {
            output.tick(0x35, 0xc5, true);
        }
        assert!(output.ready());
        output.tick(0x15, 0x05, true);
        assert!(output.completed().is_none());
    }
}
