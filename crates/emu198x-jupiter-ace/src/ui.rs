//! Interactive UI mode — the default when no automation flag is present.
//!
//! The Jupiter Ace's native window on the shared `emu198x-ui` harness. The
//! Ace is keyboard-only: no joystick port, so the button map is empty and
//! every key goes through [`UiSystem::map_keys`]. Compiled only with the
//! `ui` Cargo feature; the shared launcher opens the window when no
//! automation flag is given.

use emu198x_shell::{FamilyRuntime, FirmwareOverrides, MachineError, build_variant};
use std::borrow::Cow;
use std::time::Duration;

use emu198x_runtime_jupiter_ace::{JupiterAceRuntime, Model};
use emu198x_ui::launch::UiApp;
use emu198x_ui::{ButtonInputMap, KeyCode, MediaEvent, UiSystem, VariantInfo};

use crate::app::JupiterAce;

const DEFAULT_SCALE: u32 = 3;
const PAL_FRAME_HZ: f64 = 50.0;
const ACE_BUTTON_MAP: ButtonInputMap = ButtonInputMap::new(&[]);

pub struct JupiterAceSystem {
    model: Model,
}

impl UiApp for JupiterAce {
    type System = JupiterAceSystem;

    fn ui_system(&self) -> JupiterAceSystem {
        JupiterAceSystem { model: self.model }
    }
}

impl UiSystem for JupiterAceSystem {
    type Runtime = JupiterAceRuntime;

    fn window_title(&self) -> String {
        "Emu198x | Jupiter Ace".to_owned()
    }

    fn default_scale(&self) -> u32 {
        DEFAULT_SCALE
    }

    fn input_slices_per_frame(&self) -> u32 {
        1
    }

    fn framebuffer_size(&self, runtime: &Self::Runtime) -> (u32, u32) {
        runtime
            .machine()
            .map(|machine| (machine.framebuffer_width(), machine.framebuffer_height()))
            .unwrap_or((320, 288))
    }

    fn frame_ticks(&self, runtime: &Self::Runtime) -> u64 {
        runtime.native_frame_ticks()
    }

    fn frame_duration(&self, _runtime: &Self::Runtime) -> Duration {
        Duration::from_secs_f64(1.0 / PAL_FRAME_HZ)
    }

    fn tape_export_filter(&self) -> Option<(&'static str, &'static str)> {
        Some(("Jupiter Ace tape recording", "tap"))
    }

    fn export_tape(&self, runtime: &Self::Runtime) -> Result<Vec<u8>, String> {
        if runtime.recorded_files() == 0 {
            return Err(
                "No complete tape recording is available. Type SAVE and a name, and wait for OK before exporting."
                    .to_owned(),
            );
        }
        runtime.recorded_tape()
    }

    /// The recording is kept apart from the tape in the deck.
    fn keeps_media(&self, slot: &str, _event: MediaEvent) -> bool {
        slot == "tape-1"
    }

    fn tape_playing(&self, runtime: &Self::Runtime) -> bool {
        runtime
            .machine()
            .is_some_and(|machine| machine.cassette().player.is_playing())
    }

    fn variants(&self) -> Vec<VariantInfo> {
        Model::ALL
            .iter()
            .map(|model| VariantInfo::new(model.variant_id(), model.menu_label()))
            .collect()
    }

    fn current_variant(&self) -> Option<Cow<'static, str>> {
        Some(Cow::Borrowed(self.model.variant_id()))
    }

    fn switch_variant(
        &mut self,
        runtime: &mut Self::Runtime,
        id: &str,
    ) -> Result<(), MachineError> {
        let model = Model::from_variant_id(id).ok_or(MachineError::UnsupportedOperation {
            operation: "unknown jupiter-ace variant",
        })?;
        *runtime = build_variant::<JupiterAceRuntime>(model, &FirmwareOverrides::none()).map_err(
            |err| MachineError::Host {
                reason: err.to_string(),
            },
        )?;
        self.model = model;
        Ok(())
    }

    fn button_map(&self) -> &'static ButtonInputMap {
        &ACE_BUTTON_MAP
    }

    fn map_keys(&self, code: KeyCode) -> Option<&'static [&'static str]> {
        map_ace_keys(code)
    }
}

