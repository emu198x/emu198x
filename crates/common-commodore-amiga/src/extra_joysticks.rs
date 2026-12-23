//! Joysticks beyond the one in control port 2.
//!
//! Commodore published the wiring of the four-player adapter in *Amiga Mail*
//! volume II, "Four Can Play: Supporting Parallel Port Joysticks" by Chris
//! Ludwig. It joins two one-button joysticks to the parallel port and needs
//! no power. A closed switch grounds its line:
//!
//! | Line | CIA pin | Switch |
//! |------|---------|--------|
//! | Data 0 to 3 | CIA-A PB0 to PB3 | joystick 3 up, down, left, right |
//! | Data 4 to 7 | CIA-A PB4 to PB7 | joystick 4 up, down, left, right |
//! | SEL | CIA-B PA2 | joystick 3 fire |
//! | BUSY | CIA-B PA0 | joystick 4 fire |

/// CIA-B port A bit of the parallel port's BUSY line.
const BUSY: u8 = 1 << 0;
/// CIA-B port A bit of the parallel port's SEL line.
const SEL: u8 = 1 << 2;

/// The switches of one joystick on the adapter.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Switches {
    up: bool,
    down: bool,
    left: bool,
    right: bool,
    fire: bool,
}

impl Switches {
    fn set_control(&mut self, name: &str, pressed: bool) -> bool {
        match name.to_ascii_lowercase().as_str() {
            "up" => self.up = pressed,
            "down" => self.down = pressed,
            "left" => self.left = pressed,
            "right" => self.right = pressed,
            "fire" | "button" | "button1" => self.fire = pressed,
            _ => return false,
        }
        true
    }

    /// Closed direction switches, one bit each from bit 0.
    fn directions(self) -> u8 {
        u8::from(self.up)
            | u8::from(self.down) << 1
            | u8::from(self.left) << 2
            | u8::from(self.right) << 3
    }
}

/// Joysticks 3 and 4, on a four-player adapter in the parallel port.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ParallelJoysticks {
    joystick3: Switches,
    joystick4: Switches,
}

impl ParallelJoysticks {
    /// Set one control of joystick 3 or 4. Returns `false` for any other
    /// joystick, or a control the adapter does not wire.
    pub fn set_control(&mut self, joystick: u8, name: &str, pressed: bool) -> bool {
        match joystick {
            3 => self.joystick3.set_control(name, pressed),
            4 => self.joystick4.set_control(name, pressed),
            _ => false,
        }
    }

    /// The levels the adapter puts on the data lines, CIA-A port B.
    #[must_use]
    pub fn data_lines(self) -> u8 {
        !(self.joystick3.directions() | self.joystick4.directions() << 4)
    }

    /// The levels the adapter leaves on CIA-B port A. Lines it does not wire
    /// stay high.
    #[must_use]
    pub fn control_lines(self) -> u8 {
        let mut lines = 0xFF;
        if self.joystick3.fire {
            lines &= !SEL;
        }
        if self.joystick4.fire {
            lines &= !BUSY;
        }
        lines
    }
}

/// What a saved state holds for these joysticks. The machine payload has no
/// room for them, so they travel in the runtime envelope's tail.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ExtraJoysticks {
    /// Control port 1's joystick: up, down, left, right, then its three fire
    /// buttons.
    pub control_port_1: [bool; 7],
    /// The parallel port adapter, when one is fitted.
    pub parallel: Option<ParallelJoysticks>,
}

#[cfg(test)]
mod tests {
    use super::ParallelJoysticks;

    /// Every row of Commodore's wiring table pulls its own line low and no
    /// other.
    #[test]
    fn each_switch_grounds_the_line_commodore_published() {
        for (joystick, control, data, lines) in [
            (3, "up", 0xFE, 0xFF),
            (3, "down", 0xFD, 0xFF),
            (3, "left", 0xFB, 0xFF),
            (3, "right", 0xF7, 0xFF),
            (3, "fire", 0xFF, 0xFB),
            (4, "up", 0xEF, 0xFF),
            (4, "down", 0xDF, 0xFF),
            (4, "left", 0xBF, 0xFF),
            (4, "right", 0x7F, 0xFF),
            (4, "fire", 0xFF, 0xFE),
        ] {
            let mut adapter = ParallelJoysticks::default();
            assert!(adapter.set_control(joystick, control, true));
            assert_eq!(adapter.data_lines(), data, "joystick {joystick} {control}");
            assert_eq!(
                adapter.control_lines(),
                lines,
                "joystick {joystick} {control}"
            );
            assert!(adapter.set_control(joystick, control, false));
            assert_eq!(adapter, ParallelJoysticks::default());
        }
    }

    #[test]
    fn the_adapter_wires_two_joysticks_with_one_button() {
        let mut adapter = ParallelJoysticks::default();
        assert!(!adapter.set_control(3, "button2", true));
        assert!(!adapter.set_control(2, "up", true));
        assert!(!adapter.set_control(5, "up", true));
        assert_eq!(adapter, ParallelJoysticks::default());
    }
}
