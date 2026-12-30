//! Interactive UI mode — the default when no automation flag is present.
//!
//! A native Game Boy window built on the shared `emu198x-ui` harness: wgpu
//! video with `raw`/`lcd`/`crt` filters, framed APU audio, and keyboard/gamepad
//! joypad input. Compiled only with the `ui` Cargo feature; the shared
//! launcher opens the window when no automation flag is given.
//!
//! Beyond the harness defaults the Game Boy adds per-system shortcuts (the
//! `0`-`8` APU channel debug controls) via [`UiSystem::handle_key`], and a
//! teardown that flushes the cartridge save image (RAM + RTC footer) to its
//! `.sav` sidecar via [`UiSystem::on_exit`].

use emu198x_shell::{
    FamilyRuntime, FirmwareOverrides, FirmwareSet, MachineError, build_replacement,
};
use std::borrow::Cow;
use std::path::Path;

use emu198x_common_nintendo_game_boy::timing::MCYCLE_HZ;
use emu198x_common_nintendo_game_boy::{MCYCLES_PER_FRAME, SCREEN_HEIGHT, SCREEN_WIDTH};
use emu198x_runtime_nintendo_game_boy::{ApuChannel, AudioControls, GameBoyRuntime, Model};
use emu198x_ui::launch::UiApp;
use emu198x_ui::{ButtonInputMap, ButtonTarget, HostControl, KeyCode, UiSystem, VariantInfo};

use crate::app::{BatterySave, DEFAULT_CARTRIDGE_SLOT, GameBoy};

const DEFAULT_SCALE: u32 = 4;
const INPUT_SLICES_PER_FRAME: u32 = 4;

const GAME_BOY_BUTTON_MAP: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::Up, ButtonTarget::new(1, "up")),
    (HostControl::Down, ButtonTarget::new(1, "down")),
    (HostControl::Left, ButtonTarget::new(1, "left")),
    (HostControl::Right, ButtonTarget::new(1, "right")),
    (HostControl::South, ButtonTarget::new(1, "a")),
    (HostControl::East, ButtonTarget::new(1, "b")),
    (HostControl::West, ButtonTarget::new(1, "b")),
    (HostControl::Start, ButtonTarget::new(1, "start")),
    (HostControl::Select, ButtonTarget::new(1, "select")),
]);

/// Native profile selection and cartridge battery-save path (flushed on exit).
pub struct GameBoySystem {
    model: Model,
    /// Where the cartridge now in saves, if it does.
    battery_save: Option<BatterySave>,
    /// `--no-battery-save`: later cartridges don't save either.
    no_battery_save: bool,
}

impl UiApp for GameBoy {
    type System = GameBoySystem;

    fn ui_system(&self) -> GameBoySystem {
        GameBoySystem {
            model: self.model,
            battery_save: BatterySave::launched(self),
            no_battery_save: self.no_battery_save,
        }
    }
}

impl UiSystem for GameBoySystem {
    type Runtime = GameBoyRuntime;

    fn window_title(&self) -> String {
        "Emu198x | Game Boy".to_owned()
    }

    fn default_scale(&self) -> u32 {
        DEFAULT_SCALE
    }

    // The runtime honours sub-frame targets, so finer slices cut input latency.
    fn input_slices_per_frame(&self) -> u32 {
        INPUT_SLICES_PER_FRAME
    }

    fn framebuffer_size(&self, _runtime: &Self::Runtime) -> (u32, u32) {
        (SCREEN_WIDTH, SCREEN_HEIGHT)
    }

    fn frame_ticks(&self, runtime: &Self::Runtime) -> u64 {
        runtime.native_frame_ticks()
    }

    fn frame_duration(&self, _runtime: &Self::Runtime) -> std::time::Duration {
        std::time::Duration::from_secs_f64(f64::from(MCYCLES_PER_FRAME) / f64::from(MCYCLE_HZ))
    }

