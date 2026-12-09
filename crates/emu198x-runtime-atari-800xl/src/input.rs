//! Atari 800XL keyboard input mapping.
//!
//! Unlike a scanned key matrix, the Atari keyboard is read by POKEY, which
//! presents a single KBCODE register (bits 0-5 = key, bit 6 = Shift, bit 7 =
//! Ctrl) plus a keyboard interrupt. So a host key name maps to one complete
//! scan code, with Shift baked in only for the shifted *symbols*. The OS
//! converts KBCODE to ATASCII, applying SHFLOK (the caps-lock shadow) to set
//! letter case — so letters arrive uppercase on a freshly-booted machine,
//! which is the normal Atari BASIC experience, and both `"A"` and `"a"` map
//! to the same shift-less code.
//!
//! Scan codes are taken from the OS keyboard table (XL OS ROM, $FB51): the
//! unshifted table for the base codes, the shift table for the shifted
//! symbols. Key names are single characters (the literal character to type)
//! plus a few multi-letter names for non-printing keys.

use crate::machine::Atari800xlMachine as Atari800xl;
use emu198x_shell::InputEvent;

/// Shift modifier bit in a POKEY scan code. Bit 6, not bit 7 — bit 7 is
/// Control, and sending a shifted symbol with it set asks the OS for the
/// Control version of the key instead. Some of those are commands: `Ctrl-1`
/// freezes the display, so one mis-sent `!` swallows everything typed after
/// it.
const SHIFT: u8 = 0x40;

/// Host-side mirror of the P0 joystick directions, fire trigger, and the
/// three console keys (Start / Select / Option), re-applied via the
/// machine's full-state setters on every event.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ControllerCache {
    up: bool,
    down: bool,
    left: bool,
    right: bool,
    fire: bool,
    start: bool,
    select: bool,
    option: bool,
}

impl ControllerCache {
    fn apply(self, machine: &mut Atari800xl) {
        machine.set_joystick(self.up, self.down, self.left, self.right);
        machine.set_fire(self.fire);
        machine.set_console_keys(self.start, self.select, self.option);
    }

    /// Records a digital control by name. Returns `true` when the name
    /// mapped to a joystick / fire / console control.
    fn set_control(&mut self, name: &str, pressed: bool) -> bool {
        match name {
            "up" | "arrowup" => self.up = pressed,
            "down" | "arrowdown" => self.down = pressed,
            "left" | "arrowleft" => self.left = pressed,
            "right" | "arrowright" => self.right = pressed,
            "fire" | "fire1" | "button" => self.fire = pressed,
            "start" => self.start = pressed,
            "select" => self.select = pressed,
            "option" => self.option = pressed,
            _ => return false,
        }
        true
    }
}

/// Apply one host input event. `Key` presses latch a POKEY scan code and
/// raise the keyboard interrupt; releases clear the "key down" status.
/// `Button` (and arrow / fire / console names arriving as `Key`) drive the
/// P0 joystick, fire trigger, and console keys. The second joystick port
/// and the POKEY paddle pots are not yet exposed by `emu198x-machine-atari-800xl`;
/// wiring them is deferred.
pub(crate) fn apply_input_event(
    machine: &mut Atari800xl,
    cache: &mut ControllerCache,
    event: &InputEvent,
) {
    match event {
        InputEvent::Key { name, pressed } => {
            if let Some(code) = key_scancode(name.as_ref()) {
                if *pressed {
                    machine.press_key(code);
                } else {
                    machine.release_key();
                }
            } else {
                // Not a keyboard key — try it as a joystick / console name.
                apply_digital(machine, cache, &name.to_ascii_lowercase(), *pressed);
            }
        }
        InputEvent::Button { name, pressed, .. } => {
            apply_digital(machine, cache, &name.to_ascii_lowercase(), *pressed);
        }
        _ => {}
    }
}

/// Record a digital control by name and, if it mapped, push the whole
/// controller state to the machine.
fn apply_digital(machine: &mut Atari800xl, cache: &mut ControllerCache, name: &str, pressed: bool) {
    if cache.set_control(name, pressed) {
        cache.apply(machine);
    }
}

/// Map a host key name to a complete POKEY scan code (with Shift baked in).
/// Single-character names are the literal character to type; multi-letter
/// names cover the non-printing keys. Returns `None` for unmapped names.
fn key_scancode(name: &str) -> Option<u8> {
    // Non-printing keys (case-insensitive).
    match name.to_ascii_lowercase().as_str() {
        "return" | "enter" => return Some(0x0C),
        "space" => return Some(0x21),
        "esc" | "escape" => return Some(0x1C),
        "tab" => return Some(0x2C),
        "delete" | "backspace" | "del" => return Some(0x34),
        "caps" | "capslower" => return Some(0x3C),
        _ => {}
    }
    // Printing characters: exactly one char.
    let mut chars = name.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None; // multi-char name we don't recognise
    }
    char_scancode(c)
}

