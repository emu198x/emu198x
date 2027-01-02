//! Interactive UI mode — the default when no automation flag is present.
//!
//! The Mega Drive's native window, on the shared `emu198x-ui` harness: wgpu
//! video with `raw`/`lcd`/`crt` filters, 48 kHz stereo audio, and
//! keyboard/gamepad input. The pad's A, B, C, Start, X and Mode go through
//! the harness's console path ([`UiSystem::map_key`] +
//! [`UiSystem::button_map`]); a host has no controls left for Y and Z, so
//! the keyboard sends those as named [`InputEvent::Key`] events through
//! [`UiSystem::map_keys`], as it does Mode. Compiled only with the `ui`
//! Cargo feature; the shared launcher opens the window when no automation
//! flag is given.
//!
//! The pads are six-button pads. As on the console, holding Mode (Right
//! Shift) while the machine powers up turns the first pad into a
//! three-button pad until the next power-up, for games that misbehave with
//! six buttons: hold Right Shift while choosing Reset or another model.
//!
//! [`InputEvent::Key`]: emu198x_shell::InputEvent::Key

use emu198x_shell::FamilyRuntime;
use emu198x_shell::{MachineError, build_replacement};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::time::Duration;

use emu198x_ui::launch::UiApp;
use emu198x_ui::{
    ButtonInputMap, ButtonTarget, HostControl, KeyCode, PlayerInputMap, UiSystem, VariantInfo,
};
use runtime_sega_mega_drive::{InputDevices, MegaDriveRuntime, Model};

use crate::app::{BatterySave, MegaDrive, firmware};

const DEFAULT_SCALE: u32 = 3;

/// The pad `player` holds. The names are the ones `runtime-sega-mega-drive`'s
/// input mapping takes; A B C sit in a row, so the host's west, south and east
/// buttons take them.
const fn pad(player: u8) -> [(HostControl, ButtonTarget); 10] {
    [
        (HostControl::Up, ButtonTarget::new(player, "up")),
        (HostControl::Down, ButtonTarget::new(player, "down")),
        (HostControl::Left, ButtonTarget::new(player, "left")),
        (HostControl::Right, ButtonTarget::new(player, "right")),
        (HostControl::West, ButtonTarget::new(player, "a")),
        (HostControl::South, ButtonTarget::new(player, "b")),
        (HostControl::East, ButtonTarget::new(player, "c")),
        (HostControl::North, ButtonTarget::new(player, "x")),
        (HostControl::Start, ButtonTarget::new(player, "start")),
        (HostControl::Select, ButtonTarget::new(player, "mode")),
    ]
}

const MEGA_DRIVE_BUTTON_MAP: ButtonInputMap = ButtonInputMap::new(&const { pad(1) });
const PLAYER_2_MAP: ButtonInputMap = ButtonInputMap::new(&const { pad(2) });
const PLAYER_3_MAP: ButtonInputMap = ButtonInputMap::new(&const { pad(3) });
const PLAYER_4_MAP: ButtonInputMap = ButtonInputMap::new(&const { pad(4) });
const PLAYER_5_MAP: ButtonInputMap = ButtonInputMap::new(&const { pad(5) });

/// Players 2 to 5. How many there are depends on what is plugged in.
static OTHER_PLAYERS: [PlayerInputMap<'static>; 4] = [
    PlayerInputMap::digital(&PLAYER_2_MAP),
    PlayerInputMap::digital(&PLAYER_3_MAP),
    PlayerInputMap::digital(&PLAYER_4_MAP),
    PlayerInputMap::digital(&PLAYER_5_MAP),
];

/// The Mega Drive as a [`UiSystem`] for the shared harness. Switching
/// models cold-boots with the in-memory cartridge and its battery RAM.
pub struct MegaDriveSystem {
    model: Model,
    input_devices: InputDevices,
    /// Right Shift, the first pad's Mode, is down.
    mode_held: bool,
    battery_save: Option<BatterySave>,
    /// `--no-battery-save`: later cartridges don't save either.
    no_battery_save: bool,
    /// `--tmss-rom`, for the models that have the licence check.
    tmss_rom: Option<PathBuf>,
}

impl MegaDriveSystem {
    /// The machine has just been rebuilt and has not yet run: Mode held now
    /// is held as it powers up.
    fn power_up(&self, runtime: &mut MegaDriveRuntime) {
        if self.mode_held
            && let Some(machine) = runtime.machine_mut()
            && let Some(mut buttons) = machine.buttons(0)
        {
            buttons.mode = true;
            machine.set_buttons(0, buttons);
        }
    }
}

