//! Interactive UI mode — the default when no automation flag is present.
//!
//! The Amstrad CPC's first native window, on the shared `emu198x-ui` harness:
//! wgpu video with `raw`/`lcd`/`crt` filters and the keyboard routed through
//! the harness's general-keyboard path ([`UiSystem::map_keys`]). Compiled only
//! with the `ui` Cargo feature; the shared launcher opens the window when no
//! automation flag is given.
//!
//! The CPC's joystick is not a separate device: it is row 9 of the keyboard
//! matrix, which is why a gamepad here maps to the same key names the keyboard
//! path uses rather than to a controller mirror.

use std::time::Duration;

use emu198x_common_amstrad_cpc::{FB_HEIGHT, FB_WIDTH};
use emu198x_runtime_amstrad_cpc::AmstradCpcRuntime;
use emu198x_ui::launch::UiApp;
use emu198x_ui::{ButtonInputMap, ButtonTarget, HostControl, KeyCode, UiSystem};

use crate::app::{Cpc, FRAME_TICKS_PAL};

const DEFAULT_SCALE: u32 = 2;

/// 64 x 312 microseconds is 19,968 µs, so ~50.08 Hz — the CPC's actual
/// refresh rather than a round 50.
const PAL_FRAME_HZ: f64 = 1_000_000.0 / (64.0 * 312.0);

/// Joystick 0, which on a CPC is row 9 of the keyboard matrix. The names are
/// the ones `emu198x-runtime-amstrad-cpc`'s input layer resolves.
const CPC_BUTTON_MAP: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::Up, ButtonTarget::new(1, "joyup")),
    (HostControl::Down, ButtonTarget::new(1, "joydown")),
    (HostControl::Left, ButtonTarget::new(1, "joyleft")),
    (HostControl::Right, ButtonTarget::new(1, "joyright")),
    (HostControl::South, ButtonTarget::new(1, "joyfire1")),
    (HostControl::East, ButtonTarget::new(1, "joyfire2")),
]);

/// The CPC family as a [`UiSystem`] for the shared harness. A
/// hard reset rebuilds the machine from the firmware the runtime holds, and
/// keeps the cassette in the deck.
pub struct CpcSystem;

impl UiApp for Cpc {
    type System = CpcSystem;

    fn ui_system(&self) -> CpcSystem {
        CpcSystem
    }
}

impl UiSystem for CpcSystem {
    type Runtime = AmstradCpcRuntime;

    fn window_title(&self) -> String {
        "Emu198x Amstrad CPC".to_owned()
    }

    fn default_scale(&self) -> u32 {
        DEFAULT_SCALE
    }

    /// The beam locks to the CRTC's sync pulses, so a partial frame can hold a
    /// half-drawn picture; advance whole frames.
    fn input_slices_per_frame(&self) -> u32 {
        1
    }

    fn framebuffer_size(&self, runtime: &Self::Runtime) -> (u32, u32) {
        runtime.machine().map_or((FB_WIDTH, FB_HEIGHT), |machine| {
            (machine.framebuffer_width(), machine.framebuffer_height())
        })
    }

    fn frame_ticks(&self, _runtime: &Self::Runtime) -> u64 {
        FRAME_TICKS_PAL
    }

    fn frame_duration(&self, _runtime: &Self::Runtime) -> Duration {
        Duration::from_secs_f64(1.0 / PAL_FRAME_HZ)
    }

    fn button_map(&self) -> &'static ButtonInputMap {
        &CPC_BUTTON_MAP
    }

    fn map_keys(&self, code: KeyCode) -> Option<&'static [&'static str]> {
        map_cpc_keys(code)
    }
}