    fn variants(&self) -> Vec<VariantInfo> {
        Model::ALL
            .into_iter()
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
            operation: "unknown Game Boy profile",
        })?;
        *runtime = if runtime.skips_boot_rom() {
            runtime.replacement(model, &FirmwareSet::new())?
        } else {
            build_replacement(runtime, model, &FirmwareOverrides::none()).map_err(|err| {
                MachineError::Host {
                    reason: err.to_string(),
                }
            })?
        };
        self.model = model;
        Ok(())
    }

    fn button_map(&self) -> &'static ButtonInputMap {
        &GAME_BOY_BUTTON_MAP
    }

    fn map_key(&self, code: KeyCode) -> Option<HostControl> {
        map_game_boy_key(code)
    }

    /// The `0`-`8` digit row drives the APU debug controls; consume those keys
    /// so they aren't treated as joypad buttons.
    fn handle_key(&mut self, runtime: &mut Self::Runtime, code: KeyCode, pressed: bool) -> bool {
        let action = match code {
            KeyCode::Digit0 => AudioShortcut::Reset,
            KeyCode::Digit1 => AudioShortcut::Toggle(ApuChannel::Pulse1),
            KeyCode::Digit2 => AudioShortcut::Toggle(ApuChannel::Pulse2),
            KeyCode::Digit3 => AudioShortcut::Toggle(ApuChannel::Wave),
            KeyCode::Digit4 => AudioShortcut::Toggle(ApuChannel::Noise),
            KeyCode::Digit5 => AudioShortcut::Gain(ApuChannel::Pulse1),
            KeyCode::Digit6 => AudioShortcut::Gain(ApuChannel::Pulse2),
            KeyCode::Digit7 => AudioShortcut::Gain(ApuChannel::Wave),
            KeyCode::Digit8 => AudioShortcut::Gain(ApuChannel::Noise),
            _ => return false,
        };
        if pressed {
            action.apply(runtime);
        }
        true
    }

    /// Persist the cartridge save image (RAM + RTC footer) to its `.sav` on the
    /// way out.
    fn on_exit(&mut self, runtime: &mut Self::Runtime) -> Result<(), String> {
        self.battery_save
            .as_ref()
            .map_or(Ok(()), |save| save.write(runtime))
    }

    /// The outgoing cartridge's battery RAM goes with it, so save as on exit.
    fn media_changing(&mut self, runtime: &mut Self::Runtime, _slot: &str) -> Result<(), String> {
        self.on_exit(runtime)
    }

    /// A state brings its own battery RAM, so save this first.
    fn state_loading(&mut self, runtime: &mut Self::Runtime) -> Result<(), String> {
        self.on_exit(runtime)
    }

    /// Follow the new cartridge's own `.sav`, as at launch.
    fn media_changed(
        &mut self,
        runtime: &mut Self::Runtime,
        slot: &str,
        path: Option<&Path>,
    ) -> Result<(), String> {
        self.battery_save = None;
        let Some(path) = path.filter(|_| slot == DEFAULT_CARTRIDGE_SLOT && !self.no_battery_save)
        else {
            return Ok(());
        };
        let save = BatterySave::beside(path, runtime);
        save.load(runtime).map_err(|err| {
            format!("{err}\nThe file is left as it is, and this game's progress will not be saved.")
        })?;
        self.battery_save = Some(save);
        Ok(())
    }
}

/// An APU debug shortcut: reset all controls, mute/unmute a channel, or cycle
/// its gain.
enum AudioShortcut {
    Reset,
    Toggle(ApuChannel),
    Gain(ApuChannel),
}

impl AudioShortcut {
    fn apply(self, runtime: &mut GameBoyRuntime) {
        match self {
            Self::Reset => {
                runtime.set_audio_controls(AudioControls::default());
                eprintln!("audio: reset channel controls");
            }
            Self::Toggle(channel) => {
                let Some(controls) = runtime.audio_controls() else {
                    return;
                };
                let enabled = !controls.channel(channel).enabled();
                runtime.set_audio_channel_enabled(channel, enabled);
                eprintln!(
                    "audio: {} {}",
                    channel.label(),
                    if enabled { "enabled" } else { "muted" }
                );
            }
            Self::Gain(channel) => {
                let Some(controls) = runtime.audio_controls() else {
                    return;
                };
                let next = next_audio_gain(controls.channel(channel).gain());
                runtime.set_audio_channel_gain(channel, next);
                eprintln!("audio: {} gain {:.0}%", channel.label(), next * 100.0);
            }
        }
    }
}