fn map_ace_keys(code: KeyCode) -> Option<&'static [&'static str]> {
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
        KeyCode::Enter | KeyCode::NumpadEnter => &["enter"],
        KeyCode::ShiftLeft | KeyCode::ShiftRight => &["shift"],
        KeyCode::ControlLeft | KeyCode::ControlRight => &["symbol"],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_uses_runtime_ids_and_a_failed_switch_preserves_selection() {
        let mut system = JupiterAceSystem {
            model: Model::Ace3k,
        };
        let choices = system.variants();
        assert_eq!(
            choices
                .iter()
                .map(|choice| choice.id.as_ref())
                .collect::<Vec<_>>(),
            Model::VARIANT_IDS
        );
        let mut runtime = <JupiterAceSystem as UiSystem>::Runtime::blank(Model::Ace3k);
        assert!(system.switch_variant(&mut runtime, "unknown").is_err());
        assert_eq!(runtime.model(), Model::Ace3k);
        assert_eq!(
            system.current_variant().as_deref(),
            Some(Model::Ace3k.variant_id())
        );
        assert_eq!(system.frame_ticks(&runtime), runtime.native_frame_ticks());
    }

    #[test]
    fn tape_export_asks_for_a_save_first() {
        let system = JupiterAceSystem {
            model: Model::Ace3k,
        };
        assert_eq!(system.tape_export_filter().map(|f| f.1), Some("tap"));
        let runtime = JupiterAceRuntime::blank(Model::Ace3k);
        assert!(
            system
                .export_tape(&runtime)
                .is_err_and(|error| error.contains("SAVE"))
        );
    }

    #[test]
    #[ignore = "FIXTURE: needs the Jupiter Ace ROM — run with --ignored"]
    fn a_recording_outlives_a_reset_and_a_new_tape() {
        use emu198x_shell::launch::MachineApp;
        use emu198x_shell::{
            HeadlessSession, InputEvent, MachineCore, MediaImage, MediaKind, MediaSet, ResetKind,
        };
        let app = JupiterAce::default();
        let system = app.ui_system();
        let runtime = app.build_runtime().expect("ROM");
        let ticks = runtime.native_frame_ticks();
        let mut session = HeadlessSession::new(runtime, ticks);
        session.run_frames(100).expect("boots");
        // Save the ROM's first 16 bytes.
        for ch in "0 16 bsave rom\n".chars() {
            let name = match ch {
                ' ' => "space".to_owned(),
                '\n' => "enter".to_owned(),
                other => other.to_string(),
            };
            for pressed in [true, false] {
                session.queue_input(InputEvent::Key {
                    name: name.clone().into(),
                    pressed,
                });
                session.run_frames(4).expect("types");
            }
        }
        session.run_frames(500).expect("saves");
        let saved = system.export_tape(session.machine()).expect("recording");
        for event in [MediaEvent::Eject, MediaEvent::Replace, MediaEvent::Reset] {
            match event {
                MediaEvent::Reset => session.machine_mut().reset(ResetKind::Hard),
                MediaEvent::Eject => drop(session.machine_mut().eject_media("tape-1")),
                _ => {
                    let mut media = MediaSet::new();
                    media.push(MediaImage::new("tape-1", MediaKind::Tape, &saved));
                    session.load_media(&media).expect("inserts");
                }
            }
            let kept = system.export_tape(session.machine()).ok() == Some(saved.clone());
            assert_eq!(system.keeps_media("tape-1", event), kept, "{event:?}");
        }
    }

    #[test]
    fn maps_keys_and_both_shifts() {
        assert_eq!(map_ace_keys(KeyCode::KeyA), Some(&["a"][..]));
        assert_eq!(map_ace_keys(KeyCode::Digit5), Some(&["5"][..]));
        assert_eq!(map_ace_keys(KeyCode::Enter), Some(&["enter"][..]));
        assert_eq!(map_ace_keys(KeyCode::Space), Some(&["space"][..]));
        assert_eq!(map_ace_keys(KeyCode::ShiftLeft), Some(&["shift"][..]));
        assert_eq!(map_ace_keys(KeyCode::ControlLeft), Some(&["symbol"][..]));
        // Keys with no Ace position are ignored.
        assert_eq!(map_ace_keys(KeyCode::Tab), None);
    }
}
