//! Interactive UI mode — the default when no automation flag is present.
//!
//! A native NES window built on the shared `emu198x-ui` harness: wgpu video
//! with `raw`/`lcd`/`crt` filters, framed APU audio, and keyboard/gamepad
//! controller input. Compiled only with the `ui` Cargo feature; the shared
//! launcher opens the window when no automation flag is given.
//!
//! Beyond the harness defaults the NES adds two hooks: per-system shortcuts
//! (the `1`-`5` / `6`-`0` APU channel debug controls, and `F8` to change
//! Famicom Disk System sides) via
//! [`UiSystem::handle_key`], and a teardown that flushes cartridge battery RAM
//! to its `.sav` sidecar via [`UiSystem::on_exit`].

use emu198x_shell::{FamilyRuntime, FirmwareOverrides, build_replacement};
use std::borrow::Cow;
use std::path::Path;

use emu198x_common_nintendo_nes::{FB_HEIGHT, FB_WIDTH};
use emu198x_runtime_nintendo_nes::{ApuChannel, ControllerPort, InputDevices, Model, NesRuntime};
use emu198x_shell::MachineError;
use emu198x_ui::launch::UiApp;
use emu198x_ui::{
    ButtonInputMap, ButtonTarget, HostControl, KeyCode, PlayerInputMap, UiSystem, VariantInfo,
};

use crate::app::{BatterySave, DEFAULT_CARTRIDGE_SLOT, MatSide, Nes, model_for};

const DEFAULT_SCALE: u32 = 3;
const INPUT_SLICES_PER_FRAME: u32 = 4;

const NES_BUTTON_MAP: ButtonInputMap = ButtonInputMap::new(&[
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

const PLAYER_2_MAP: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::Up, ButtonTarget::new(2, "up")),
    (HostControl::Down, ButtonTarget::new(2, "down")),
    (HostControl::Left, ButtonTarget::new(2, "left")),
    (HostControl::Right, ButtonTarget::new(2, "right")),
    (HostControl::South, ButtonTarget::new(2, "a")),
    (HostControl::East, ButtonTarget::new(2, "b")),
    (HostControl::West, ButtonTarget::new(2, "b")),
    (HostControl::Start, ButtonTarget::new(2, "start")),
    (HostControl::Select, ButtonTarget::new(2, "select")),
]);

const PLAYER_3_MAP: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::Up, ButtonTarget::new(3, "up")),
    (HostControl::Down, ButtonTarget::new(3, "down")),
    (HostControl::Left, ButtonTarget::new(3, "left")),
    (HostControl::Right, ButtonTarget::new(3, "right")),
    (HostControl::South, ButtonTarget::new(3, "a")),
    (HostControl::East, ButtonTarget::new(3, "b")),
    (HostControl::West, ButtonTarget::new(3, "b")),
    (HostControl::Start, ButtonTarget::new(3, "start")),
    (HostControl::Select, ButtonTarget::new(3, "select")),
]);

const PLAYER_4_MAP: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::Up, ButtonTarget::new(4, "up")),
    (HostControl::Down, ButtonTarget::new(4, "down")),
    (HostControl::Left, ButtonTarget::new(4, "left")),
    (HostControl::Right, ButtonTarget::new(4, "right")),
    (HostControl::South, ButtonTarget::new(4, "a")),
    (HostControl::East, ButtonTarget::new(4, "b")),
    (HostControl::West, ButtonTarget::new(4, "b")),
    (HostControl::Start, ButtonTarget::new(4, "start")),
    (HostControl::Select, ButtonTarget::new(4, "select")),
]);

/// Players 2 to 4. The last two need a Four Score.
static OTHER_PLAYERS: [PlayerInputMap<'static>; 3] = [
    PlayerInputMap::digital(&PLAYER_2_MAP),
    PlayerInputMap::digital(&PLAYER_3_MAP),
    PlayerInputMap::digital(&PLAYER_4_MAP),
];

