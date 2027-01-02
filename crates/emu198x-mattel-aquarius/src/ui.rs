//! Interactive UI mode — the default when no automation flag is present.
//!
//! The Mattel Aquarius's first native window, on the shared `emu198x-ui`
//! harness: wgpu video with `raw`/`lcd`/`crt` filters and input on both of the
//! harness's paths. The Aquarius is a home computer with a hand controller, so
//! it uses the keyboard path ([`UiSystem::map_keys`]) for its 8×6 matrix *and*
//! the console path ([`UiSystem::map_key`] + [`UiSystem::button_map`]) for the
//! Mini Expander hand controller. Arrow keys and Alt aren't on the keyboard
//! matrix, so they fall through to the joystick path without clashing. Compiled
//! only with the `ui` Cargo feature; the shared launcher opens the window
//! when no automation flag is given.

use emu198x_shell::FamilyRuntime;
use std::time::Duration;

use emu198x_runtime_mattel_aquarius::{AquariusRuntime, TAPE_SLOT};
use emu198x_ui::launch::UiApp;
use emu198x_ui::{ButtonInputMap, ButtonTarget, HostControl, KeyCode, MediaEvent, UiSystem};

use crate::app::Aquarius;

const DEFAULT_SCALE: u32 = 3;

/// Player-1 hand controller on the Mini Expander: four disc directions plus the
/// first side button, named as `emu198x-runtime-mattel-aquarius`'s controller mirror
/// expects. A real gamepad reaches these through the same map.
const AQUARIUS_BUTTON_MAP: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::Up, ButtonTarget::new(1, "up")),
    (HostControl::Down, ButtonTarget::new(1, "down")),
    (HostControl::Left, ButtonTarget::new(1, "left")),
    (HostControl::Right, ButtonTarget::new(1, "right")),
    (HostControl::South, ButtonTarget::new(1, "fire")),
    (HostControl::East, ButtonTarget::new(1, "fire")),
]);

/// The Aquarius as a [`UiSystem`] for the shared harness. The regional board is selected at launch;
/// a hard reset rebuilds the machine from the firmware the runtime holds. The
/// cartridge and RAM expansion are fixed at construction.
pub struct AquariusSystem;

impl UiApp for Aquarius {
    type System = AquariusSystem;

    fn ui_system(&self) -> AquariusSystem {
        AquariusSystem
    }
}

impl UiSystem for AquariusSystem {
    type Runtime = AquariusRuntime;

    fn window_title(&self) -> String {
        "Emu198x | Mattel Aquarius".to_owned()
    }

    fn default_scale(&self) -> u32 {
        DEFAULT_SCALE
    }

    // The Aquarius drove a 4:3 TV.

    // The display is CPU-generated; advance whole frames so a slice never
    // captures a half-drawn picture.
    fn input_slices_per_frame(&self) -> u32 {
        1
    }

    fn framebuffer_size(&self, runtime: &Self::Runtime) -> (u32, u32) {
        runtime
            .machine()
            .map(|machine| (machine.framebuffer_width(), machine.framebuffer_height()))
            .unwrap_or((352, 232))
    }

    fn frame_ticks(&self, runtime: &Self::Runtime) -> u64 {
        runtime.native_frame_ticks()
    }

    fn frame_duration(&self, runtime: &Self::Runtime) -> Duration {
        Duration::from_secs_f64(1.0 / runtime.model().machine_region().frame_hz())
    }

    fn tape_export_filter(&self) -> Option<(&'static str, &'static str)> {
        Some(("Aquarius tape recording", "caq"))
    }

    fn export_tape(&self, runtime: &Self::Runtime) -> Result<Vec<u8>, String> {
        runtime.recorded_tape().map_err(|reason| {
            format!(
                "There is no tape recording to export: {reason}. Insert a blank tape, type \
                 CSAVE and a name in quotes, and wait for Ok."
            )
        })
    }

    fn blank_media(&self, slot: &str) -> Option<Vec<u8>> {
        (slot == TAPE_SLOT).then(Vec::new)
    }

    /// A reset leaves the tape in the recorder.
    fn keeps_media(&self, slot: &str, event: MediaEvent) -> bool {
        slot == TAPE_SLOT && event == MediaEvent::Reset
    }

