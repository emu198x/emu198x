//! Interactive UI mode — the default when no automation flag is present.
//!
//! A native Atari 2600 window built on the shared `emu198x-ui` harness: wgpu
//! video with `raw`/`lcd`/`crt` filters, framed TIA audio, and keyboard/gamepad
//! input. `--input paddles` swaps the joysticks for two pairs of paddles, turned
//! by the mouse and the gamepads' sticks; `--paddle` says which the mouse turns.
//! Compiled only with the `ui` Cargo feature; the shared launcher opens the
//! window when no automation flag is given.

use emu198x_runtime_atari_2600::{Atari2600Runtime, Model};
use emu198x_shell::Region;
use emu198x_shell::{FamilyRuntime, FirmwareOverrides, MachineError, build_replacement};
use emu198x_ui::launch::UiApp;
use emu198x_ui::{
    AxisInputMap, AxisTarget, ButtonInputMap, ButtonTarget, HostAxis, HostControl, KeyCode,
    MouseButton, PlayerInputMap, UiSystem, VariantInfo,
};
use std::borrow::Cow;

use crate::app::{Atari2600, Controllers, Paddle};

const DEFAULT_SCALE: u32 = 3;
const NTSC_COLOUR_HZ: f64 = 3_579_545.0;
const PAL_COLOUR_HZ: f64 = 3_546_894.0;

/// Joystick directions + fire (port 1) and the console RESET/SELECT switches.
/// The runtime ignores the port on the console switches, so port 1 is fine.
const ATARI_2600_BUTTON_MAP: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::Up, ButtonTarget::new(1, "up")),
    (HostControl::Down, ButtonTarget::new(1, "down")),
    (HostControl::Left, ButtonTarget::new(1, "left")),
    (HostControl::Right, ButtonTarget::new(1, "right")),
    (HostControl::South, ButtonTarget::new(1, "fire")),
    (HostControl::East, ButtonTarget::new(1, "fire")),
    (HostControl::Start, ButtonTarget::new(1, "reset")),
    (HostControl::Select, ButtonTarget::new(1, "select")),
]);

/// The second player. The console switches stay on the first gamepad.
const SECOND_PLAYER_MAP: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::Up, ButtonTarget::new(2, "up")),
    (HostControl::Down, ButtonTarget::new(2, "down")),
    (HostControl::Left, ButtonTarget::new(2, "left")),
    (HostControl::Right, ButtonTarget::new(2, "right")),
    (HostControl::South, ButtonTarget::new(2, "fire")),
    (HostControl::East, ButtonTarget::new(2, "fire")),
]);