/// Native region selection, the battery-save path (flushed on exit), the
/// firmware pins variant switches rebuild with, and the disk side `F8`
/// inserts next.
pub struct NesSystem {
    model: Model,
    /// Whether the user chose the model, so that cartridges don't.
    model_chosen: bool,
    /// Where the cartridge now in saves, if it does.
    battery_save: Option<BatterySave>,
    /// `--no-battery-save`: later cartridges don't save either.
    no_battery_save: bool,
    firmware: FirmwareOverrides,
    next_disk_side: usize,
    input_devices: InputDevices,
    paddle_port: Option<ControllerPort>,
    power_pad: Option<MatSide>,
}

impl UiApp for Nes {
    type System = NesSystem;

    fn ui_system(&self) -> NesSystem {
        NesSystem {
            model: self.model(),
            model_chosen: self.chosen_model.is_some(),
            battery_save: BatterySave::launched(self),
            no_battery_save: self.no_battery_save,
            firmware: self.firmware_overrides(),
            next_disk_side: 0,
            input_devices: self.input_devices,
            paddle_port: self.paddle_port,
            power_pad: self.power_pad,
        }
    }
}

impl NesSystem {
    /// Rebuild the console as `model`, with the same cartridge or disk.
    fn become_model(&mut self, runtime: &mut NesRuntime, model: Model) -> Result<(), MachineError> {
        *runtime = build_replacement(runtime, model, &self.firmware).map_err(|err| {
            MachineError::Host {
                reason: err.to_string(),
            }
        })?;
        self.model = model;
        Ok(())
    }
}

impl UiSystem for NesSystem {
    type Runtime = NesRuntime;

    /// With `--input zapper` the Zapper is in port 2: the mouse aims it
    /// and the left button is its trigger. With `--input paddle` it turns an
    /// Arkanoid controller's knob instead.
    fn aim_port(&self) -> Option<u8> {
        match self.paddle_port {
            Some(ControllerPort::One) => Some(1),
            Some(ControllerPort::Two) => Some(2),
            None => (self.input_devices == InputDevices::Zapper).then_some(2),
        }
    }

    fn window_title(&self) -> String {
        "Emu198x | NES".to_owned()
    }

    fn default_scale(&self) -> u32 {
        DEFAULT_SCALE
    }

    // The runtime honours sub-frame targets, so finer slices cut input latency.
    fn input_slices_per_frame(&self) -> u32 {
        INPUT_SLICES_PER_FRAME
    }

    fn framebuffer_size(&self, _runtime: &Self::Runtime) -> (u32, u32) {
        (FB_WIDTH, FB_HEIGHT)
    }

    fn frame_ticks(&self, runtime: &Self::Runtime) -> u64 {
        runtime.native_frame_ticks()
    }

    fn frame_duration(&self, runtime: &Self::Runtime) -> std::time::Duration {
        std::time::Duration::from_secs_f64(
            runtime.native_frame_ticks() as f64 / runtime.model().ppu_dot_hz() as f64,
        )
    }

