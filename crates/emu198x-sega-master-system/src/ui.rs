//! Interactive UI mode — the default when no automation flag is present.
//!
//! The Sega Master System / Game Gear's first native window, on the shared
//! `emu198x-ui` harness: wgpu video with `raw`/`lcd`/`crt` filters, framed VDP
//! audio, and keyboard/gamepad input. The SMS is a console — its pad is the
//! harness's console path ([`UiSystem::map_key`] + [`UiSystem::button_map`]) —
//! plus the single Pause button, which the runtime takes as an
//! [`InputEvent::Key`] (`pause` on the SMS, `start` on the Game Gear), routed
//! through [`UiSystem::map_keys`]. `--input paddles` swaps the pads for a pair
//! of Paddle Controls, turned by the mouse and the gamepads' sticks. Compiled
//! only with the `ui` Cargo feature; the shared launcher opens the window when
//! no automation flag is given.

use emu198x_shell::FamilyRuntime;
use emu198x_shell::{FirmwareOverrides, MachineCore, MachineError, build_replacement};
use std::borrow::Cow;
use std::path::Path;
use std::time::Duration;

use emu198x_runtime_sega_master_system::{Model, SmsRuntime};
use emu198x_ui::launch::UiApp;
use emu198x_ui::{
    AxisInputMap, AxisTarget, ButtonInputMap, ButtonTarget, HostAxis, HostControl, KeyCode,
    PlayerInputMap, UiSystem, VariantInfo,
};

use crate::app::{BatterySave, Controllers, MasterSystem};

const DEFAULT_SCALE: u32 = 3;

/// Player-1 control pad: directions plus the two face buttons. `south`/`east`
/// are the names `emu198x-runtime-sega-master-system`'s `controller_bit` maps to the
/// SMS pad's button 1 / button 2. A real gamepad reaches these through the same
/// map; the keyboard does via [`UiSystem::map_key`].
const SMS_BUTTON_MAP: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::Up, ButtonTarget::new(1, "up")),
    (HostControl::Down, ButtonTarget::new(1, "down")),
    (HostControl::Left, ButtonTarget::new(1, "left")),
    (HostControl::Right, ButtonTarget::new(1, "right")),
    (HostControl::South, ButtonTarget::new(1, "south")),
    (HostControl::East, ButtonTarget::new(1, "east")),
]);

/// The second player.
const SECOND_PLAYER_MAP: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::Up, ButtonTarget::new(2, "up")),
    (HostControl::Down, ButtonTarget::new(2, "down")),
    (HostControl::Left, ButtonTarget::new(2, "left")),
    (HostControl::Right, ButtonTarget::new(2, "right")),
    (HostControl::South, ButtonTarget::new(2, "south")),
    (HostControl::East, ButtonTarget::new(2, "east")),
]);

static OTHER_PADS: [PlayerInputMap<'static>; 1] = [PlayerInputMap::digital(&SECOND_PLAYER_MAP)];

// A paddle's two buttons are wired together, so either of a pad's is its button.
const PADDLE_1_BUTTONS: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::South, ButtonTarget::new(1, "south")),
    (HostControl::East, ButtonTarget::new(1, "east")),
]);
const PADDLE_2_BUTTONS: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::South, ButtonTarget::new(2, "south")),
    (HostControl::East, ButtonTarget::new(2, "east")),
]);

static NO_AXES: AxisInputMap = AxisInputMap::new(&[]);
static PADDLE_1_AXIS: AxisInputMap =
    AxisInputMap::new(&[(HostAxis::LeftStickX, AxisTarget::new(1, "x"))]);
const PADDLE_2_AXIS: AxisInputMap =
    AxisInputMap::new(&[(HostAxis::LeftStickX, AxisTarget::new(2, "x"))]);

static OTHER_PADDLES: [PlayerInputMap<'static>; 1] = [PlayerInputMap {
    buttons: &PADDLE_2_BUTTONS,
    axes: &PADDLE_2_AXIS,
}];

/// The Sega Master System as a [`UiSystem`] for the shared harness.
/// Switching models cold-boots with the in-memory cartridge and its SRAM.
pub struct SmsSystem {
    model: Model,
    controllers: Controllers,
    /// Where the cartridge now in saves, if it does.
    battery_save: Option<BatterySave>,
}

impl UiApp for MasterSystem {
    type System = SmsSystem;

    fn ui_system(&self) -> SmsSystem {
        SmsSystem {
            model: self.model(),
            controllers: self.controllers,
            battery_save: self.battery_save(),
        }
    }
}

impl UiSystem for SmsSystem {
    /// The Light Phaser lives in controller port 1, where every light-gun
    /// title expects it. Pointing the mouse aims it; the left button is the
    /// trigger, mapped through the ordinary button path. A paddle in that port
    /// takes the same two instead: across the picture turns it, and the trigger
    /// is its button.
    fn aim_port(&self) -> Option<u8> {
        Some(1)
    }

    type Runtime = SmsRuntime;

    fn window_title(&self) -> String {
        "Emu198x | Sega Master System".to_owned()
    }