static OTHER_JOYSTICKS: [PlayerInputMap<'static>; 1] =
    [PlayerInputMap::digital(&SECOND_PLAYER_MAP)];

// Two paddles share a jack: the first is its "x" and the second its "y". Their
// buttons are on the joystick's right and left lines.
const fn paddle_buttons(jack: u8, button: &'static str) -> [(HostControl, ButtonTarget); 2] {
    [
        (HostControl::South, ButtonTarget::new(jack, button)),
        (HostControl::East, ButtonTarget::new(jack, button)),
    ]
}

/// The first gamepad also has the console switches.
const fn first_paddle_buttons(jack: u8, button: &'static str) -> [(HostControl, ButtonTarget); 4] {
    let [south, east] = paddle_buttons(jack, button);
    [
        south,
        east,
        (HostControl::Start, ButtonTarget::new(1, "reset")),
        (HostControl::Select, ButtonTarget::new(1, "select")),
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

/// The Atari 2600 as a [`UiSystem`] for the shared harness.
pub struct Atari2600System {
    model: Model,
    controllers: Controllers,
    first_paddle: Paddle,
}

impl UiApp for Atari2600 {
    type System = Atari2600System;

    fn ui_system(&self) -> Atari2600System {
        Atari2600System {
            model: self.model,
            controllers: self.controllers,
            first_paddle: self.first_paddle(),
        }
    }
}

impl UiSystem for Atari2600System {
    type Runtime = Atari2600Runtime;

    fn window_title(&self) -> String {
        "Emu198x | Atari 2600".to_owned()
    }

    fn default_scale(&self) -> u32 {
        DEFAULT_SCALE
    }

    // The 2600 drove a 4:3 TV. The harness derives the horizontal pixel stretch
    // from this and the cropped window height, matching Stella's proportions
    // (whose 160-wide framebuffer displays at a 4:3 viewable).

    // The runtime advances in whole frames, so a sub-frame target would
    // overshoot — run exactly one frame per slice.
    fn input_slices_per_frame(&self) -> u32 {
        1
    }

    fn framebuffer_size(&self, runtime: &Self::Runtime) -> (u32, u32) {
        runtime
            .machine()
            .map(|machine| {
                // Visible window — the runtime crops the HBLANK margin and the
                // VBLANK/overscan lines out of the frames it presents, so the
                // window must match that cropped size, not the full raster.
                (
                    machine.visible_framebuffer_width(),
                    machine.visible_framebuffer_height(),
                )
            })
            .unwrap_or((160, 240))
    }

    fn frame_ticks(&self, runtime: &Self::Runtime) -> u64 {
        runtime.native_frame_ticks()
    }

    fn frame_duration(&self, runtime: &Self::Runtime) -> std::time::Duration {
        let hz = match runtime.model().region() {
            Region::Pal => PAL_COLOUR_HZ,
            _ => NTSC_COLOUR_HZ,
        };
        std::time::Duration::from_secs_f64(self.frame_ticks(runtime) as f64 / hz)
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
            operation: "unknown atari-2600 variant",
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
            Controllers::Joysticks => &ATARI_2600_BUTTON_MAP,
            Controllers::Paddles => &FIRST_PADDLE_BUTTONS[self.first_paddle as usize],
        }
    }

    fn axis_map(&self) -> &'static AxisInputMap {
        match self.controllers {
            Controllers::Joysticks => &NO_AXES,
            Controllers::Paddles => &PADDLE_AXES[self.first_paddle as usize],
        }
    }

    fn other_players(&self) -> &'static [PlayerInputMap<'static>] {
        match self.controllers {
            Controllers::Joysticks => &OTHER_JOYSTICKS,
            Controllers::Paddles => &OTHER_PADDLES[self.first_paddle as usize],
        }
    }

    /// The mouse turns the same paddle as the first gamepad. The runtime knows
    /// which of the jack's two that is.
    fn aim_port(&self) -> Option<u8> {
        (self.controllers == Controllers::Paddles).then_some(self.first_paddle.jack())
    }

    /// A jack's first paddle has its button on the joystick's right line, and
    /// the second on its left.
    fn map_aim_button(&self, button: MouseButton) -> Option<&'static str> {
        (button == MouseButton::Left).then_some(if self.first_paddle.is_second() {
            "left"
        } else {
            "right"
        })
    }

    fn map_key(&self, code: KeyCode) -> Option<HostControl> {
        Some(match code {
            KeyCode::ArrowUp => HostControl::Up,
            KeyCode::ArrowDown => HostControl::Down,
            KeyCode::ArrowLeft => HostControl::Left,
            KeyCode::ArrowRight => HostControl::Right,
            KeyCode::KeyX | KeyCode::KeyZ | KeyCode::Space => HostControl::South,
            KeyCode::Enter | KeyCode::NumpadEnter => HostControl::Start,
            KeyCode::ShiftRight => HostControl::Select,
            _ => return None,
        })
    }

    /// Report a halted 6507 — a JAM/stop-code, almost always a corrupted ROM
    /// dump (a bad bank decodes a stop-code that hangs the CPU). F12 resets to
    /// clear it.
    fn halt_status(&self, runtime: &Self::Runtime) -> Option<String> {
        let cpu = runtime.machine()?.cpu();
        cpu.halted.then(|| {
            format!(
                "CPU halted (JAM) at ${:04X} — likely a bad ROM dump",
                cpu.regs.pc
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu198x_runtime_atari_2600::Model;
    use emu198x_shell::launch::MachineApp;
    use emu198x_shell::{
        HostIo, InputEvent, MachineCore, NullAudioSink, NullFrameSink, NullTraceSink,
    };

    #[test]
    fn selector_switches_live_region_and_preserves_cartridge() {
        let app = Atari2600::default();
        let mut system = app.ui_system();
        let mut runtime =
            Atari2600Runtime::new(Model::default(), vec![0x5a; 4096]).expect("runtime");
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
                (160, if pal { 288 } else { 240 })
            );
            let expected_seconds =
                (model.frame_ticks() as f64) / if pal { PAL_COLOUR_HZ } else { NTSC_COLOUR_HZ };
            assert_eq!(
                system.frame_duration(&runtime),
                std::time::Duration::from_secs_f64(expected_seconds)
            );
            assert_eq!(runtime.machine().expect("machine").peek(4096), 0x5a);
        }
        let before = system.current_variant();
        assert!(system.switch_variant(&mut runtime, "unknown").is_err());
        assert_eq!(system.current_variant(), before);
    }

    #[test]
    fn system_frame_ticks_match_region() {
        let sys = Atari2600::default().ui_system();
        let ntsc = Atari2600Runtime::blank(Model::Vcs2600Ntsc);
        let pal = Atari2600Runtime::blank(Model::Vcs2600Pal);
        assert_eq!(sys.frame_ticks(&ntsc), 262 * 228);
        assert_eq!(sys.frame_ticks(&pal), 312 * 228);
    }

    #[test]
    fn maps_joystick_and_console_keys() {
        let sys = Atari2600::default().ui_system();
        assert_eq!(sys.map_key(KeyCode::ArrowLeft), Some(HostControl::Left));
        assert_eq!(sys.map_key(KeyCode::KeyX), Some(HostControl::South));
        assert_eq!(sys.map_key(KeyCode::Enter), Some(HostControl::Start));
        assert_eq!(sys.map_key(KeyCode::ShiftRight), Some(HostControl::Select));
        assert_eq!(sys.map_key(KeyCode::KeyQ), None);
    }

    /// The app with paddles plugged in and the mouse on `paddle`.
    fn with_paddle(paddle: Paddle) -> Atari2600 {
        Atari2600 {
            controllers: Controllers::Paddles,
            chosen_paddle: Some(paddle),
            ..Atari2600::default()
        }
    }

    /// What each gamepad's stick and south button reach, in order.
    fn players(system: &Atari2600System) -> Vec<(Option<AxisTarget>, Option<ButtonTarget>)> {
        let first = PlayerInputMap {
            buttons: system.button_map(),
            axes: system.axis_map(),
        };
        std::iter::once(&first)
            .chain(system.other_players())
            .map(|player| {
                (
                    player.axes.target(HostAxis::LeftStickX),
                    player.buttons.target(HostControl::South),
                )
            })
            .collect()
    }

    #[test]
    fn the_mouse_and_four_gamepads_turn_the_paddles() {
        let paddles = [
            (1, "x", "right"),
            (1, "y", "left"),
            (2, "x", "right"),
            (2, "y", "left"),
        ];
        for (first, order) in
            Paddle::ALL
                .into_iter()
                .zip([[0, 1, 2, 3], [1, 0, 2, 3], [2, 0, 1, 3], [3, 0, 1, 2]])
        {
            let system = with_paddle(first).ui_system();
            let (port, _, button) = paddles[order[0]];
            assert_eq!(system.aim_port(), Some(port));
            assert_eq!(system.map_aim_button(MouseButton::Left), Some(button));
            assert_eq!(system.map_aim_button(MouseButton::Right), None);
            let expected = order.map(|index| {
                let (port, axis, button) = paddles[index];
                (
                    Some(AxisTarget::new(port, axis)),
                    Some(ButtonTarget::new(port, button)),
                )
            });
            assert_eq!(players(&system), expected, "{first:?} first");
            // A joystick's directions share the paddles' button lines.
            assert_eq!(system.button_map().target(HostControl::Left), None);
            assert_eq!(
                system.button_map().target(HostControl::Start),
                Some(ButtonTarget::new(1, "reset"))
            );
        }
    }

    #[test]
    fn the_mouse_has_the_first_paddle_by_default() {
        let app = Atari2600 {
            controllers: Controllers::Paddles,
            ..Atari2600::default()
        };
        assert_eq!(
            players(&app.ui_system()),
            players(&with_paddle(Paddle::One).ui_system())
        );
    }

    #[test]
    fn joysticks_are_plugged_in_by_default() {
        let system = Atari2600::default().ui_system();
        assert_eq!(system.aim_port(), None);
        assert_eq!(system.axis_map().target(HostAxis::LeftStickX), None);
        assert_eq!(
            system.other_players()[0].buttons.target(HostControl::Left),
            Some(ButtonTarget::new(2, "left"))
        );
    }

    /// A cartridge that reads the controllers as a game does, for ever: it
    /// empties the paddle capacitors, waits 40 lines, and copies SWCHA to $80
    /// and INPT0-3 to $81-$84.
    fn paddle_reader() -> Vec<u8> {
        let mut rom = vec![0xEA; 4096];
        let program = [
            0xA9, 0x80, 0x85, 0x01, // LDA #$80 : STA VBLANK
            0xA9, 0x00, 0x85, 0x01, // LDA #0 : STA VBLANK
            0xA2, 0x28, // LDX #40
            0x85, 0x02, 0xCA, 0xD0, 0xFB, // STA WSYNC : DEX : BNE
            0xAD, 0x80, 0x02, 0x85, 0x80, // LDA SWCHA : STA $80
            0xA2, 0x03, // LDX #3
            0xB5, 0x08, 0x95, 0x81, 0xCA, 0x10, 0xF9, // LDA INPT0,X : STA $81,X : DEX : BPL
            0x4C, 0x00, 0x10, // JMP $1000
        ];
        rom[..program.len()].copy_from_slice(&program);
        rom[0x0FFC..0x0FFE].copy_from_slice(&[0x00, 0x10]);
        rom
    }

    /// The SWCHA byte the program saw, and which paddles had charged.
    fn seen(runtime: &Atari2600Runtime) -> (u8, [bool; 4]) {
        let machine = runtime.machine().expect("machine");
        let charged = [0x81, 0x82, 0x83, 0x84].map(|at| machine.peek(at) & 0x80 != 0);
        (machine.peek(0x80), charged)
    }

    fn run(runtime: &mut Atari2600Runtime, input_events: &[InputEvent]) {
        runtime
            .run_frame(&mut HostIo {
                input_events,
                frame_sink: &mut NullFrameSink,
                audio_sink: &mut NullAudioSink,
                trace_sink: &mut NullTraceSink,
            })
            .expect("frame");
    }

    #[test]
    fn each_paddle_reaches_its_own_lines() {
        let system = Atari2600 {
            controllers: Controllers::Paddles,
            ..Atari2600::default()
        }
        .ui_system();
        let first = PlayerInputMap {
            buttons: system.button_map(),
            axes: system.axis_map(),
        };
        let players = std::iter::once(&first).chain(system.other_players());
        for (paddle, (player, held)) in players.zip([0x7F, 0xBF, 0xF7, 0xFB]).enumerate() {
            let mut runtime =
                Atari2600Runtime::new(Model::default(), paddle_reader()).expect("runtime");
            let turned = player.axes.event(HostAxis::LeftStickX, 1.0).expect("axis");
            let pressed = player
                .buttons
                .event(HostControl::South, true)
                .expect("fire");
            run(&mut runtime, &[turned, pressed]);
            let charged = [0, 1, 2, 3].map(|line| line == paddle);
            assert_eq!(seen(&runtime), (held, charged), "paddle {}", paddle + 1);
        }
    }

    /// A console launched as `app` says, with the cartridge in it.
    fn launched(app: &Atari2600) -> Atari2600Runtime {
        let mut runtime = app.build_mcp_runtime().expect("runtime");
        runtime.insert_cartridge(paddle_reader()).expect("cart");
        runtime
    }

    #[test]
    fn the_mouse_turns_and_fires_the_chosen_paddle() {
        for (index, (paddle, held)) in Paddle::ALL
            .into_iter()
            .zip([0x7F, 0xBF, 0xF7, 0xFB])
            .enumerate()
        {
            let app = with_paddle(paddle);
            let system = app.ui_system();
            let port = system.aim_port().expect("paddles follow the mouse");
            let name = system.map_aim_button(MouseButton::Left).expect("button");
            let mut runtime = launched(&app);
            let events = [
                InputEvent::Aim {
                    port,
                    at: Some((i16::MAX, 0)),
                },
                InputEvent::Button {
                    port,
                    name: name.into(),
                    pressed: true,
                },
            ];
            run(&mut runtime, &events);
            let charged = [0, 1, 2, 3].map(|line| line == index);
            assert_eq!(seen(&runtime), (held, charged), "{paddle:?}");
        }
    }

    /// An idle paddle charges its line in two or three frames.
    #[test]
    fn joysticks_leave_the_paddle_lines_empty() {
        // A cartridge that leaves the capacitors alone: JMP to itself.
        let mut rom = vec![0xEA; 4096];
        rom[..3].copy_from_slice(&[0x4C, 0x00, 0x10]);
        rom[0x0FFC..0x0FFE].copy_from_slice(&[0x00, 0x10]);
        for (controllers, charges) in [
            (Controllers::Joysticks, false),
            (Controllers::Paddles, true),
        ] {
            let app = Atari2600 {
                controllers,
                ..Atari2600::default()
            };
            let mut runtime = app.build_mcp_runtime().expect("runtime");
            runtime.insert_cartridge(rom.clone()).expect("cart");
            for _ in 0..4 {
                run(&mut runtime, &[]);
            }
            let tia = runtime.machine().expect("machine").tia();
            for inpt in 8..12 {
                assert_eq!(tia.read(inpt) & 0x80 != 0, charges, "{controllers:?}");
            }
        }
    }
}