impl UiApp for MegaDrive {
    type System = MegaDriveSystem;

    fn ui_system(&self) -> MegaDriveSystem {
        MegaDriveSystem {
            model: self.model(),
            input_devices: self.input_devices,
            mode_held: false,
            battery_save: self.battery_save(),
            no_battery_save: self.no_battery_save,
            tmss_rom: self.tmss_rom.clone(),
        }
    }
}

impl UiSystem for MegaDriveSystem {
    type Runtime = MegaDriveRuntime;

    fn window_title(&self) -> String {
        "Emu198x | Sega Mega Drive".to_owned()
    }

    fn default_scale(&self) -> u32 {
        DEFAULT_SCALE
    }

    // The display is CPU-generated; advance whole frames so a slice never
    // captures a half-drawn picture.
    fn input_slices_per_frame(&self) -> u32 {
        1
    }

    fn framebuffer_size(&self, runtime: &Self::Runtime) -> (u32, u32) {
        runtime
            .machine()
            .map(|machine| (machine.frame_width(), machine.frame_height()))
            .unwrap_or((347, 243))
    }

    fn frame_ticks(&self, runtime: &Self::Runtime) -> u64 {
        runtime.native_frame_ticks()
    }

    /// A frame is 262 or 313 lines of the master clock, so the NTSC models
    /// run at 59.92 Hz and the PAL one at 49.70 Hz, not 60 and 50.
    fn frame_duration(&self, runtime: &Self::Runtime) -> Duration {
        let model = runtime.model();
        Duration::from_secs_f64(model.frame_ticks() as f64 / model.master_hz() as f64)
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
            operation: "unknown sega-mega-drive variant",
        })?;
        *runtime = build_replacement(runtime, model, &firmware(model, self.tmss_rom.as_deref()))
            .map_err(|err| MachineError::Host {
                reason: err.to_string(),
            })?;
        self.model = model;
        self.power_up(runtime);
        Ok(())
    }

    fn after_reset(&mut self, runtime: &mut Self::Runtime) -> Result<(), MachineError> {
        self.power_up(runtime);
        Ok(())
    }

    /// Notes Right Shift for [`Self::power_up`], and leaves it to reach the pad.
    fn handle_key(&mut self, _runtime: &mut Self::Runtime, code: KeyCode, pressed: bool) -> bool {
        if code == KeyCode::ShiftRight {
            self.mode_held = pressed;
        }
        false
    }

    fn button_map(&self) -> &'static ButtonInputMap {
        &MEGA_DRIVE_BUTTON_MAP
    }

    fn other_players(&self) -> &'static [PlayerInputMap<'static>] {
        match self.input_devices {
            InputDevices::Controllers => &OTHER_PLAYERS[..1],
            InputDevices::FourWayPlay => &OTHER_PLAYERS[..3],
            InputDevices::TeamPlayer | InputDevices::TeamPlayerPort1 => &OTHER_PLAYERS,
        }
    }

    fn map_key(&self, code: KeyCode) -> Option<HostControl> {
        Some(match code {
            KeyCode::ArrowUp => HostControl::Up,
            KeyCode::ArrowDown => HostControl::Down,
            KeyCode::ArrowLeft => HostControl::Left,
            KeyCode::ArrowRight => HostControl::Right,
            KeyCode::KeyZ => HostControl::West,
            KeyCode::KeyX => HostControl::South,
            KeyCode::KeyC => HostControl::East,
            KeyCode::KeyA => HostControl::North,
            KeyCode::Enter | KeyCode::NumpadEnter => HostControl::Start,
            _ => return None,
        })
    }

    fn map_keys(&self, code: KeyCode) -> Option<&'static [&'static str]> {
        // The six-button pad's buttons beyond the host's controls. The
        // runtime takes them as named key events on port 1.
        match code {
            KeyCode::KeyS => Some(&["y"]),
            KeyCode::KeyD => Some(&["z"]),
            KeyCode::ShiftRight => Some(&["mode"]),
            _ => None,
        }
    }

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
        _slot: &str,
        path: Option<&Path>,
    ) -> Result<(), String> {
        self.battery_save = None;
        let Some(save) = path
            .filter(|_| !self.no_battery_save)
            .and_then(|path| BatterySave::beside(path, runtime))
        else {
            return Ok(());
        };
        save.load(runtime).map_err(|err| {
            format!("{err}\nThe file is left as it is, and this game's progress will not be saved.")
        })?;
        self.battery_save = Some(save);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu198x_shell::MachineCore;

    fn cart() -> Vec<u8> {
        let mut rom = vec![0u8; 0x400];
        rom[0..4].copy_from_slice(&0x00FF_FE00u32.to_be_bytes());
        rom[4..8].copy_from_slice(&0x200u32.to_be_bytes());
        rom[0x200..0x202].copy_from_slice(&[0x60, 0xFE]); // BRA.S *
        rom
    }

    #[test]
    fn each_player_has_a_pad() {
        for (input_devices, players) in [
            (InputDevices::Controllers, &[2][..]),
            (InputDevices::FourWayPlay, &[2, 3, 4]),
            (InputDevices::TeamPlayer, &[2, 3, 4, 5]),
            (InputDevices::TeamPlayerPort1, &[2, 3, 4, 5]),
        ] {
            let app = MegaDrive {
                input_devices,
                ..MegaDrive::default()
            };
            let found: Vec<_> = app
                .ui_system()
                .other_players()
                .iter()
                .map(|player| player.buttons.target(HostControl::South).expect("B"))
                .collect();
            let expected: Vec<_> = players.iter().map(|&p| ButtonTarget::new(p, "b")).collect();
            assert_eq!(found, expected, "{input_devices:?}");
        }
    }

    #[test]
    fn menu_switch_keeps_the_cartridge_and_tracks_live_pacing() {
        let mut system = MegaDriveSystem {
            model: Model::Genesis,
            input_devices: InputDevices::Controllers,
            mode_held: false,
            battery_save: None,
            no_battery_save: false,
            tmss_rom: None,
        };
        assert_eq!(
            system
                .variants()
                .iter()
                .map(|v| v.id.as_ref())
                .collect::<Vec<_>>(),
            Model::VARIANT_IDS
        );
        let mut runtime = MegaDriveRuntime::new(Model::Genesis, cart());
        for model in Model::ALL {
            system
                .switch_variant(&mut runtime, model.variant_id())
                .expect("switch");
            assert_eq!(
                system.current_variant().as_deref(),
                Some(model.variant_id())
            );
            assert_eq!(system.frame_ticks(&runtime), model.frame_ticks());
            let hz = 1.0 / system.frame_duration(&runtime).as_secs_f64();
            let expected = if model.region() == emu198x_shell::Region::Pal {
                49.70
            } else {
                59.92
            };
            assert!((hz - expected).abs() < 0.01, "{model:?} at {hz} Hz");
            let machine = runtime.machine().expect("machine");
            assert_eq!(machine.rom(), cart());
            assert_eq!(
                system.framebuffer_size(&runtime),
                (machine.frame_width(), machine.frame_height())
            );
        }
        let before = runtime.snapshot().expect("snapshot");
        assert!(system.switch_variant(&mut runtime, "sms-ntsc").is_err());
        assert_eq!(runtime.snapshot().expect("snapshot"), before);
    }

    /// Closing the window writes the save file, unless another cartridge has
    /// been put in since.
    #[test]
    fn closing_the_window_saves_the_launched_cartridges_battery_ram() {
        let dir = std::env::temp_dir().join(format!("emu198x-md-exit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("directory");
        let mut rom = cart();
        rom[0x1B0..0x1BC].copy_from_slice(&[
            b'R', b'A', 0xF8, 0x20, 0x00, 0x20, 0x00, 0x01, 0x00, 0x20, 0x3F, 0xFF,
        ]);
        let app = MegaDrive {
            cart: Some(dir.join("game.bin")),
            ..MegaDrive::default()
        };
        std::fs::write(dir.join("game.bin"), &rom).expect("cartridge");
        let mut system = app.ui_system();
        let save = dir.join("game.sav");

        let mut runtime = MegaDriveRuntime::new(Model::Genesis, rom.clone());
        system.on_exit(&mut runtime).expect("exit");
        assert!(!save.exists(), "nothing was saved");

        let mut poked = |runtime: &mut MegaDriveRuntime, value| {
            runtime
                .machine_mut()
                .expect("machine")
                .poke(0x20_0001, value);
            system.on_exit(runtime).expect("exit");
            std::fs::read(&save).expect("save file")[0]
        };
        assert_eq!(poked(&mut runtime, 0x5A), 0x5A);
        rom[0x3FF] = 1;
        runtime.insert_cartridge(rom);
        assert_eq!(poked(&mut runtime, 0x77), 0x5A, "another cartridge");
        std::fs::remove_dir_all(dir).expect("remove directory");
    }

    #[test]
    fn pad_maps_and_six_button_keys() {
        let system = MegaDriveSystem {
            model: Model::Genesis,
            input_devices: InputDevices::Controllers,
            mode_held: false,
            battery_save: None,
            no_battery_save: false,
            tmss_rom: None,
        };
        assert_eq!(system.map_key(KeyCode::ArrowLeft), Some(HostControl::Left));
        assert_eq!(system.map_key(KeyCode::KeyZ), Some(HostControl::West));
        assert_eq!(system.map_key(KeyCode::KeyC), Some(HostControl::East));
        assert_eq!(system.map_key(KeyCode::Enter), Some(HostControl::Start));
        assert_eq!(system.map_keys(KeyCode::KeyS), Some(&["y"][..]));
        assert_eq!(system.map_keys(KeyCode::ShiftRight), Some(&["mode"][..]));
    }

    /// Right Shift held through a reset or a model switch is Mode held at
    /// power-up: the first pad answers as a three-button pad until the next.
    #[test]
    fn right_shift_held_through_a_cold_boot_leaves_a_three_button_pad() {
        use emu198x_shell::{AudioCapture, HostIo, NullFrameSink, NullTraceSink, ResetKind};
        use runtime_sega_mega_drive::Device;
        let first_pad = |runtime: &mut MegaDriveRuntime| {
            runtime
                .run_frame(&mut HostIo {
                    input_events: &[],
                    frame_sink: &mut NullFrameSink,
                    audio_sink: &mut AudioCapture::default(),
                    trace_sink: &mut NullTraceSink,
                })
                .expect("frame");
            runtime.machine().expect("machine").ports()[0].device
        };
        let mut system = MegaDriveSystem {
            model: Model::Genesis,
            input_devices: InputDevices::Controllers,
            mode_held: false,
            battery_save: None,
            no_battery_save: false,
            tmss_rom: None,
        };
        let mut runtime = MegaDriveRuntime::new(Model::Genesis, cart());
        assert_eq!(first_pad(&mut runtime), Device::SixButton);

        assert!(
            !system.handle_key(&mut runtime, KeyCode::ShiftRight, true),
            "Mode still reaches the pad"
        );
        runtime.reset(ResetKind::Hard);
        system.after_reset(&mut runtime).expect("after reset");
        assert_eq!(first_pad(&mut runtime), Device::ThreeButton);

        system.handle_key(&mut runtime, KeyCode::ShiftRight, false);
        system
            .switch_variant(&mut runtime, Model::MegaDriveEurope.variant_id())
            .expect("switch");
        assert_eq!(first_pad(&mut runtime), Device::SixButton);

        system.handle_key(&mut runtime, KeyCode::ShiftRight, true);
        system
            .switch_variant(&mut runtime, Model::Genesis.variant_id())
            .expect("switch");
        assert_eq!(first_pad(&mut runtime), Device::ThreeButton);
    }
}

#[cfg(test)]
mod battery_save_tests {
    use super::*;
    use emu198x_shell::{MachineCore, MediaImage, MediaKind, MediaSet};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    const SLOT: &str = "cartridge-1";
    const SAVE_LEN: usize = 0x2000;

    /// A cartridge with 8 KB of battery RAM on the odd bytes, named in its
    /// header so that no two are alike.
    fn cart(name: &str) -> Vec<u8> {
        let mut rom = vec![0u8; 0x400];
        rom[0..4].copy_from_slice(&0x00FF_FE00u32.to_be_bytes());
        rom[4..8].copy_from_slice(&0x200u32.to_be_bytes());
        rom[0x150..0x150 + name.len()].copy_from_slice(name.as_bytes());
        rom[0x1B0..0x1BC].copy_from_slice(&[
            b'R', b'A', 0xF8, 0x20, 0x00, 0x20, 0x00, 0x01, 0x00, 0x20, 0x3F, 0xFF,
        ]);
        rom[0x200..0x202].copy_from_slice(&[0x60, 0xFE]); // BRA.S *
        rom
    }

    /// A folder of cartridges and saves, removed afterwards.
    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "emu198x-sega-mega-drive-swap-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).expect("folder");
            for name in ["first.md", "second.md"] {
                std::fs::write(path.join(name), cart(name)).expect("cartridge");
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

        fn app(&self) -> MegaDrive {
            MegaDrive {
                cart: Some(self.path("first.md")),
                ..MegaDrive::default()
            }
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn open(app: &MegaDrive) -> (MegaDriveSystem, MegaDriveRuntime) {
        (
            app.ui_system(),
            app.build_ui_runtime().expect("first cartridge"),
        )
    }

    /// Leave `value` in the battery RAM, as a game does.
    fn play(runtime: &mut MegaDriveRuntime, value: u8) {
        runtime
            .machine_mut()
            .expect("machine")
            .poke(0x20_0001, value);
    }

    fn ram(runtime: &MegaDriveRuntime) -> u8 {
        runtime
            .machine()
            .and_then(|machine| machine.cartridge_ram())
            .expect("battery RAM")
            .bytes()[0]
    }

    /// Change the cartridge in the order the window does.
    fn swap(
        system: &mut MegaDriveSystem,
        runtime: &mut MegaDriveRuntime,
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
        swap(&mut system, &mut runtime, &folder.path("second.md")).expect("swap");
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
        let (mut system, mut runtime) = open(&folder.app());
        play(&mut runtime, 0x11);
        swap(&mut system, &mut runtime, &folder.path("absent.md")).expect_err("refused");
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
        let message = swap(&mut system, &mut runtime, &folder.path("second.md"))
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
            swap(&mut system, &mut runtime, &folder.path("second.md")).expect_err("unusable save");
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
        swap(&mut system, &mut runtime, &folder.path("second.md")).expect("swap");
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
        swap(&mut system, &mut runtime, &folder.path("second.md")).expect("swap");
        assert_ne!(ram(&runtime), 0x22, "not loaded");
        play(&mut runtime, 0x55);
        system.on_exit(&mut runtime).expect("exit");
        assert_eq!(folder.saved("second.sav"), 0x22);
        assert!(!folder.path("first.sav").exists());
    }

    /// A state brings its own battery RAM, which must not lose this game's.
    #[test]
    fn loading_a_state_saves_the_game_it_replaces() {
        let folder = Folder::new();
        let (mut system, mut runtime) = open(&folder.app());
        play(&mut runtime, 0x11);
        let state = runtime.snapshot().expect("snapshot");
        play(&mut runtime, 0x12);
        system.state_loading(&mut runtime).expect("save");
        runtime.restore(&state).expect("restore");
        assert_eq!(ram(&runtime), 0x11);
        assert_eq!(folder.saved("first.sav"), 0x12);
    }

    /// A cartridge with an X24C01, named as [`cart`] does.
    fn eeprom_cart(name: &str) -> Vec<u8> {
        let mut rom = cart(name);
        rom[0x183..0x18B].copy_from_slice(b"G-4060  ");
        rom[0x1B0..0x1BC].fill(b' ');
        rom
    }

    fn eeprom(runtime: &MegaDriveRuntime) -> &[u8] {
        runtime
            .machine()
            .and_then(|machine| machine.cartridge_eeprom())
            .expect("EEPROM")
            .bytes()
    }

    /// A serial EEPROM has the same file as battery RAM, and the same care
    /// taken over whose it is.
    #[test]
    fn a_serial_eeprom_saves_to_its_own_cartridges_file() {
        let folder = Folder::new();
        for name in ["first.md", "second.md"] {
            std::fs::write(folder.path(name), eeprom_cart(name)).expect("cartridge");
        }
        std::fs::write(folder.path("first.sav"), [0x11; 0x80]).expect("save");
        std::fs::write(folder.path("second.sav"), [0x22; 0x80]).expect("save");
        let (mut system, mut runtime) = open(&folder.app());
        assert_eq!(eeprom(&runtime), [0x11; 0x80]);
        let first = runtime.snapshot().expect("snapshot");
        swap(&mut system, &mut runtime, &folder.path("second.md")).expect("swap");
        assert_eq!(eeprom(&runtime), [0x22; 0x80]);

        // The first cartridge's state is not the second's to save.
        runtime.restore(&first).expect("restore");
        assert!(runtime.cartridge_save_image().is_some());
        system.on_exit(&mut runtime).expect("exit");
        assert_eq!(folder.saved("second.sav"), 0x22);
        assert_eq!(folder.saved("first.sav"), 0x11);
    }
}
