//! Interactive UI mode — the default when no automation flag is present.
//!
//! The Commodore PET's first native window, on the shared `emu198x-ui` harness:
//! wgpu video with `raw`/`lcd`/`crt` filters and the keyboard routed through
//! the harness's general-keyboard path ([`UiSystem::map_keys`]). The PET is
//! keyboard-only — no joystick, no sound — so it carries an empty button map
//! and routes every key through `map_keys`. Many PET symbols sit on dedicated
//! keys that are shifted on a modern host, so only the physically-unshifted
//! keys are mapped. Compiled only with the `ui` Cargo feature; the shared
//! launcher opens the window when no automation flag is given.

use emu198x_shell::{
    FamilyRuntime, FirmwareOverrides, MachineCore, MachineError, build_replacement,
};
use std::borrow::Cow;
use std::time::Duration;

use emu198x_runtime_commodore_pet::{Model, PetRuntime};
use emu198x_ui::launch::UiApp;
use emu198x_ui::{ButtonInputMap, KeyCode, MediaEvent, UiSystem, VariantInfo};

use crate::app::CommodorePet;

const DEFAULT_SCALE: u32 = 3;

/// The PET has no joystick, but the harness still wants a button map — so an
/// empty one. Every key flows through [`UiSystem::map_keys`] instead.
const PET_BUTTON_MAP: ButtonInputMap = ButtonInputMap::new(&[]);

/// The Commodore PET as a [`UiSystem`] for the shared harness. Keyboard-only; a
/// hard reset rebuilds the machine from the firmware the runtime already holds.
/// The runtime catalogue supplies the column profiles.
pub struct PetSystem {
    model: Model,
}

impl UiApp for CommodorePet {
    type System = PetSystem;

    fn ui_system(&self) -> PetSystem {
        PetSystem { model: self.model }
    }
}

impl UiSystem for PetSystem {
    type Runtime = PetRuntime;

    fn window_title(&self) -> String {
        "Emu198x | Commodore PET".to_owned()
    }

    fn default_scale(&self) -> u32 {
        DEFAULT_SCALE
    }

    // The PET drove a 4:3 monochrome monitor; its framebuffer stretches to fill
    // it.
    //
    // Deliberately still on this hook rather than `pixel_aspect_ratio`, and the
    // only core that should be. The raster derivation asks how much of a
    // *broadcast* line a set displays, and a set overscans; a dedicated monitor
    // shows the whole framebuffer, so "stretch this buffer to fill 4:3" is not
    // a legacy approximation here but the correct model. The PET's profile says
    // `Region::Other` for the same reason, and the derivation would decline to
    // answer. See `decisions/pixel-aspect-comes-from-the-raster.md`.

    // The display is CPU-generated; advance whole frames so a slice never
    // captures a half-drawn picture.
    fn input_slices_per_frame(&self) -> u32 {
        1
    }

    fn framebuffer_size(&self, runtime: &Self::Runtime) -> (u32, u32) {
        runtime
            .machine()
            .map(|machine| (machine.framebuffer_width(), machine.framebuffer_height()))
            .unwrap_or((384, 248))
    }

    fn frame_ticks(&self, runtime: &Self::Runtime) -> u64 {
        runtime.native_frame_ticks()
    }

    fn frame_duration(&self, runtime: &Self::Runtime) -> Duration {
        Duration::from_secs_f64(runtime.native_frame_ticks() as f64 / 1_000_000.0)
    }

    fn variants(&self) -> Vec<VariantInfo> {
        Model::ALL
            .iter()
            .map(|model| VariantInfo::new(model.variant_id(), model.display_name()))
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
            operation: "unknown PET variant",
        })?;
        *runtime =
            build_replacement(runtime, model, &FirmwareOverrides::none()).map_err(|err| {
                MachineError::Host {
                    reason: err.to_string(),
                }
            })?;
        self.model = model;
        Ok(())
    }

    fn tape_playing(&self, runtime: &Self::Runtime) -> bool {
        runtime
            .machine()
            .is_some_and(|machine| machine.datasette().is_playing())
    }

    fn tape_export_filter(&self) -> Option<(&'static str, &'static str)> {
        Some(("PET tape recording", "tap"))
    }

    fn export_tape(&self, runtime: &Self::Runtime) -> Result<Vec<u8>, String> {
        runtime.export_media("tape-1", "tap").map_err(|_| {
            "There is no finished tape recording to export. Insert a blank tape, type SAVE, press Play for RECORD and PLAY, and wait for READY.".to_owned()
        })
    }

    fn blank_media(&self, slot: &str) -> Option<Vec<u8>> {
        (slot == "tape-1").then(Vec::new)
    }

    /// A reset leaves the tape in, as on a real PET.
    fn keeps_media(&self, _slot: &str, event: MediaEvent) -> bool {
        event == MediaEvent::Reset
    }

    fn button_map(&self) -> &'static ButtonInputMap {
        &PET_BUTTON_MAP
    }

    fn map_keys(&self, code: KeyCode) -> Option<&'static [&'static str]> {
        map_pet_keys(code)
    }
}