/// Map a physical host key to its CPC key name, as
/// `emu198x-runtime-amstrad-cpc`'s `key_for_name` resolves them.
///
/// Only the unshifted legends are mapped: the harness reports Shift as its own
/// key, so a host `Shift+1` arrives as `shift` plus `1` and the matrix does
/// the rest — exactly as the hardware does. Host Escape and Tab
/// each reach their own CPC key.
fn map_cpc_keys(code: KeyCode) -> Option<&'static [&'static str]> {
    Some(match code {
        KeyCode::KeyA => &["a"],
        KeyCode::KeyB => &["b"],
        KeyCode::KeyC => &["c"],
        KeyCode::KeyD => &["d"],
        KeyCode::KeyE => &["e"],
        KeyCode::KeyF => &["f"],
        KeyCode::KeyG => &["g"],
        KeyCode::KeyH => &["h"],
        KeyCode::KeyI => &["i"],
        KeyCode::KeyJ => &["j"],
        KeyCode::KeyK => &["k"],
        KeyCode::KeyL => &["l"],
        KeyCode::KeyM => &["m"],
        KeyCode::KeyN => &["n"],
        KeyCode::KeyO => &["o"],
        KeyCode::KeyP => &["p"],
        KeyCode::KeyQ => &["q"],
        KeyCode::KeyR => &["r"],
        KeyCode::KeyS => &["s"],
        KeyCode::KeyT => &["t"],
        KeyCode::KeyU => &["u"],
        KeyCode::KeyV => &["v"],
        KeyCode::KeyW => &["w"],
        KeyCode::KeyX => &["x"],
        KeyCode::KeyY => &["y"],
        KeyCode::KeyZ => &["z"],
        KeyCode::Digit0 => &["0"],
        KeyCode::Digit1 => &["1"],
        KeyCode::Digit2 => &["2"],
        KeyCode::Digit3 => &["3"],
        KeyCode::Digit4 => &["4"],
        KeyCode::Digit5 => &["5"],
        KeyCode::Digit6 => &["6"],
        KeyCode::Digit7 => &["7"],
        KeyCode::Digit8 => &["8"],
        KeyCode::Digit9 => &["9"],
        KeyCode::Minus => &["-"],
        KeyCode::Equal => &["^"],
        KeyCode::BracketLeft => &["@"],
        KeyCode::BracketRight => &["["],
        KeyCode::Backslash => &["]"],
        KeyCode::Semicolon => &[";"],
        KeyCode::Quote => &[":"],
        KeyCode::Comma => &[","],
        KeyCode::Period => &["."],
        KeyCode::Slash => &["/"],
        KeyCode::Backquote => &["\\"],
        KeyCode::Space => &["space"],
        KeyCode::Escape => &["escape"],
        KeyCode::Enter => &["return"],
        KeyCode::NumpadEnter => &["enter"],
        KeyCode::Backspace | KeyCode::Delete => &["del"],
        KeyCode::ShiftLeft | KeyCode::ShiftRight => &["shift"],
        KeyCode::ControlLeft | KeyCode::ControlRight => &["control"],
        KeyCode::CapsLock => &["capslock"],
        KeyCode::Tab => &["tab"],
        KeyCode::Home => &["clr"],
        KeyCode::Insert => &["copy"],
        KeyCode::ArrowUp => &["up"],
        KeyCode::ArrowDown => &["down"],
        KeyCode::ArrowLeft => &["left"],
        KeyCode::ArrowRight => &["right"],
        KeyCode::F1 => &["f1"],
        KeyCode::F2 => &["f2"],
        KeyCode::F3 => &["f3"],
        KeyCode::F4 => &["f4"],
        KeyCode::F5 => &["f5"],
        KeyCode::F6 => &["f6"],
        KeyCode::F7 => &["f7"],
        KeyCode::F8 => &["f8"],
        KeyCode::F9 => &["f9"],
        KeyCode::F10 => &["f0"],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_reaches_the_machine_keyboard() {
        assert_eq!(map_cpc_keys(KeyCode::Tab), Some(&["tab"][..]));
        assert_eq!(map_cpc_keys(KeyCode::Escape), Some(&["escape"][..]));
    }
    use emu198x_runtime_amstrad_cpc::key_for_name;

    #[test]
    fn the_window_defaults_to_scale_two() {
        assert_eq!(CpcSystem.default_scale(), DEFAULT_SCALE);
        assert_eq!(DEFAULT_SCALE, 2);
    }

    #[test]
    fn every_mapped_key_name_reaches_a_matrix_cell() {
        // A name the runtime cannot resolve is a key that does nothing, and
        // the input layer drops it without complaint — the failure would only
        // show up as a dead key in the window. Walk the whole KeyCode space so
        // a typo cannot hide in a rarely-pressed key.
        let mut mapped = 0;
        for code in ALL_KEY_CODES {
            let Some(names) = map_cpc_keys(*code) else {
                continue;
            };
            mapped += 1;
            for name in names {
                assert!(
                    key_for_name(name).is_some(),
                    "{code:?} maps to {name:?}, which no matrix cell matches"
                );
            }
        }
        assert!(mapped >= 70, "only {mapped} keys mapped; the table shrank");
    }

    #[test]
    fn the_gamepad_reaches_row_nine() {
        // Joystick 0 is row 9 of the keyboard matrix, not a separate device.
        for name in [
            "joyup", "joydown", "joyleft", "joyright", "joyfire1", "joyfire2",
        ] {
            let (row, _) = key_for_name(name).unwrap_or_else(|| panic!("{name} unmapped"));
            assert_eq!(row, 9, "{name}");
        }
    }

    #[test]
    fn the_frame_budget_matches_the_headless_runner() {
        // One constant for one fact, shared with the headless runner through
        // `app`; the window and the screenshot pipeline cannot disagree about
        // how fast the machine runs.
        assert_eq!(
            CpcSystem.frame_ticks(&AmstradCpcRuntime::blank(
                emu198x_runtime_amstrad_cpc::Model::Cpc464
            )),
            79_872
        );
        // ~50.08 Hz, not a round 50.
        assert!((PAL_FRAME_HZ - 50.08).abs() < 0.01, "{PAL_FRAME_HZ}");
    }

    /// Every `KeyCode` the map could plausibly name. Listed rather than
    /// iterated because `KeyCode` is non-exhaustive.
    const ALL_KEY_CODES: &[KeyCode] = &[
        KeyCode::KeyA,
        KeyCode::KeyB,
        KeyCode::KeyC,
        KeyCode::KeyD,
        KeyCode::KeyE,
        KeyCode::KeyF,
        KeyCode::KeyG,
        KeyCode::KeyH,
        KeyCode::KeyI,
        KeyCode::KeyJ,
        KeyCode::KeyK,
        KeyCode::KeyL,
        KeyCode::KeyM,
        KeyCode::KeyN,
        KeyCode::KeyO,
        KeyCode::KeyP,
        KeyCode::KeyQ,
        KeyCode::KeyR,
        KeyCode::KeyS,
        KeyCode::KeyT,
        KeyCode::KeyU,
        KeyCode::KeyV,
        KeyCode::KeyW,
        KeyCode::KeyX,
        KeyCode::KeyY,
        KeyCode::KeyZ,
        KeyCode::Digit0,
        KeyCode::Digit1,
        KeyCode::Digit2,
        KeyCode::Digit3,
        KeyCode::Digit4,
        KeyCode::Digit5,
        KeyCode::Digit6,
        KeyCode::Digit7,
        KeyCode::Digit8,
        KeyCode::Digit9,
        KeyCode::Minus,
        KeyCode::Equal,
        KeyCode::BracketLeft,
        KeyCode::BracketRight,
        KeyCode::Backslash,
        KeyCode::Semicolon,
        KeyCode::Quote,
        KeyCode::Comma,
        KeyCode::Period,
        KeyCode::Slash,
        KeyCode::Backquote,
        KeyCode::Space,
        KeyCode::Enter,
        KeyCode::NumpadEnter,
        KeyCode::Backspace,
        KeyCode::Delete,
        KeyCode::ShiftLeft,
        KeyCode::ShiftRight,
        KeyCode::ControlLeft,
        KeyCode::ControlRight,
        KeyCode::CapsLock,
        KeyCode::Escape,
        KeyCode::Tab,
        KeyCode::Home,
        KeyCode::Insert,
        KeyCode::ArrowUp,
        KeyCode::ArrowDown,
        KeyCode::ArrowLeft,
        KeyCode::ArrowRight,
        KeyCode::F1,
        KeyCode::F2,
        KeyCode::F3,
        KeyCode::F4,
        KeyCode::F5,
        KeyCode::F6,
        KeyCode::F7,
        KeyCode::F8,
        KeyCode::F9,
        KeyCode::F10,
        // Deliberately unmapped, so the test proves the filter works.
        KeyCode::F11,
        KeyCode::PageUp,
        KeyCode::End,
    ];
}
