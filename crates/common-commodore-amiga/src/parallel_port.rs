//! The parallel port: the lines between the two CIAs and whatever is plugged
//! in.
//!
//! The *Amiga Hardware Reference Manual* (third edition, appendices E and F)
//! gives the wiring, and the *A500 System Schematics* (Commodore, 1989, sheet
//! 6 of 9) the resistors:
//!
//! | Connector | CIA pin | With nothing plugged in |
//! |-----------|---------|-------------------------|
//! | Data 0 to 7 | CIA-A PB0 to PB7 | high: the 8520's own pull-ups |
//! | `DRDY*` or `STROBE*` | CIA-A `PC*` | an output |
//! | `ACK*` | CIA-A `FLAG*` | high, by a resistor, so it never falls |
//! | `BUSY` | CIA-B PA0 | high: the 8520's own pull-up |
//! | `POUT` | CIA-B PA1 | high, the same way |
//! | `SEL` | CIA-B PA2 | high, the same way |
//! | `RESET*` | none: the board's reset line | an output |
//!
//! `BUSY` and `POUT` also reach CIA-B's serial pins, which nothing here
//! drives.

use crate::ParallelJoysticks;

/// CIA-B port A bit of the BUSY line.
pub(crate) const BUSY: u8 = 1 << 0;
/// CIA-B port A bit of the POUT (paper out) line.
pub(crate) const POUT: u8 = 1 << 1;
/// CIA-B port A bit of the SEL line.
pub(crate) const SEL: u8 = 1 << 2;

/// Counts of the E clock from an access to CIA-A port B until `DRDY*` falls.
///
/// The manual says "PC will go low on the third cycle after a port B access",
/// and its timing table that data is set up 4.3 to 5.3 microseconds before
/// `DRDY*` falls. An access ends four system clocks before the next count, so
/// the fourth count falls 34 clocks after it: 4.8 microseconds.
const DATA_READY_DELAY: u8 = 4;

/// The bytes a second the printer takes, from the *Service Manual MPS 1230*
/// (Commodore, 1989, appendix C): "Transfer rate: 5 kbytes/sec".
const PRINTER_BYTES_PER_SECOND: u64 = 5_000;

/// A Centronics printer that takes every byte strobed into it.
///
/// It raises BUSY as it takes a byte. When it is ready for the next, it drops
/// BUSY and pulses `ACK*`. It is selected and has paper unless it is offline.
#[derive(Debug, Clone, Default)]
struct Printer {
    /// Counts of the E clock until the byte in hand is acknowledged. Zero
    /// when ready.
    busy: u16,
    offline: bool,
    printed: Vec<u8>,
}

#[derive(Debug, Clone)]
enum Device {
    Joysticks(ParallelJoysticks),
    Printer(Printer),
}

/// The part of a printer's handshake that a saved state keeps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PrinterHandshake {
    /// Strobes on their way out of CIA-A.
    strobes: u8,
    /// Counts of the E clock until the printer acknowledges the byte in hand.
    busy: u16,
}

/// The parallel port and the one device in it.
#[derive(Debug, Clone, Default)]
pub struct ParallelPort {
    /// Accesses to port B on their way to `DRDY*`. Each moves down a bit every
    /// count of the E clock, and `DRDY*` is low while one is in bit 0.
    strobes: u8,
    device: Option<Device>,
}

impl ParallelPort {
    /// CIA-A port B was read or written, which strobes `DRDY*`.
    pub fn port_b_accessed(&mut self) {
        self.strobes |= 1 << DATA_READY_DELAY;
    }

    /// Whether `DRDY*`, CIA-A's `PC*` pin, is low.
    #[must_use]
    pub fn data_ready(&self) -> bool {
        self.strobes & 1 != 0
    }

    /// Whether the next count of the E clock can change anything.
    #[must_use]
    pub fn needs_clock(&self) -> bool {
        self.strobes != 0 || matches!(&self.device, Some(Device::Printer(p)) if p.busy != 0)
    }

    /// One count of the E clock, with the levels on the data lines. Returns
    /// whether the device pulled `ACK*` low.
    pub fn clock(&mut self, data: u8, e_clock_hz: u64) -> bool {
        self.strobes >>= 1;
        let Some(Device::Printer(printer)) = &mut self.device else {
            return false;
        };
        let acknowledged = printer.busy == 1;
        printer.busy = printer.busy.saturating_sub(1);
        // A busy printer is "unable to receive data" (MPS 1230 manual).
        if self.strobes & 1 != 0 && printer.busy == 0 && !printer.offline {
            printer.printed.push(data);
            printer.busy = e_clock_hz
                .div_ceil(PRINTER_BYTES_PER_SECOND)
                .try_into()
                .unwrap_or(u16::MAX);
        }
        acknowledged && !printer.offline
    }

    /// The board's reset line, which the connector carries. A printer forgets
    /// the byte in hand; what it has printed stays on the paper.
    pub fn reset(&mut self) {
        self.strobes = 0;
        if let Some(Device::Printer(printer)) = &mut self.device {
            printer.busy = 0;
        }
    }

    /// The levels the device puts on the data lines, CIA-A port B.
    #[must_use]
    pub fn data_lines(&self) -> u8 {
        match &self.device {
            Some(Device::Joysticks(joysticks)) => joysticks.data_lines(),
            Some(Device::Printer(_)) | None => 0xFF,
        }
    }

    /// The levels the device leaves on CIA-B port A. Lines the port does not
    /// carry stay high.
    #[must_use]
    pub fn control_lines(&self) -> u8 {
        match &self.device {
            Some(Device::Joysticks(joysticks)) => joysticks.control_lines(),
            Some(Device::Printer(printer)) => {
                let mut low = POUT;
                if printer.offline {
                    low |= SEL;
                } else if printer.busy == 0 {
                    low |= BUSY;
                }
                !low
            }
            None => 0xFF,
        }
    }