    fn button_map(&self) -> &'static ButtonInputMap {
        &NES_BUTTON_MAP
    }

    fn other_players(&self) -> &'static [PlayerInputMap<'static>] {
        if self.paddle_port.is_some() || self.power_pad.is_some() {
            return &[];
        }
        match self.input_devices {
            InputDevices::Controllers => &OTHER_PLAYERS[..1],
            // The Zapper has port 2.
            InputDevices::Zapper => &[],
            InputDevices::FourScore => &OTHER_PLAYERS,
        }
    }

    fn map_key(&self, code: KeyCode) -> Option<HostControl> {
        map_nes_key(code)
    }

    /// With `--input power-pad`, the keys that stand in for the mat.
    fn map_keys(&self, code: KeyCode) -> Option<&'static [&'static str]> {
        map_power_pad_key(self.power_pad?, code)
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
            operation: "unknown NES region",
        })?;
        self.become_model(runtime, model)?;
        self.model_chosen = true;
        Ok(())
    }

    /// The `1`-`5` / `6`-`0` digit row toggles / cycles APU channels for audio
    /// debugging; consume those keys so they aren't treated as buttons.
    fn handle_key(&mut self, runtime: &mut Self::Runtime, code: KeyCode, pressed: bool) -> bool {
        if code == KeyCode::F8 {
            if pressed {
                self.next_disk_side = flip_disk(runtime, self.next_disk_side);
            }
            return runtime.has_disk();
        }
        let action = match code {
            KeyCode::Digit1 => ApuShortcut::Toggle(ApuChannel::Pulse1),
            KeyCode::Digit2 => ApuShortcut::Toggle(ApuChannel::Pulse2),
            KeyCode::Digit3 => ApuShortcut::Toggle(ApuChannel::Triangle),
            KeyCode::Digit4 => ApuShortcut::Toggle(ApuChannel::Noise),
            KeyCode::Digit5 => ApuShortcut::Toggle(ApuChannel::Dmc),
            KeyCode::Digit6 => ApuShortcut::Gain(ApuChannel::Pulse1),
            KeyCode::Digit7 => ApuShortcut::Gain(ApuChannel::Pulse2),
            KeyCode::Digit8 => ApuShortcut::Gain(ApuChannel::Triangle),
            KeyCode::Digit9 => ApuShortcut::Gain(ApuChannel::Noise),
            KeyCode::Digit0 => ApuShortcut::Gain(ApuChannel::Dmc),
            _ => return false,
        };
        if pressed {
            action.apply(runtime);
        }
        true
    }

    /// Persist the cartridge's battery PRG-RAM to its `.sav` on the way out.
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

    /// Follow the new cartridge's own `.sav`, and the console it asks for
    /// unless the user chose one, as at launch.
    fn media_changed(
        &mut self,
        runtime: &mut Self::Runtime,
        slot: &str,
        path: Option<&Path>,
    ) -> Result<(), String> {
        self.battery_save = None;
        if slot == DEFAULT_CARTRIDGE_SLOT
            && !self.model_chosen
            && let Some(model) = runtime.cartridge_bytes().map(model_for)
            && model != self.model
        {
            self.become_model(runtime, model)
                .map_err(|err| err.to_string())?;
        }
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

/// Eject the disk, or with the drive empty insert `next`. Returns the side
/// to insert next time: the one after the side just ejected, so pressing
/// twice turns a single disk over.
fn flip_disk(runtime: &mut NesRuntime, next: usize) -> usize {
    let count = runtime.disk_side_count();
    if count == 0 {
        return next;
    }
    match runtime.inserted_disk_side() {
        Some(side) => {
            runtime.insert_disk_side(None);
            eprintln!("disk: ejected");
            (side + 1) % count
        }
        None => {
            let side = next % count;
            runtime.insert_disk_side(Some(side));
            eprintln!(
                "disk: disk {} side {}",
                side / 2 + 1,
                if side.is_multiple_of(2) { 'A' } else { 'B' }
            );
            side
        }
    }
}

/// An APU debug shortcut: mute/unmute a channel, or cycle its gain.
enum ApuShortcut {
    Toggle(ApuChannel),
    Gain(ApuChannel),
}

impl ApuShortcut {
    fn apply(self, runtime: &mut NesRuntime) {
        match self {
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

fn map_nes_key(code: KeyCode) -> Option<HostControl> {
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

/// The Power Pad button under a key, by the number printed on side B. The keys
/// are laid out as the mat is, and clear of the controller's.
fn map_power_pad_key(side: MatSide, code: KeyCode) -> Option<&'static [&'static str]> {
    const ROWS: [[KeyCode; 4]; 3] = [
        [KeyCode::KeyR, KeyCode::KeyT, KeyCode::KeyY, KeyCode::KeyU],
        [KeyCode::KeyF, KeyCode::KeyG, KeyCode::KeyH, KeyCode::KeyJ],
        [KeyCode::KeyV, KeyCode::KeyB, KeyCode::KeyN, KeyCode::KeyM],
    ];
    const BUTTONS: [[&[&str]; 4]; 3] = [
        [&["1"], &["2"], &["3"], &["4"]],
        [&["5"], &["6"], &["7"], &["8"]],
        [&["9"], &["10"], &["11"], &["12"]],
    ];
    ROWS.iter().zip(BUTTONS).find_map(|(keys, buttons)| {
        let from_left = keys.iter().position(|key| *key == code)?;
        Some(match side {
            MatSide::A => buttons[3 - from_left],
            MatSide::B => buttons[from_left],
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gamepads_follow_what_is_plugged_in() {
        for (input_devices, ports) in [
            (InputDevices::Controllers, &[2][..]),
            (InputDevices::Zapper, &[]),
            (InputDevices::FourScore, &[2, 3, 4]),
        ] {
            let mut app = Nes::default();
            app.input_devices = input_devices;
            let found: Vec<_> = app
                .ui_system()
                .other_players()
                .iter()
                .map(|player| player.buttons.target(HostControl::South).expect("A"))
                .collect();
            let expected: Vec<_> = ports.iter().map(|&p| ButtonTarget::new(p, "a")).collect();
            assert_eq!(found, expected, "{input_devices:?}");
        }
    }

    #[test]
    fn the_mouse_and_not_a_gamepad_drives_a_paddle() {
        let mut app = Nes::default();
        assert_eq!(app.ui_system().aim_port(), None);
        app.paddle_port = Some(ControllerPort::Two);
        assert_eq!(app.ui_system().aim_port(), Some(2));
        assert!(app.ui_system().other_players().is_empty());
    }

    #[test]
    fn the_keyboard_is_a_power_pad_when_one_is_plugged_in() {
        use KeyCode::*;
        let keys = [
            KeyR, KeyT, KeyY, KeyU, KeyF, KeyG, KeyH, KeyJ, KeyV, KeyB, KeyN, KeyM,
        ];
        let mut app = Nes::default();
        assert!(keys.iter().all(|k| app.ui_system().map_keys(*k).is_none()));
        for (side, numbers) in [
            (MatSide::A, [4, 3, 2, 1, 8, 7, 6, 5, 12, 11, 10, 9]),
            (MatSide::B, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]),
        ] {
            app.power_pad = Some(side);
            let mut runtime = NesRuntime::blank(Model::NesNtsc);
            let mut system = app.ui_system();
            assert!(system.other_players().is_empty(), "port 2 is taken");
            for (key, number) in keys.into_iter().zip(numbers) {
                let name = number.to_string();
                assert_eq!(system.map_keys(key), Some(&[name.as_str()][..]));
                assert_eq!(map_nes_key(key), None, "a controller key");
                assert!(!system.handle_key(&mut runtime, key, true), "a shortcut");
            }
            for key in [KeyX, KeyZ, Enter, ShiftRight, ArrowUp] {
                assert_eq!(system.map_keys(key), None, "the controller's");
            }
        }
    }

    #[test]
    fn maps_controls_to_controller_buttons() {
        assert_eq!(map_nes_key(KeyCode::KeyX), Some(HostControl::South));
        assert_eq!(map_nes_key(KeyCode::KeyZ), Some(HostControl::East));
        assert_eq!(map_nes_key(KeyCode::Enter), Some(HostControl::Start));
        assert_eq!(map_nes_key(KeyCode::ArrowLeft), Some(HostControl::Left));
        assert_eq!(map_nes_key(KeyCode::Digit1), None);
    }

    #[test]
    fn audio_gain_cycles_through_debug_levels() {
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
    fn native_startup_and_switching_use_both_catalogue_regions() {
        let mut app = Nes::default();
        app.no_battery_save = true;
        app.media.push(crate::app::MediaArg {
            slot: "cartridge-1".to_owned(),
            kind: MediaKind::Cartridge,
            path: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../test-data/synthetic-cartridges/nintendo-nes-logo.nes"),
        });
        let mut runtime = app.build_ui_runtime().expect("native runtime");
        let mut system = app.ui_system();
        assert_eq!(system.variants().len(), 3);
        for model in Model::ALL {
            system
                .switch_variant(&mut runtime, model.variant_id())
                .expect("switch");
            assert_eq!(runtime.model(), model);
            assert_eq!(
                runtime.machine().expect("machine").region(),
                model.machine_region()
            );
            assert_eq!(
                system.current_variant().as_deref(),
                Some(model.variant_id())
            );
            assert_eq!(system.frame_ticks(&runtime), model.frame_ticks());
            assert_eq!(
                system.frame_duration(&runtime),
                std::time::Duration::from_secs_f64(
                    model.frame_ticks() as f64 / model.ppu_dot_hz() as f64
                )
            );
        }
        assert!(system.switch_variant(&mut runtime, "secam").is_err());
        assert!(runtime.machine().is_some());
        assert_eq!(system.frame_ticks(&runtime), runtime.model().frame_ticks());
        assert_eq!(system.framebuffer_size(&runtime), (FB_WIDTH, FB_HEIGHT));
    }
}

#[cfg(test)]
mod battery_save_tests {
    use super::*;
    use crate::app::tests::battery_ines;
    use emu198x_shell::{MachineCore, MediaImage, MediaKind, MediaSet};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    const SLOT: &str = "cartridge-1";
    const SAVE_LEN: usize = 0x2000;

    /// A folder of cartridges and saves, removed afterwards.
    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "emu198x-nes-swap-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).expect("folder");
            for (name, code) in [("first.nes", 1), ("second.nes", 2)] {
                let mut rom = battery_ines();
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

        fn app(&self) -> Nes {
            let mut app = Nes::default();
            app.media.push(crate::app::MediaArg {
                slot: SLOT.to_owned(),
                kind: MediaKind::Cartridge,
                path: self.path("first.nes"),
            });
            app
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn open(app: &Nes) -> (NesSystem, NesRuntime) {
        (
            app.ui_system(),
            app.build_ui_runtime().expect("first cartridge"),
        )
    }

    /// Leave `value` in the battery RAM, as a game does.
    fn play(runtime: &mut NesRuntime, value: u8) {
        runtime
            .restore_cartridge_ram(&[value; SAVE_LEN])
            .expect("battery RAM");
    }

    fn ram(runtime: &NesRuntime) -> u8 {
        runtime.cartridge_ram().expect("battery RAM")[0]
    }

    /// Change the cartridge in the order the window does.
    fn swap(system: &mut NesSystem, runtime: &mut NesRuntime, path: &Path) -> Result<(), String> {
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
        swap(&mut system, &mut runtime, &folder.path("second.nes")).expect("swap");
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
        std::fs::write(folder.path("damaged.nes"), b"not a cartridge").expect("file");
        let (mut system, mut runtime) = open(&folder.app());
        play(&mut runtime, 0x11);
        swap(&mut system, &mut runtime, &folder.path("damaged.nes")).expect_err("refused");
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
        let message = swap(&mut system, &mut runtime, &folder.path("second.nes"))
            .expect_err("nowhere to save");
        assert!(message.contains("first.sav"), "{message}");
        assert_eq!(ram(&runtime), 0x11);
    }

    /// A save the emulator could not read may still be good, so it is not
    /// written over.
    #[test]
    fn a_save_that_cannot_be_loaded_is_left_alone() {
        let folder = Folder::new();
        std::fs::create_dir(folder.path("second.sav")).expect("unreadable save");
        let (mut system, mut runtime) = open(&folder.app());
        let message =
            swap(&mut system, &mut runtime, &folder.path("second.nes")).expect_err("unusable save");
        assert!(message.contains("second.sav"), "{message}");
        play(&mut runtime, 0x33);
        system.on_exit(&mut runtime).expect("exit");
        assert!(folder.path("second.sav").is_dir());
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
        swap(&mut system, &mut runtime, &folder.path("second.nes")).expect("swap");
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
        swap(&mut system, &mut runtime, &folder.path("second.nes")).expect("swap");
        assert_ne!(ram(&runtime), 0x22, "not loaded");
        play(&mut runtime, 0x55);
        system.on_exit(&mut runtime).expect("exit");
        assert_eq!(folder.saved("second.sav"), 0x22);
        assert!(!folder.path("first.sav").exists());
    }

    /// A disk takes the cartridge's place, so its RAM is saved first.
    #[test]
    fn a_disk_saves_the_cartridge_it_replaces() {
        let folder = Folder::new();
        let (mut system, mut runtime) = open(&folder.app());
        play(&mut runtime, 0x11);
        system.media_changing(&mut runtime, "disk-1").expect("save");
        system
            .media_changed(&mut runtime, "disk-1", Some(&folder.path("game.fds")))
            .expect("disk");
        play(&mut runtime, 0x12);
        system.on_exit(&mut runtime).expect("exit");
        assert_eq!(folder.saved("first.sav"), 0x11);
        assert!(!folder.path("game.sav").exists());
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
            app.media[0].path = folder.path("second.nes");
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
        swap(&mut system, &mut runtime, &folder.path("second.nes")).expect("swap");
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

    /// A battery cartridge whose NES 2.0 header asks for PAL.
    fn pal_cartridge(folder: &Folder) -> PathBuf {
        let mut image = battery_ines();
        image[7] |= 0x08;
        image[12] = 1;
        let path = folder.path("pal.nes");
        std::fs::write(&path, image).expect("cartridge");
        path
    }

    #[test]
    fn each_cartridge_gets_the_console_it_asks_for() {
        let folder = Folder::new();
        let pal = pal_cartridge(&folder);
        folder.save("pal.sav", 0x22);
        let (mut system, mut runtime) = open(&folder.app());
        assert_eq!(runtime.model(), Model::NesNtsc);
        swap(&mut system, &mut runtime, &pal).expect("swap");
        assert_eq!(runtime.model(), Model::NesPal);
        assert_eq!(
            system.current_variant().as_deref(),
            Some("nintendo-nes-pal")
        );
        assert_eq!(ram(&runtime), 0x22, "its save goes in the new console");
        play(&mut runtime, 0x33);
        // The other's header says nothing, so back to the default.
        swap(&mut system, &mut runtime, &folder.path("first.nes")).expect("swap");
        assert_eq!(folder.saved("pal.sav"), 0x33);
        assert_eq!(runtime.model(), Model::NesNtsc);

        let mut app = folder.app();
        app.media[0].path = pal;
        let (system, runtime) = open(&app);
        assert_eq!(runtime.model(), Model::NesPal, "at launch");
        assert_eq!(
            system.current_variant().as_deref(),
            Some("nintendo-nes-pal")
        );
    }

    #[test]
    fn a_console_the_user_chose_stays() {
        let folder = Folder::new();
        let pal = pal_cartridge(&folder);
        let mut app = folder.app();
        app.chosen_model = Some(Model::NesNtsc);
        let (mut system, mut runtime) = open(&app);
        swap(&mut system, &mut runtime, &pal).expect("swap");
        assert_eq!(runtime.model(), Model::NesNtsc, "chosen at launch");

        app.chosen_model = None;
        app.media[0].path = pal;
        let (mut system, mut runtime) = open(&app);
        system
            .switch_variant(&mut runtime, "nintendo-nes-pal")
            .expect("choose what is already there");
        swap(&mut system, &mut runtime, &folder.path("first.nes")).expect("swap");
        assert_eq!(runtime.model(), Model::NesPal, "chosen from the menu");
    }
}
