//! Interactive UI mode — the default when no automation flag is present.
//!
//! The Atari 7800's first native window, on the shared `emu198x-ui` harness:
//! wgpu video with `raw`/`lcd`/`crt` filters, framed TIA and cartridge audio, and
//! keyboard/gamepad input. The 7800 pad is a digital joystick + two fire
//! buttons — the harness's console path ([`UiSystem::map_key`] +
//! [`UiSystem::button_map`]) — plus the three console switches (Reset / Select
//! / Pause), which the runtime takes as named key events, routed through
//! [`UiSystem::map_keys`]. `--input` swaps the joysticks for a light gun, aimed
//! by the mouse, or for two pairs of paddles, turned by the mouse and the
//! gamepads' sticks; `--paddle` says which the mouse turns. Compiled only with the `ui` Cargo feature; the
//! shared launcher opens the window when no automation flag is given.

use std::time::Duration;

use emu198x_runtime_atari_7800::{Atari7800Runtime, Model};
use emu198x_shell::{
    FamilyRuntime, FirmwareOverrides, FirmwareSet, MachineError, build_replacement,
};
use emu198x_ui::launch::UiApp;
use emu198x_ui::{
    AxisInputMap, AxisTarget, ButtonInputMap, ButtonTarget, HostAxis, HostControl, KeyCode,
    MouseButton, PlayerInputMap, UiSystem, VariantInfo,
};
use std::borrow::Cow;

use crate::app::{Atari7800, Controllers, Paddle};

const DEFAULT_SCALE: u32 = 3;

/// Player-1 control: joystick directions, the two fire buttons, and the two
/// gamepad menu buttons mapped to the console Select / Reset switches. The
/// names are the ones `emu198x-runtime-atari-7800`'s `set_control` understands.
const ATARI_7800_BUTTON_MAP: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::Up, ButtonTarget::new(1, "up")),
    (HostControl::Down, ButtonTarget::new(1, "down")),
    (HostControl::Left, ButtonTarget::new(1, "left")),
    (HostControl::Right, ButtonTarget::new(1, "right")),
    (HostControl::South, ButtonTarget::new(1, "fire")),
    (HostControl::East, ButtonTarget::new(1, "fire2")),
    (HostControl::Start, ButtonTarget::new(1, "select")),
    (HostControl::Select, ButtonTarget::new(1, "reset")),
]);

/// The second player. The console switches stay on the first gamepad.
const SECOND_PLAYER_MAP: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::Up, ButtonTarget::new(2, "up")),
    (HostControl::Down, ButtonTarget::new(2, "down")),
    (HostControl::Left, ButtonTarget::new(2, "left")),
    (HostControl::Right, ButtonTarget::new(2, "right")),
    (HostControl::South, ButtonTarget::new(2, "fire")),
    (HostControl::East, ButtonTarget::new(2, "fire2")),
]);

static OTHER_JOYSTICKS: [PlayerInputMap<'static>; 1] =
    [PlayerInputMap::digital(&SECOND_PLAYER_MAP)];

/// The light gun has a trigger and nothing else. The mouse aims it.
const LIGHT_GUN_MAP: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::South, ButtonTarget::new(1, "fire")),
    (HostControl::East, ButtonTarget::new(1, "fire")),
    (HostControl::Start, ButtonTarget::new(1, "select")),
    (HostControl::Select, ButtonTarget::new(1, "reset")),
]);

// Two paddles share a port: the first is its "x" and the second its "y". Their
// buttons are on the joystick's right and left lines.
const fn paddle_buttons(port: u8, button: &'static str) -> [(HostControl, ButtonTarget); 2] {
    [
        (HostControl::South, ButtonTarget::new(port, button)),
        (HostControl::East, ButtonTarget::new(port, button)),
    ]
}