/// POKEY scan code for a single printable character, Shift baked in where the
/// character lives in the shift table.
fn char_scancode(c: char) -> Option<u8> {
    // Letters carry no Shift: the OS applies SHFLOK (caps lock) to set the
    // case, so the bare key code is correct for both `a` and `A`. On a
    // freshly-booted machine caps lock is on, so letters arrive uppercase —
    // which is what Atari BASIC keywords need. (Pressing Shift with a letter
    // would *invert* the lock and yield lowercase, so we never do it here.)
    if c.is_ascii_alphabetic() {
        return letter_scancode(c.to_ascii_lowercase());
    }
    Some(match c {
        '0' => 0x32,
        '1' => 0x1F,
        '2' => 0x1E,
        '3' => 0x1A,
        '4' => 0x18,
        '5' => 0x1D,
        '6' => 0x1B,
        '7' => 0x33,
        '8' => 0x35,
        '9' => 0x30,
        // Unshifted symbols.
        ';' => 0x02,
        '+' => 0x06,
        '*' => 0x07,
        '-' => 0x0E,
        '=' => 0x0F,
        ',' => 0x20,
        ' ' => 0x21,
        '.' => 0x22,
        '/' => 0x26,
        '<' => 0x36,
        '>' => 0x37,
        // Shifted symbols (base code + Shift).
        ':' => 0x02 | SHIFT,
        '\\' => 0x06 | SHIFT,
        '^' => 0x07 | SHIFT,
        '_' => 0x0E | SHIFT,
        '|' => 0x0F | SHIFT,
        '[' => 0x20 | SHIFT,
        ']' => 0x22 | SHIFT,
        '?' => 0x26 | SHIFT,
        '$' => 0x18 | SHIFT,
        '#' => 0x1A | SHIFT,
        '&' => 0x1B | SHIFT,
        '%' => 0x1D | SHIFT,
        '"' => 0x1E | SHIFT,
        '!' => 0x1F | SHIFT,
        '(' => 0x30 | SHIFT,
        ')' => 0x32 | SHIFT,
        '\'' => 0x33 | SHIFT,
        '@' => 0x35 | SHIFT,
        '}' => 0x36 | SHIFT,
        _ => return None,
    })
}

/// Base scan code for a lowercase letter (XL OS unshifted keyboard table).
fn letter_scancode(c: char) -> Option<u8> {
    Some(match c {
        'a' => 0x3F,
        'b' => 0x15,
        'c' => 0x12,
        'd' => 0x3A,
        'e' => 0x2A,
        'f' => 0x38,
        'g' => 0x3D,
        'h' => 0x39,
        'i' => 0x0D,
        'j' => 0x01,
        'k' => 0x05,
        'l' => 0x00,
        'm' => 0x25,
        'n' => 0x23,
        'o' => 0x08,
        'p' => 0x0A,
        'q' => 0x2F,
        'r' => 0x28,
        's' => 0x3E,
        't' => 0x2D,
        'u' => 0x0B,
        'v' => 0x10,
        'w' => 0x2E,
        'x' => 0x16,
        'y' => 0x2B,
        'z' => 0x17,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{ControllerCache, SHIFT, char_scancode, key_scancode};

    #[test]
    fn controller_maps_joystick_fire_and_console() {
        let mut cache = ControllerCache::default();
        assert!(cache.set_control("up", true));
        assert!(cache.up);
        assert!(cache.set_control("arrowright", true));
        assert!(cache.right);
        assert!(cache.set_control("fire", true));
        assert!(cache.fire);
        assert!(cache.set_control("select", true));
        assert!(cache.select);
        assert!(cache.set_control("up", false));
        assert!(!cache.up);
        // Names that aren't controls are rejected (so `Key` falls back to the
        // keyboard table instead).
        assert!(!cache.set_control("a", true));
        assert!(!cache.set_control("return", true));
    }

    #[test]
    fn letters_use_bare_code_regardless_of_case() {
        // Case is set by the machine's caps-lock (SHFLOK), not the Shift bit,
        // so both cases of a letter share the same shift-less scan code.
        assert_eq!(char_scancode('a'), Some(0x3F));
        assert_eq!(char_scancode('A'), Some(0x3F));
        assert_eq!(char_scancode('z'), Some(0x17));
        assert_eq!(char_scancode('Z'), Some(0x17));
    }

    #[test]
    fn digits_and_unshifted_symbols() {
        assert_eq!(char_scancode('0'), Some(0x32));
        assert_eq!(char_scancode('7'), Some(0x33));
        assert_eq!(char_scancode('*'), Some(0x07));
        assert_eq!(char_scancode(' '), Some(0x21));
    }

    /// Written against the hardware's own bit numbering rather than against
    /// `SHIFT`, so the constant cannot quietly define itself as correct. In
    /// KBCODE, bit 6 is Shift and bit 7 is Control; setting bit 7 asks the OS
    /// for the Control version of the key, which for several of these is a
    /// command rather than a character.
    #[test]
    fn shifted_symbols_set_kbcode_bit_six_and_leave_bit_seven_clear() {
        for (ch, base) in [('"', 0x1E), ('!', 0x1F), ('?', 0x26), ('(', 0x30)] {
            let code = char_scancode(ch).expect("mapped");
            assert_eq!(code & 0x3F, base, "{ch} scan code");
            assert_eq!(code & 0x40, 0x40, "{ch} must set the Shift bit");
            assert_eq!(code & 0x80, 0x00, "{ch} must leave the Control bit clear");
        }
        assert_eq!(SHIFT, 0x40);
    }

    #[test]
    fn named_keys() {
        assert_eq!(key_scancode("Return"), Some(0x0C));
        assert_eq!(key_scancode("ENTER"), Some(0x0C));
        assert_eq!(key_scancode("space"), Some(0x21));
        assert_eq!(key_scancode("Esc"), Some(0x1C));
        assert_eq!(key_scancode("Delete"), Some(0x34));
    }

    #[test]
    fn single_char_names_round_trip() {
        assert_eq!(key_scancode("A"), Some(0x3F));
        assert_eq!(key_scancode("5"), Some(0x1D));
        assert_eq!(key_scancode("unknownlongname"), None);
        assert_eq!(key_scancode("`"), None);
    }
}