fn next_audio_gain(gain: f32) -> f32 {
    if gain > 0.75 {
        0.5
    } else if gain > 0.375 {
        0.25
    } else if gain > 0.0 {
        0.0
    } else {
        1.0
    }
}

fn map_game_boy_key(code: KeyCode) -> Option<HostControl> {
    Some(match code {
        KeyCode::KeyX => HostControl::South,
        KeyCode::KeyZ => HostControl::East,
        KeyCode::ShiftRight => HostControl::Select,
        KeyCode::Enter | KeyCode::NumpadEnter => HostControl::Start,
        KeyCode::ArrowUp => HostControl::Up,
        KeyCode::ArrowDown => HostControl::Down,
        KeyCode::ArrowLeft => HostControl::Left,
        KeyCode::ArrowRight => HostControl::Right,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_controls_to_joypad_buttons() {
        assert_eq!(map_game_boy_key(KeyCode::KeyX), Some(HostControl::South));
        assert_eq!(map_game_boy_key(KeyCode::KeyZ), Some(HostControl::East));
        assert_eq!(map_game_boy_key(KeyCode::Enter), Some(HostControl::Start));
        assert_eq!(
            map_game_boy_key(KeyCode::ArrowLeft),
            Some(HostControl::Left)
        );
        assert_eq!(map_game_boy_key(KeyCode::Digit1), None);
    }

    #[test]
    fn audio_gain_shortcut_cycles_down_then_restores() {
        assert_eq!(next_audio_gain(1.0), 0.5);
        assert_eq!(next_audio_gain(0.5), 0.25);
        assert_eq!(next_audio_gain(0.25), 0.0);
        assert_eq!(next_audio_gain(0.0), 1.0);
    }
}

#[cfg(test)]
mod catalogue_tests {
    use super::*;
    use emu198x_shell::MediaKind;

    #[test]
    fn native_startup_and_switching_cover_every_profile() {
        let mut app = GameBoy::default();
        app.no_battery_save = true;
        app.skip_boot_rom = true;
        app.media.push(crate::app::MediaArg {
            slot: "cartridge".to_owned(),
            kind: MediaKind::Cartridge,
            path: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../test-data/synthetic-cartridges/nintendo-game-boy-logo.gb"),
        });
        let mut runtime = app.build_ui_runtime().expect("native runtime");
        let mut system = app.ui_system();
        assert_eq!(system.variants().len(), 7);
        for model in Model::ALL {
            system
                .switch_variant(&mut runtime, model.variant_id())
                .expect("switch");
            assert_eq!(runtime.model(), model);
            assert_eq!(
                system.current_variant().as_deref(),
                Some(model.variant_id())
            );
            assert_eq!(system.frame_ticks(&runtime), model.frame_ticks());
            assert_eq!(system.framebuffer_size(&runtime), (160, 144));
            assert!(
                runtime
                    .machine()
                    .is_some_and(|machine| machine.boot_rom().is_none())
            );
        }
        assert!(system.switch_variant(&mut runtime, "gba").is_err());
        assert_eq!(runtime.model(), Model::Agb);
    }
}

#[cfg(test)]
mod battery_save_tests {
    use super::*;
    use crate::app::tests::battery_ram_rom;
    use emu198x_shell::{MachineCore, MediaImage, MediaKind, MediaSet};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    const SLOT: &str = "cartridge";
    const SAVE_LEN: usize = 0x2000;

    /// A folder of cartridges and saves, removed afterwards.
    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "emu198x-game-boy-swap-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).expect("folder");
            for (name, code) in [("first.gb", 1), ("second.gb", 2)] {
                let mut rom = battery_ram_rom();
                rom[0x0200] = code;
                std::fs::write(path.join(name), rom).expect("cartridge");
            }
            Self(path)
        }

        fn path(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }

        /// The first byte of a save file, which is all these tests change.
        fn saved(&self, name: &str) -> u8 {
            std::fs::read(self.path(name)).expect("save file")[0]
        }

        fn save(&self, name: &str, value: u8) {
            std::fs::write(self.path(name), vec![value; SAVE_LEN]).expect("save file");
        }

        fn app(&self) -> GameBoy {
            let mut app = GameBoy::default();
            app.skip_boot_rom = true;
            app.media.push(crate::app::MediaArg {
                slot: SLOT.to_owned(),
                kind: MediaKind::Cartridge,
                path: self.path("first.gb"),
            });
            app
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn open(app: &GameBoy) -> (GameBoySystem, GameBoyRuntime) {
        (
            app.ui_system(),
            app.build_ui_runtime().expect("first cartridge"),
        )
    }

    /// Leave `value` in the battery RAM, as a game does.
    fn play(runtime: &mut GameBoyRuntime, value: u8) {
        runtime
            .restore_cartridge_ram(&[value; SAVE_LEN])
            .expect("battery RAM");
    }

    fn ram(runtime: &GameBoyRuntime) -> u8 {
        runtime.cartridge_ram().expect("battery RAM")[0]
    }

    /// Change the cartridge in the order the window does.
    fn swap(
        system: &mut GameBoySystem,
        runtime: &mut GameBoyRuntime,
        path: &Path,
    ) -> Result<(), String> {
        system.media_changing(runtime, SLOT)?;
        let bytes = std::fs::read(path).map_err(|err| err.to_string())?;
        let mut media = MediaSet::new();
        media.push(MediaImage::new(SLOT, MediaKind::Cartridge, &bytes));
        runtime.load_media(&media).map_err(|err| err.to_string())?;
        system.media_changed(runtime, SLOT, Some(path))
    }

    #[test]
    fn each_cartridge_saves_to_its_own_file() {
        let folder = Folder::new();
        folder.save("second.sav", 0x22);
        let (mut system, mut runtime) = open(&folder.app());
        play(&mut runtime, 0x11);
        swap(&mut system, &mut runtime, &folder.path("second.gb")).expect("swap");
        assert_eq!(folder.saved("first.sav"), 0x11, "saved before the swap");
        assert_eq!(ram(&runtime), 0x22, "the second cartridge's own save");
        play(&mut runtime, 0x33);
        system.on_exit(&mut runtime).expect("exit");
        assert_eq!(folder.saved("first.sav"), 0x11);
        assert_eq!(folder.saved("second.sav"), 0x33);
    }

    #[test]
    fn a_refused_cartridge_leaves_the_first_one_saving() {
        let folder = Folder::new();
        std::fs::write(folder.path("damaged.gb"), b"not a cartridge").expect("file");
        let (mut system, mut runtime) = open(&folder.app());
        play(&mut runtime, 0x11);
        swap(&mut system, &mut runtime, &folder.path("damaged.gb")).expect_err("refused");
        assert_eq!(ram(&runtime), 0x11);
        play(&mut runtime, 0x12);
        system.on_exit(&mut runtime).expect("exit");
        assert_eq!(folder.saved("first.sav"), 0x12);
    }

    #[test]
    fn a_save_that_cannot_be_written_stops_the_swap() {
        let folder = Folder::new();
        let (mut system, mut runtime) = open(&folder.app());
        play(&mut runtime, 0x11);
        std::fs::create_dir(folder.path("first.sav")).expect("in the way");
        let message = swap(&mut system, &mut runtime, &folder.path("second.gb"))
            .expect_err("nowhere to save");
        assert!(message.contains("first.sav"), "{message}");
        assert_eq!(ram(&runtime), 0x11);
    }

    /// A save the emulator could not read may still be good, so it is not
    /// written over.
    #[test]
    fn a_save_that_cannot_be_loaded_is_left_alone() {
        let folder = Folder::new();
        std::fs::write(folder.path("second.sav"), [0x22; 3]).expect("damaged save");
        let (mut system, mut runtime) = open(&folder.app());
        let message =
            swap(&mut system, &mut runtime, &folder.path("second.gb")).expect_err("unusable save");
        assert!(message.contains("second.sav"), "{message}");
        play(&mut runtime, 0x33);
        system.on_exit(&mut runtime).expect("exit");
        assert_eq!(
            std::fs::read(folder.path("second.sav")).expect("save"),
            [0x22; 3]
        );
    }

    #[test]
    fn an_ejected_cartridges_file_is_not_written_again() {
        let folder = Folder::new();
        let (mut system, mut runtime) = open(&folder.app());
        play(&mut runtime, 0x11);
        system.media_changing(&mut runtime, SLOT).expect("save");
        system
            .media_changed(&mut runtime, SLOT, None)
            .expect("eject");
        play(&mut runtime, 0x12);
        system.on_exit(&mut runtime).expect("exit");
        assert_eq!(folder.saved("first.sav"), 0x11);
    }

    #[test]
    fn the_battery_save_flags_hold_across_a_swap() {
        let folder = Folder::new();
        let mut app = folder.app();
        app.battery_save = Some(folder.path("chosen.sav"));
        let (mut system, mut runtime) = open(&app);
        play(&mut runtime, 0x11);
        swap(&mut system, &mut runtime, &folder.path("second.gb")).expect("swap");
        play(&mut runtime, 0x33);
        system.on_exit(&mut runtime).expect("exit");
        assert_eq!(folder.saved("chosen.sav"), 0x11);
        assert_eq!(folder.saved("second.sav"), 0x33);
        assert!(!folder.path("first.sav").exists());

        folder.save("second.sav", 0x22);
        app.battery_save = None;
        app.no_battery_save = true;
        let (mut system, mut runtime) = open(&app);
        play(&mut runtime, 0x44);
        swap(&mut system, &mut runtime, &folder.path("second.gb")).expect("swap");
        assert_ne!(ram(&runtime), 0x22, "not loaded");
        play(&mut runtime, 0x55);
        system.on_exit(&mut runtime).expect("exit");
        assert_eq!(folder.saved("second.sav"), 0x22);
        assert!(!folder.path("first.sav").exists());
    }

    /// A state brings its own cartridge, whose saves are not this file's.
    #[test]
    fn another_games_state_leaves_the_save_file_alone() {
        let folder = Folder::new();
        let (mut system, mut runtime) = open(&folder.app());
        play(&mut runtime, 0x11);
        let own = runtime.snapshot().expect("snapshot");
        let other = {
            let mut app = folder.app();
            app.media[0].path = folder.path("second.gb");
            let (_, mut runtime) = open(&app);
            play(&mut runtime, 0x22);
            runtime.snapshot().expect("snapshot")
        };

        system.state_loading(&mut runtime).expect("save");
        assert_eq!(folder.saved("first.sav"), 0x11, "before the state loads");
        runtime.restore(&other).expect("restore");
        assert_eq!(ram(&runtime), 0x22);
        system.on_exit(&mut runtime).expect("exit");
        assert_eq!(folder.saved("first.sav"), 0x11, "at exit");
        swap(&mut system, &mut runtime, &folder.path("second.gb")).expect("swap");
        assert_eq!(folder.saved("first.sav"), 0x11, "at a swap");

        let (mut system, mut runtime) = open(&folder.app());
        folder.save("first.sav", 0x33);
        runtime.restore(&own).expect("restore");
        system.on_exit(&mut runtime).expect("exit");
        assert_eq!(folder.saved("first.sav"), 0x11, "its own state");
    }

    /// The save file still belongs to the cartridge on another model.
    #[test]
    fn a_model_switch_keeps_the_cartridge_saving() {
        let folder = Folder::new();
        let (mut system, mut runtime) = open(&folder.app());
        let id = Model::VARIANT_IDS
            .iter()
            .find(|id| Some(**id) != system.current_variant().as_deref())
            .expect("another model");
        system.switch_variant(&mut runtime, id).expect("switch");
        play(&mut runtime, 0x11);
        system.on_exit(&mut runtime).expect("exit");
        assert_eq!(folder.saved("first.sav"), 0x11);
    }
}