/// The first gamepad also has the console switches.
const fn first_paddle_buttons(port: u8, button: &'static str) -> [(HostControl, ButtonTarget); 4] {
    let [south, east] = paddle_buttons(port, button);
    [
        south,
        east,
        (HostControl::Start, ButtonTarget::new(1, "select")),
        (HostControl::Select, ButtonTarget::new(1, "reset")),
    ]
}

static FIRST_PADDLE_BUTTONS: [ButtonInputMap; 4] = [
    ButtonInputMap::new(&first_paddle_buttons(1, "right")),
    ButtonInputMap::new(&first_paddle_buttons(1, "left")),
    ButtonInputMap::new(&first_paddle_buttons(2, "right")),
    ButtonInputMap::new(&first_paddle_buttons(2, "left")),
];
static PADDLE_BUTTONS: [ButtonInputMap; 4] = [
    ButtonInputMap::new(&paddle_buttons(1, "right")),
    ButtonInputMap::new(&paddle_buttons(1, "left")),
    ButtonInputMap::new(&paddle_buttons(2, "right")),
    ButtonInputMap::new(&paddle_buttons(2, "left")),
];

static NO_AXES: AxisInputMap = AxisInputMap::new(&[]);
static PADDLE_AXES: [AxisInputMap; 4] = [
    AxisInputMap::new(&[(HostAxis::LeftStickX, AxisTarget::new(1, "x"))]),
    AxisInputMap::new(&[(HostAxis::LeftStickX, AxisTarget::new(1, "y"))]),
    AxisInputMap::new(&[(HostAxis::LeftStickX, AxisTarget::new(2, "x"))]),
    AxisInputMap::new(&[(HostAxis::LeftStickX, AxisTarget::new(2, "y"))]),
];

const fn paddle_player(index: usize) -> PlayerInputMap<'static> {
    PlayerInputMap {
        buttons: &PADDLE_BUTTONS[index],
        axes: &PADDLE_AXES[index],
    }
}