/// Map a physical host key to its PET key name (matched by
/// `emu198x-runtime-commodore-pet`'s `key_from_name`). The PET places many symbols on
/// dedicated keys that are shifted on a modern keyboard; without shift-symbol
/// synthesis only the physically-unshifted keys are mapped here — letters,
/// digits, the directly-typable punctuation, RETURN, space, and cursor-right.
fn map_pet_keys(code: KeyCode) -> Option<&'static [&'static str]> {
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
        KeyCode::Period => &["."],
        KeyCode::Comma => &[","],
        KeyCode::Semicolon => &[";"],
        KeyCode::Slash => &["/"],
        KeyCode::Quote => &["'"],
        KeyCode::Equal => &["="],
        KeyCode::Space => &["space"],
        KeyCode::Enter | KeyCode::NumpadEnter => &["return"],
        KeyCode::ArrowRight => &["right"],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu198x_runtime_commodore_pet::{BASIC_FIRMWARE_ID, KERNAL_FIRMWARE_ID};

    #[test]
    fn window_constructor_installs_catalogue_roms_and_sizes_every_board() {
        let dir = std::env::temp_dir().join(format!("pet-ui-catalogue-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("directory");
        for model in Model::ALL {
            for source in model.firmware_sources() {
                let size = match source.id {
                    KERNAL_FIRMWARE_ID => 4096,
                    BASIC_FIRMWARE_ID => model.basic_size(),
                    _ => 2048,
                };
                std::fs::write(dir.join(source.candidates[0]), vec![0x3c; size]).expect("ROM");
            }
            let app = CommodorePet {
                model,
                firmware: FirmwareOverrides {
                    dir: Some(dir.clone()),
                    ..FirmwareOverrides::none()
                },
                ..CommodorePet::default()
            };
            let mut runtime = app.build_ui_runtime().expect("window runtime");
            let mut system = app.ui_system();
            assert_eq!(
                system
                    .variants()
                    .iter()
                    .map(|variant| variant.id.as_ref())
                    .collect::<Vec<_>>(),
                [
                    "commodore-pet-2001n-32k",
                    "commodore-pet-40col",
                    "commodore-pet-80col",
                    "commodore-pet-2001-320008-8k",
                ]
            );
            assert_eq!(
                system.current_variant().as_deref(),
                Some(model.variant_id())
            );
            assert_eq!(
                system.framebuffer_size(&runtime),
                (
                    model.screen_chars() * 8 + 64,
                    model.board().active_height() + 48
                )
            );
            assert_eq!(system.frame_ticks(&runtime), model.frame_ticks());
            assert_eq!(
                system.frame_duration(&runtime),
                Duration::from_secs_f64(model.frame_ticks() as f64 / 1_000_000.0)
            );
            assert_eq!(runtime.machine().expect("machine").peek(0xe000), 0x3c);
            assert!(system.switch_variant(&mut runtime, "unknown").is_err());
            assert_eq!(runtime.model(), model);
        }
        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn maps_letters_digits_and_return() {
        assert_eq!(map_pet_keys(KeyCode::KeyA), Some(&["a"][..]));
        assert_eq!(map_pet_keys(KeyCode::Digit5), Some(&["5"][..]));
        assert_eq!(map_pet_keys(KeyCode::Enter), Some(&["return"][..]));
        assert_eq!(map_pet_keys(KeyCode::ArrowRight), Some(&["right"][..]));
        // Keys with no directly-typable PET position are ignored.
        assert_eq!(map_pet_keys(KeyCode::Tab), None);
    }
}