    fn tape_playing(&self, runtime: &Self::Runtime) -> bool {
        let now = runtime.machine().map_or(0, |machine| machine.cpu_tstates());
        runtime.cassette().is_playing(now)
    }

    fn button_map(&self) -> &'static ButtonInputMap {
        &AQUARIUS_BUTTON_MAP
    }

    fn map_key(&self, code: KeyCode) -> Option<HostControl> {
        Some(match code {
            KeyCode::ArrowUp => HostControl::Up,
            KeyCode::ArrowDown => HostControl::Down,
            KeyCode::ArrowLeft => HostControl::Left,
            KeyCode::ArrowRight => HostControl::Right,
            KeyCode::AltLeft | KeyCode::AltRight => HostControl::South,
            _ => return None,
        })
    }

    fn map_keys(&self, code: KeyCode) -> Option<&'static [&'static str]> {
        map_aquarius_keys(code)
    }
}

/// Map a physical host key to its Aquarius key name (matched by
/// `emu198x-runtime-mattel-aquarius`'s `key_to_matrix`). The Aquarius's symbols are
/// Shift/Ctrl-layer combos reached by holding a shift with another key, so only
/// the base keys need mapping here. Arrow and Alt keys are deliberately absent
/// — they drive the hand controller through [`UiSystem::map_key`] instead.
fn map_aquarius_keys(code: KeyCode) -> Option<&'static [&'static str]> {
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
        KeyCode::Space => &["space"],
        KeyCode::Enter | KeyCode::NumpadEnter => &["return"],
        KeyCode::Backspace => &["backspace"],
        KeyCode::Minus => &["-"],
        KeyCode::Equal => &["="],
        KeyCode::Slash => &["/"],
        KeyCode::Semicolon => &[";"],
        KeyCode::Comma => &[","],
        KeyCode::Period => &["."],
        KeyCode::ShiftLeft | KeyCode::ShiftRight => &["shift"],
        KeyCode::ControlLeft | KeyCode::ControlRight => &["ctrl"],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_startup_installs_character_rom_cartridge_and_expansion() {
        let dir = std::env::temp_dir().join(format!("aquarius-ui-media-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("directory");
        let mut app = Aquarius {
            expansion_kb: 32,
            ..Aquarius::default()
        };
        for (id, size, byte) in [
            (emu198x_runtime_mattel_aquarius::BIOS_FIRMWARE_ID, 8192, 0),
            (
                emu198x_runtime_mattel_aquarius::CHAR_FIRMWARE_ID,
                2048,
                0xff,
            ),
        ] {
            let path = dir.join(id);
            std::fs::write(&path, vec![byte; size]).expect("ROM");
            app.firmware.by_id.insert(id.to_owned(), path);
        }
        let cart = dir.join("cart.rom");
        std::fs::write(&cart, vec![0x5a; 8192]).expect("cartridge");
        app.cart = Some(cart.clone());
        let mut runtime = app.build_ui_runtime().expect("window runtime");
        assert_eq!(runtime.expansion_kb(), 32);
        let machine = runtime.machine_mut().expect("machine");
        assert_eq!(machine.peek(0xe000), 0x5a);
        machine.poke(0x4000, 0x42);
        machine.poke(0xbfff, 0xa5);
        assert_eq!(machine.peek(0x4000), 0x42);
        assert_eq!(machine.peek(0xbfff), 0xa5);
        machine.poke(0x3000, 0);
        machine.poke(0x3400, 0xf0);
        machine.run_frame();
        // The border repeats cell zero. Its solid white glyph comes from
        // the character ROM; the all-zero BIOS would render black here.
        assert_eq!(machine.framebuffer()[0], 0xffff_ffff);
        std::fs::remove_file(cart).expect("remove cartridge");
        assert!(app.build_ui_runtime().is_err());
        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    /// Firmware that saves one array: a leader, its mark, a byte and 15 zeros.
    fn saves_an_array() -> Vec<u8> {
        #[rustfmt::skip]
        let mut rom = vec![
            0x31, 0x00, 0x40,       // LD SP,$4000
            0x21, 0x40, 0x00,       // LD HL,$0040
            0x06, 35,               // LD B,35
            0x4E,                   // byte: LD C,(HL)
            0x23,                   // INC HL
            0x16, 11,               // LD D,11
            0xB7,                   // OR A: a zero for the start bit
            0xCD, 0x80, 0x00,       // bit: CALL wave
            0x37,                   // SCF: ones for the stop bits
            0xCB, 0x11,             // RL C
            0x15,                   // DEC D
            0x20, 0xF7,             // JR NZ,bit
            0x10, 0xF0,             // DJNZ byte
            0x18, 0xFE,             // JR $
        ];
        rom.resize(0x40, 0);
        rom.extend([0xFF; 12]);
        rom.extend(b"\0######\x2A");
        rom.resize(0x80, 0);
        #[rustfmt::skip]
        rom.extend([
            0xC5,                   // wave: PUSH BC
            0x0E, 0x80,             // LD C,$80 for a zero
            0x30, 0x02,             // JR NC,+2
            0x0E, 0x40,             // LD C,$40 for a one
            0x06, 4,                // LD B,4
            0x78,                   // LD A,B
            0xD3, 0xFC,             // OUT ($FC),A
            0x79,                   // LD A,C
            0x3D,                   // DEC A
            0x20, 0xFD,             // JR NZ,-3
            0x10, 0xF7,             // DJNZ -9
            0xC1,                   // POP BC
            0xC9,                   // RET
        ]);
        rom.resize(8192, 0);
        rom
    }

    #[test]
    fn a_reset_keeps_a_recording_and_other_events_do_not() {
        use emu198x_shell::{
            HeadlessSession, MachineCore, MediaImage, MediaKind, MediaSet, ResetKind,
        };
        let system = AquariusSystem;
        assert_eq!(system.blank_media(TAPE_SLOT), Some(Vec::new()));
        assert_eq!(system.blank_media("cartridge-1"), None);
        for event in [MediaEvent::Reset, MediaEvent::Eject, MediaEvent::Replace] {
            let model = emu198x_runtime_mattel_aquarius::Model::Aquarius;
            let mut runtime = AquariusRuntime::new(model, saves_an_array()).expect("runtime");
            let error = system.export_tape(&runtime).expect_err("no tape");
            assert!(error.contains("CSAVE"), "{error}");
            runtime.insert_blank_tape();
            let ticks = runtime.native_frame_ticks();
            let mut session = HeadlessSession::new(runtime, ticks);
            session.run_frames(80).expect("run");
            let mut runtime = session.into_machine();
            let saved = system.export_tape(&runtime).expect("recording");
            assert_eq!(saved.len(), 35);
            match event {
                MediaEvent::Reset => runtime.reset(ResetKind::Hard),
                MediaEvent::Eject => runtime.eject_media(TAPE_SLOT).expect("eject"),
                _ => {
                    let mut media = MediaSet::new();
                    media.push(MediaImage::new(TAPE_SLOT, MediaKind::Tape, &saved));
                    runtime.load_media(&media).expect("insert");
                }
            }
            let kept = system.export_tape(&runtime).ok().as_ref() == Some(&saved);
            assert_eq!(system.keeps_media(TAPE_SLOT, event), kept, "{event:?}");
        }
    }

    #[test]
    fn keyboard_and_controller_paths_do_not_clash() {
        let sys = AquariusSystem;
        // Keyboard keys go through map_keys…
        assert_eq!(sys.map_keys(KeyCode::KeyA), Some(&["a"][..]));
        assert_eq!(sys.map_keys(KeyCode::Enter), Some(&["return"][..]));
        assert_eq!(sys.map_keys(KeyCode::ShiftLeft), Some(&["shift"][..]));
        assert_eq!(sys.map_keys(KeyCode::ControlLeft), Some(&["ctrl"][..]));
        // …and are not also controller controls.
        assert_eq!(sys.map_key(KeyCode::KeyA), None);
        // Controller keys go through map_key and are not keyboard keys.
        assert_eq!(sys.map_key(KeyCode::ArrowLeft), Some(HostControl::Left));
        assert_eq!(sys.map_key(KeyCode::AltLeft), Some(HostControl::South));
        assert_eq!(sys.map_keys(KeyCode::ArrowLeft), None);
        assert_eq!(sys.map_keys(KeyCode::AltLeft), None);
    }
}