/// The other gamepads' paddles, by the first one's.
static OTHER_PADDLES: [[PlayerInputMap<'static>; 3]; 4] = [
    [paddle_player(1), paddle_player(2), paddle_player(3)],
    [paddle_player(0), paddle_player(2), paddle_player(3)],
    [paddle_player(0), paddle_player(1), paddle_player(3)],
    [paddle_player(0), paddle_player(1), paddle_player(2)],
];

/// Native adapter for the runtime-owned regional catalogue.
pub struct Atari7800System {
    model: Model,
    /// The region the window opened in and the BIOS chosen for it, if the
    /// player asked for one.
    bios: Option<(Model, FirmwareOverrides)>,
    controllers: Controllers,
    first_paddle: Paddle,
}

impl UiApp for Atari7800 {
    type System = Atari7800System;

    fn ui_system(&self) -> Atari7800System {
        Atari7800System {
            model: self.model,
            bios: self
                .wants_bios()
                .then(|| (self.model, self.firmware.clone())),
            controllers: self.controllers,
            first_paddle: self.first_paddle(),
        }
    }
}

/// Each region has its own BIOS, so a file named for one isn't the other's.
fn firmware_for(
    model: Model,
    (launched, firmware): &(Model, FirmwareOverrides),
) -> FirmwareOverrides {
    if model == *launched {
        return firmware.clone();
    }
    let mut other = FirmwareOverrides::none();
    other.dir.clone_from(&firmware.dir);
    other
}

impl UiSystem for Atari7800System {
    type Runtime = Atari7800Runtime;

    fn window_title(&self) -> String {
        "Emu198x | Atari 7800".to_owned()
    }

    fn default_scale(&self) -> u32 {
        DEFAULT_SCALE
    }

    // The 7800 drove a 4:3 TV; its MARIA framebuffer stretches to fill it.

    // The display is CPU-generated; advance whole frames so a slice never
    // captures a half-drawn picture.
    fn input_slices_per_frame(&self) -> u32 {
        1
    }

    fn framebuffer_size(&self, runtime: &Self::Runtime) -> (u32, u32) {
        runtime
            .machine()
            .map(|machine| (machine.framebuffer_width(), machine.framebuffer_height()))
            .unwrap_or((374, 240))
    }

    fn frame_ticks(&self, runtime: &Self::Runtime) -> u64 {
        runtime.native_frame_ticks()
    }

    fn frame_duration(&self, runtime: &Self::Runtime) -> Duration {
        Duration::from_secs_f64(match runtime.model().region() {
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
            operation: "unknown atari-7800 variant",
        })?;
        *runtime =
            match &self.bios {
                Some(bios) => build_replacement(runtime, model, &firmware_for(model, bios))
                    .map_err(|err| MachineError::Host {
                        reason: err.to_string(),
                    })?,
                None => runtime.replacement(model, &FirmwareSet::new())?,
            };
        self.model = model;
        Ok(())
    }

    fn button_map(&self) -> &'static ButtonInputMap {
        match self.controllers {
            Controllers::Joysticks => &ATARI_7800_BUTTON_MAP,
            Controllers::Paddles => &FIRST_PADDLE_BUTTONS[self.first_paddle as usize],
            Controllers::LightGun => &LIGHT_GUN_MAP,
        }
    }

    fn axis_map(&self) -> &'static AxisInputMap {
        match self.controllers {
            Controllers::Joysticks | Controllers::LightGun => &NO_AXES,
            Controllers::Paddles => &PADDLE_AXES[self.first_paddle as usize],
        }
    }

    fn other_players(&self) -> &'static [PlayerInputMap<'static>] {
        match self.controllers {
            Controllers::Joysticks | Controllers::LightGun => &OTHER_JOYSTICKS,
            Controllers::Paddles => &OTHER_PADDLES[self.first_paddle as usize],
        }
    }

    /// The mouse aims the gun, or turns the same paddle as the first gamepad.
    /// The runtime knows which of the port's two that is.
    fn aim_port(&self) -> Option<u8> {
        match self.controllers {
            Controllers::Joysticks => None,
            Controllers::Paddles => Some(self.first_paddle.port()),
            Controllers::LightGun => Some(1),
        }
    }

    /// The left button is the trigger. A port's first paddle has its button on
    /// the joystick's right line, and the second on its left.
    fn map_aim_button(&self, button: MouseButton) -> Option<&'static str> {
        (button == MouseButton::Left).then_some(match self.controllers {
            Controllers::Joysticks | Controllers::LightGun => "fire",
            Controllers::Paddles if self.first_paddle.is_second() => "left",
            Controllers::Paddles => "right",
        })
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
        // The three console switches — named key events, distinct from the
        // harness's F12-reset.
        Some(match code {
            KeyCode::Enter | KeyCode::NumpadEnter => &["select"],
            KeyCode::Backspace => &["reset"],
            KeyCode::Delete => &["pause"],
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu198x_shell::launch::MachineApp;
    use emu198x_shell::{
        HostIo, InputEvent, MachineCore, NullAudioSink, NullFrameSink, NullTraceSink,
    };

    #[test]
    fn selector_switches_live_region_and_preserves_cartridge() {
        let app = Atari7800::default();
        let mut system = app.ui_system();
        let mut runtime =
            Atari7800Runtime::new(Model::default(), vec![0x5a; 16384]).expect("runtime");
        assert_eq!(system.variants().len(), 2);
        for model in Model::ALL {
            system
                .switch_variant(&mut runtime, model.variant_id())
                .expect("switch");
            assert_eq!(
                system.current_variant().as_deref(),
                Some(model.variant_id())
            );
            assert_eq!(runtime.model(), model);
            assert_eq!(system.frame_ticks(&runtime), model.frame_ticks());
            let pal = model.region() == emu198x_shell::Region::Pal;
            assert_eq!(
                system.framebuffer_size(&runtime),
                (if pal { 368 } else { 374 }, if pal { 288 } else { 240 })
            );
            let expected_seconds = if pal { 1.0 / 50.0 } else { 1.0 / 60.0 };
            assert_eq!(
                system.frame_duration(&runtime),
                std::time::Duration::from_secs_f64(expected_seconds)
            );
            assert_eq!(runtime.machine().expect("machine").peek(49152), 0x5a);
        }
        let before = system.current_variant();
        assert!(system.switch_variant(&mut runtime, "unknown").is_err());
        assert_eq!(system.current_variant(), before);
    }

    /// Cartridges and regions change in the window without the choice made at
    /// launch changing. Each BIOS here is a file the switch has to find again.
    #[test]
    fn the_bios_choice_outlives_cartridges_and_regions() {
        let dir = std::env::temp_dir().join(format!("atari-7800-window-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("ROM directory");
        for (file, size) in [("7800.u7", 0x1000), ("c300558-001b.u7", 0x4000)] {
            std::fs::write(dir.join(file), vec![0xEA; size]).expect("BIOS");
        }
        for wanted in [false, true] {
            let mut app = Atari7800::default();
            if wanted {
                app.firmware.dir = Some(dir.clone());
            }
            let mut system = app.ui_system();
            let mut runtime = app.build_mcp_runtime().expect("console");
            for model in [Model::A7800Pal, Model::A7800Ntsc] {
                runtime
                    .insert_cartridge(vec![0x5a; 16384])
                    .expect("cartridge");
                let installed = |runtime: &Atari7800Runtime| {
                    let machine = runtime.machine().expect("machine");
                    assert_eq!(machine.peek(0xF000), if wanted { 0xEA } else { 0x5a });
                    machine.console_rom().is_some()
                };
                assert_eq!(installed(&runtime), wanted);
                system
                    .switch_variant(&mut runtime, model.variant_id())
                    .expect("switch");
                assert_eq!(installed(&runtime), wanted);
            }
        }
        std::fs::remove_dir_all(dir).expect("clean up");
    }

    /// Steers `app`'s first gamepad and mouse, and says what the console has:
    /// the joystick lines, then bit 7 of each `INPT` register.
    fn played(app: &Atari7800, events: &[InputEvent]) -> (u8, [bool; 6]) {
        // Copies SWCHA, then INPT0 to INPT5, to RAM at $1800 for ever, without
        // emptying the paddle capacitors.
        let mut program = vec![0xA9, 0x0E, 0x85, 0x20, 0xAD, 0x80, 0x02, 0x8D, 0x00, 0x18];
        for n in 0..6 {
            program.extend([0xAD, 0x08 + n, 0x00, 0x8D, 0x01 + n, 0x18]);
        }
        program.extend([0x4C, 0x04, 0x80]);
        let mut rom = vec![0xEA; 0x8000];
        rom[..program.len()].copy_from_slice(&program);
        for vector in [0x7FFA, 0x7FFC, 0x7FFE] {
            rom[vector..vector + 2].copy_from_slice(&[0x00, 0x80]);
        }
        let mut runtime = app.build_mcp_runtime().expect("runtime");
        runtime.insert_cartridge(rom).expect("cartridge");
        runtime
            .run_frame(&mut HostIo {
                input_events: events,
                frame_sink: &mut NullFrameSink,
                audio_sink: &mut NullAudioSink,
                trace_sink: &mut NullTraceSink,
            })
            .expect("runs");
        let machine = runtime.machine().expect("machine");
        (
            machine.peek(0x1800),
            [0, 1, 2, 3, 4, 5].map(|n| machine.peek(0x1801 + n) & 0x80 != 0),
        )
    }

    /// What the window sends for the mouse at the right edge with its left
    /// button held.
    fn mouse(system: &Atari7800System) -> [InputEvent; 2] {
        let port = system.aim_port().expect("the mouse is in use");
        let name = system.map_aim_button(MouseButton::Left).expect("button");
        [
            InputEvent::Aim {
                port,
                at: Some((i16::MAX, 0)),
            },
            InputEvent::Button {
                port,
                name: name.into(),
                pressed: true,
            },
        ]
    }

    #[test]
    fn the_mouse_does_nothing_with_joysticks() {
        let app = Atari7800::default();
        assert_eq!(app.ui_system().aim_port(), None);
        let idle = (0xFF, [false, false, false, false, true, true]);
        assert_eq!(played(&app, &[]), idle);
    }

    #[test]
    fn the_mouse_aims_and_fires_the_light_gun() {
        let app = Atari7800 {
            controllers: Controllers::LightGun,
            ..Atari7800::default()
        };
        let system = app.ui_system();
        assert_eq!(system.map_aim_button(MouseButton::Right), None);
        assert_eq!(played(&app, &[]).0, 0xEF);
        assert_eq!(played(&app, &mouse(&system)).0, 0xFF);
        // The stick has nothing to do, and player 2 has a joystick.
        assert_eq!(system.button_map().target(HostControl::Up), None);
        let other = system.other_players();
        assert_eq!(
            other[0].buttons.target(HostControl::Up),
            Some(ButtonTarget::new(2, "up"))
        );
    }

    #[test]
    fn the_mouse_and_four_gamepads_turn_the_paddles() {
        let paddles = [
            (1, "x", "right"),
            (1, "y", "left"),
            (2, "x", "right"),
            (2, "y", "left"),
        ];
        for ((first, order), held) in Paddle::ALL
            .into_iter()
            .zip([[0, 1, 2, 3], [1, 0, 2, 3], [2, 0, 1, 3], [3, 0, 1, 2]])
            .zip([0x7F, 0xBF, 0xF7, 0xFB])
        {
            let app = Atari7800 {
                controllers: Controllers::Paddles,
                chosen_paddle: Some(first),
                ..Atari7800::default()
            };
            let system = app.ui_system();
            let first_player = PlayerInputMap {
                buttons: system.button_map(),
                axes: system.axis_map(),
            };
            let players: Vec<_> = std::iter::once(&first_player)
                .chain(system.other_players())
                .map(|player| {
                    (
                        player.axes.target(HostAxis::LeftStickX),
                        player.buttons.target(HostControl::South),
                    )
                })
                .collect();
            let expected = order.map(|index| {
                let (port, axis, button) = paddles[index];
                (
                    Some(AxisTarget::new(port, axis)),
                    Some(ButtonTarget::new(port, button)),
                )
            });
            assert_eq!(players, expected, "{first:?} first");
            // Only the mouse's paddle charges its line within a frame.
            let charged = [0, 1, 2, 3].map(|line| line == order[0]);
            let (lines, inputs) = played(&app, &mouse(&system));
            assert_eq!(lines, held, "{first:?}");
            assert_eq!(inputs[..4], charged, "{first:?}");
        }
    }

    #[test]
    fn pad_on_map_key_and_console_switches_on_map_keys() {
        let sys = Atari7800::default().ui_system();
        assert_eq!(sys.map_key(KeyCode::ArrowLeft), Some(HostControl::Left));
        assert_eq!(sys.map_key(KeyCode::KeyZ), Some(HostControl::South));
        assert_eq!(sys.map_key(KeyCode::KeyX), Some(HostControl::East));
        assert_eq!(sys.map_keys(KeyCode::Enter), Some(&["select"][..]));
        assert_eq!(sys.map_keys(KeyCode::Backspace), Some(&["reset"][..]));
        assert_eq!(sys.map_keys(KeyCode::Delete), Some(&["pause"][..]));
        // No double-routing.
        assert_eq!(sys.map_keys(KeyCode::ArrowLeft), None);
        assert_eq!(sys.map_key(KeyCode::Enter), None);
    }
}