    /// The four-player adapter, when it is plugged in.
    #[must_use]
    pub fn joysticks(&self) -> Option<ParallelJoysticks> {
        match &self.device {
            Some(Device::Joysticks(joysticks)) => Some(*joysticks),
            _ => None,
        }
    }

    /// The same, to move its switches.
    pub fn joysticks_mut(&mut self) -> Option<&mut ParallelJoysticks> {
        match &mut self.device {
            Some(Device::Joysticks(joysticks)) => Some(joysticks),
            _ => None,
        }
    }

    /// Plug in the four-player adapter in place of anything else, or with
    /// `None` unplug it and leave anything else alone.
    pub fn set_joysticks(&mut self, joysticks: Option<ParallelJoysticks>) {
        if let Some(joysticks) = joysticks {
            self.device = Some(Device::Joysticks(joysticks));
        } else if self.joysticks().is_some() {
            self.device = None;
        }
    }

    /// Plug in a printer, in place of anything else.
    pub fn connect_printer(&mut self) {
        self.device = Some(Device::Printer(Printer::default()));
    }

    /// Unplug whatever is in the port.
    pub fn unplug(&mut self) {
        self.device = None;
    }

    /// Turn the printer off line, or back on. Off line it is busy, not
    /// selected, and takes nothing.
    pub fn set_printer_offline(&mut self, offline: bool) {
        if let Some(Device::Printer(printer)) = &mut self.device {
            printer.offline = offline;
        }
    }

    /// Take the bytes printed since the last call.
    pub fn take_printed(&mut self) -> Vec<u8> {
        match &mut self.device {
            Some(Device::Printer(printer)) => std::mem::take(&mut printer.printed),
            _ => Vec::new(),
        }
    }

    /// The printer's place in its handshake, when one is plugged in.
    #[must_use]
    pub fn printer_handshake(&self) -> Option<PrinterHandshake> {
        match &self.device {
            Some(Device::Printer(printer)) => Some(PrinterHandshake {
                strobes: self.strobes,
                busy: printer.busy,
            }),
            _ => None,
        }
    }

    /// Put a printer back where [`Self::printer_handshake`] found it. Does
    /// nothing without a printer.
    pub fn restore_printer_handshake(&mut self, handshake: PrinterHandshake) {
        if let Some(Device::Printer(printer)) = &mut self.device {
            self.strobes = handshake.strobes;
            printer.busy = handshake.busy;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const E_CLOCK_HZ: u64 = 709_379;

    fn clock_until_acknowledged(port: &mut ParallelPort) -> u32 {
        (1..1_000)
            .find(|_| port.clock(0x00, E_CLOCK_HZ))
            .expect("the printer acknowledges")
    }

    #[test]
    fn a_strobe_with_nothing_plugged_in_goes_nowhere() {
        let mut port = ParallelPort::default();
        port.port_b_accessed();
        let low: Vec<u32> = (1..10)
            .filter(|_| {
                assert!(!port.clock(0x41, E_CLOCK_HZ));
                port.data_ready()
            })
            .collect();
        assert_eq!(low, [4], "one cycle, on the fourth count");
        assert!(!port.needs_clock());
        assert_eq!((port.data_lines(), port.control_lines()), (0xFF, 0xFF));
        assert!(port.take_printed().is_empty());
    }

    #[test]
    fn a_printer_is_busy_from_the_strobe_to_the_acknowledge() {
        let mut port = ParallelPort::default();
        port.connect_printer();
        assert_eq!(port.control_lines(), 0xFC, "ready, selected, paper in");
        port.port_b_accessed();
        for _ in 0..3 {
            assert!(!port.clock(0x41, E_CLOCK_HZ));
            assert_eq!(port.control_lines(), 0xFC, "not strobed yet");
        }
        assert!(!port.clock(0x41, E_CLOCK_HZ));
        assert_eq!(port.control_lines(), 0xFD, "busy");

        // A byte strobed into a busy printer is lost.
        port.port_b_accessed();
        // 200 microseconds of a 709,379 Hz clock.
        assert_eq!(clock_until_acknowledged(&mut port), 142);
        assert_eq!(port.control_lines(), 0xFC, "ready as it acknowledges");
        assert_eq!(port.take_printed(), b"A");
        assert!(port.take_printed().is_empty());
        assert!(!port.needs_clock());
    }

    #[test]
    fn a_reset_forgets_the_byte_in_hand_but_not_the_paper() {
        let mut port = ParallelPort::default();
        port.connect_printer();
        port.port_b_accessed();
        for _ in 0..4 {
            port.clock(0x42, E_CLOCK_HZ);
        }
        port.reset();
        assert!(!port.needs_clock());
        assert_eq!(port.control_lines(), 0xFC);
        assert_eq!(port.take_printed(), b"B");
    }

    #[test]
    fn an_offline_printer_takes_nothing() {
        let mut port = ParallelPort::default();
        port.connect_printer();
        port.set_printer_offline(true);
        assert_eq!(port.control_lines(), 0xF9, "busy and not selected");
        port.port_b_accessed();
        for _ in 0..200 {
            assert!(!port.clock(0x43, E_CLOCK_HZ));
        }
        assert!(port.take_printed().is_empty());
    }

    #[test]
    fn one_device_fits_at_a_time() {
        let mut port = ParallelPort::default();
        port.connect_printer();
        port.set_joysticks(None);
        assert!(port.printer_handshake().is_some(), "the printer stays");
        port.set_joysticks(Some(ParallelJoysticks::default()));
        assert!(port.printer_handshake().is_none());
        port.connect_printer();
        assert!(port.joysticks().is_none());
    }
}