    fn default_scale(&self) -> u32 {
        DEFAULT_SCALE
    }

    // The SMS drove a 4:3 TV.

    // The display is CPU-generated; advance whole frames so a slice never
    // captures a half-drawn picture.
    fn input_slices_per_frame(&self) -> u32 {
        1
    }

    fn framebuffer_size(&self, runtime: &Self::Runtime) -> (u32, u32) {
        runtime
            .machine()
            .map(|machine| (machine.framebuffer_width(), machine.framebuffer_height()))
            .unwrap_or((280, 240))
    }

    fn frame_ticks(&self, runtime: &Self::Runtime) -> u64 {
        runtime.native_frame_ticks()
    }

    fn frame_duration(&self, runtime: &Self::Runtime) -> Duration {
        Duration::from_secs_f64(match runtime.profile().region {
            emu198x_shell::Region::Pal => 1.0 / 50.0,
            _ => 1.0 / 60.0,
        })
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
            operation: "unknown sega-master-system variant",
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

    fn button_map(&self) -> &'static ButtonInputMap {
        match self.controllers {
            Controllers::Joysticks => &SMS_BUTTON_MAP,
            Controllers::Paddles => &PADDLE_1_BUTTONS,
        }
    }

    fn axis_map(&self) -> &'static AxisInputMap {
        match self.controllers {
            Controllers::Joysticks => &NO_AXES,
            Controllers::Paddles => &PADDLE_1_AXIS,
        }
    }

    fn other_players(&self) -> &'static [PlayerInputMap<'static>] {
        match self.controllers {
            Controllers::Joysticks => &OTHER_PADS,
            Controllers::Paddles => &OTHER_PADDLES,
        }
    }

    fn map_key(&self, code: KeyCode) -> Option<HostControl> {
        Some(match code {
            KeyCode::ArrowUp => HostControl::Up,
            KeyCode::ArrowDown => HostControl::Down,
            KeyCode::ArrowLeft => HostControl::Left,
            KeyCode::ArrowRight => HostControl::Right,
            KeyCode::KeyZ => HostControl::South,
            KeyCode::KeyX => HostControl::East,
            _ => return None,
        })
    }

    fn map_keys(&self, code: KeyCode) -> Option<&'static [&'static str]> {
        // The single console button. The runtime takes it as a named key
        // event.
        match code {
            KeyCode::Enter | KeyCode::NumpadEnter => Some(&["pause"]),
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
        let Some(path) = path else {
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

#[cfg(test)]
mod tests {
    use super::*;
    use emu198x_shell::launch::MachineApp;
    use emu198x_shell::{HostIo, InputEvent, NullAudioSink, NullFrameSink, NullTraceSink};
    use emu198x_ui::MouseButton;

    #[test]
    fn menu_switch_keeps_dirty_sram_and_tracks_live_pacing() {
        let mut system = SmsSystem {
            model: Model::SmsNtsc,
            controllers: Controllers::Joysticks,
            battery_save: None,
        };
        assert_eq!(
            system
                .variants()
                .iter()
                .map(|v| v.id.as_ref())
                .collect::<Vec<_>>(),
            Model::VARIANT_IDS
        );
        let mut runtime = SmsRuntime::new(Model::SmsNtsc, vec![0; 32768]);
        let machine = runtime.machine_mut().expect("machine");
        machine.poke(0xfffc, 0x08);
        machine.poke(0x8123, 0x5a);
        for model in Model::ALL {
            system
                .switch_variant(&mut runtime, model.variant_id())
                .expect("switch");
            assert_eq!(
                system.current_variant().as_deref(),
                Some(model.variant_id())
            );
            assert_eq!(system.frame_ticks(&runtime), model.frame_ticks());
            let hz = if model.region() == emu198x_shell::Region::Pal {
                50.0
            } else {
                60.0
            };
            assert_eq!(
                system.frame_duration(&runtime),
                Duration::from_secs_f64(1.0 / hz)
            );
            let machine = runtime.machine().expect("machine");
            assert_eq!(
                system.framebuffer_size(&runtime),
                (machine.framebuffer_width(), machine.framebuffer_height())
            );
            assert_eq!(runtime.cartridge_save_image().expect("SRAM")[0x123], 0x5a);
        }
        let before = runtime.snapshot().expect("snapshot");
        assert!(system.switch_variant(&mut runtime, "game-gear").is_err());
        assert_eq!(runtime.snapshot().expect("snapshot"), before);
    }

    #[test]
    fn pad_maps_and_console_button() {
        let sms = SmsSystem {
            model: Model::SmsNtsc,
            controllers: Controllers::Joysticks,
            battery_save: None,
        };
        assert_eq!(sms.map_key(KeyCode::ArrowLeft), Some(HostControl::Left));
        assert_eq!(sms.map_key(KeyCode::KeyZ), Some(HostControl::South));
        assert_eq!(sms.map_key(KeyCode::KeyX), Some(HostControl::East));
        assert_eq!(sms.map_keys(KeyCode::Enter), Some(&["pause"][..]));
        assert_eq!(sms.axis_map().target(HostAxis::LeftStickX), None);
        assert_eq!(
            sms.button_map().target(HostControl::Left),
            Some(ButtonTarget::new(1, "left"))
        );
        assert_eq!(
            sms.other_players()[0].buttons.target(HostControl::Left),
            Some(ButtonTarget::new(2, "left"))
        );
    }

    /// What the window sends for the mouse and each gamepad reaches the paddle
    /// it should, on a console launched with `--input paddles`.
    #[test]
    fn the_mouse_and_two_gamepads_turn_the_paddles() {
        let app = MasterSystem {
            controllers: Controllers::Paddles,
            ..MasterSystem::default()
        };
        let system = app.ui_system();
        let mut runtime = app.build_mcp_runtime().expect("console");
        runtime.insert_cartridge(vec![0; 0x8000]);
        let mut send = |events: &[InputEvent]| {
            runtime
                .run_frame(&mut HostIo {
                    input_events: events,
                    frame_sink: &mut NullFrameSink,
                    audio_sink: &mut NullAudioSink,
                    trace_sink: &mut NullTraceSink,
                })
                .expect("frame");
            [1, 2].map(|port| {
                let paddle = runtime.paddle(port).expect("paddle");
                (paddle.position(), paddle.pressed())
            })
        };

        let port = system.aim_port().expect("the mouse turns a paddle");
        let name = system.map_aim_button(MouseButton::Left).expect("button");
        let click = |pressed| InputEvent::Button {
            port,
            name: name.into(),
            pressed,
        };
        let at = Some((i16::MAX, 0));
        assert_eq!(
            send(&[InputEvent::Aim { port, at }, click(true)]),
            [(0xFF, true), (0x80, false)]
        );
        send(&[click(false)]);

        let first = PlayerInputMap {
            buttons: system.button_map(),
            axes: system.axis_map(),
        };
        let second = &system.other_players()[0];
        let stick = |player: &PlayerInputMap, value| {
            player
                .axes
                .event(HostAxis::LeftStickX, value)
                .expect("stick")
        };
        let press =
            |player: &PlayerInputMap, control| player.buttons.event(control, true).expect("button");
        assert_eq!(
            send(&[stick(&first, -1.0), stick(second, 1.0)]),
            [(0, false), (0xFF, false)]
        );
        assert_eq!(
            send(&[stick(&first, 0.0), press(&first, HostControl::South)]),
            [(0x80, true), (0xFF, false)]
        );
        assert_eq!(
            send(&[press(second, HostControl::East)]),
            [(0x80, true), (0xFF, true)]
        );
    }
}

#[cfg(test)]
mod battery_save_tests {
    use super::*;
    use emu198x_shell::{MachineCore, MediaImage, MediaKind, MediaSet};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    const SLOT: &str = "cartridge-1";
    const SAVE_LEN: usize = 0x8000;

    /// A folder of cartridges and saves, removed afterwards.
    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "emu198x-sega-master-system-swap-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).expect("folder");
            for (name, code) in [("first.sms", 1), ("second.sms", 2)] {
                let mut rom = vec![0; 0x8000];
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

        fn app(&self) -> MasterSystem {
            MasterSystem {
                cart: Some(self.path("first.sms")),
                ..MasterSystem::default()
            }
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn open(app: &MasterSystem) -> (SmsSystem, SmsRuntime) {
        (
            app.ui_system(),
            app.build_ui_runtime().expect("first cartridge"),
        )
    }

    /// Leave `value` in the battery RAM, as a game does.
    fn play(runtime: &mut SmsRuntime, value: u8) {
        let machine = runtime.machine_mut().expect("machine");
        machine.poke(0xFFFC, 0x08);
        machine.poke(0x8000, value);
    }

    fn ram(runtime: &SmsRuntime) -> u8 {
        runtime.machine().expect("machine").cartridge_ram()[0]
    }

    /// Change the cartridge in the order the window does.
    fn swap(system: &mut SmsSystem, runtime: &mut SmsRuntime, path: &Path) -> Result<(), String> {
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
        swap(&mut system, &mut runtime, &folder.path("second.sms")).expect("swap");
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
        swap(&mut system, &mut runtime, &folder.path("absent.sms")).expect_err("refused");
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
        let message = swap(&mut system, &mut runtime, &folder.path("second.sms"))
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
            swap(&mut system, &mut runtime, &folder.path("second.sms")).expect_err("unusable save");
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

    /// A state brings its own cartridge, whose saves are not this file's.
    #[test]
    fn another_games_state_leaves_the_save_file_alone() {
        let folder = Folder::new();
        let (mut system, mut runtime) = open(&folder.app());
        play(&mut runtime, 0x11);
        let own = runtime.snapshot().expect("snapshot");
        let other = {
            let mut app = folder.app();
            app.cart = Some(folder.path("second.sms"));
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
        swap(&mut system, &mut runtime, &folder.path("second.sms")).expect("swap");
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
