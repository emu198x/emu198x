//! Interactive UI mode — the default when no automation flag is present.
//!
//! A native Atari 2600 window built on the shared `emu198x-ui` harness: wgpu
//! video with `raw`/`lcd`/`crt` filters, framed TIA audio, and keyboard/gamepad
//! input. `--input paddles` swaps the joysticks for two pairs of paddles, turned
//! by the mouse and the gamepads' sticks. Compiled only with the `ui` Cargo
//! feature; the shared launcher opens the window when no automation flag is
//! given.

use emu198x_runtime_atari_2600::{Atari2600Runtime, Model};
use emu198x_shell::Region;
use emu198x_shell::{FamilyRuntime, FirmwareOverrides, MachineError, build_replacement};
use emu198x_ui::launch::UiApp;
use emu198x_ui::{
    AxisInputMap, AxisTarget, ButtonInputMap, ButtonTarget, HostAxis, HostControl, KeyCode,
    MouseButton, PlayerInputMap, UiSystem, VariantInfo,
};
use std::borrow::Cow;

use crate::app::{Atari2600, Controllers};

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
const PADDLE_1_BUTTONS: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::South, ButtonTarget::new(1, "right")),
    (HostControl::East, ButtonTarget::new(1, "right")),
    (HostControl::Start, ButtonTarget::new(1, "reset")),
    (HostControl::Select, ButtonTarget::new(1, "select")),
]);
const PADDLE_2_BUTTONS: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::South, ButtonTarget::new(1, "left")),
    (HostControl::East, ButtonTarget::new(1, "left")),
]);
const PADDLE_3_BUTTONS: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::South, ButtonTarget::new(2, "right")),
    (HostControl::East, ButtonTarget::new(2, "right")),
]);
const PADDLE_4_BUTTONS: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::South, ButtonTarget::new(2, "left")),
    (HostControl::East, ButtonTarget::new(2, "left")),
]);

static NO_AXES: AxisInputMap = AxisInputMap::new(&[]);
static PADDLE_1_AXIS: AxisInputMap =
    AxisInputMap::new(&[(HostAxis::LeftStickX, AxisTarget::new(1, "x"))]);
const PADDLE_2_AXIS: AxisInputMap =
    AxisInputMap::new(&[(HostAxis::LeftStickX, AxisTarget::new(1, "y"))]);
const PADDLE_3_AXIS: AxisInputMap =
    AxisInputMap::new(&[(HostAxis::LeftStickX, AxisTarget::new(2, "x"))]);
const PADDLE_4_AXIS: AxisInputMap =
    AxisInputMap::new(&[(HostAxis::LeftStickX, AxisTarget::new(2, "y"))]);

static OTHER_PADDLES: [PlayerInputMap<'static>; 3] = [
    PlayerInputMap {
        buttons: &PADDLE_2_BUTTONS,
        axes: &PADDLE_2_AXIS,
    },
    PlayerInputMap {
        buttons: &PADDLE_3_BUTTONS,
        axes: &PADDLE_3_AXIS,
    },
    PlayerInputMap {
        buttons: &PADDLE_4_BUTTONS,
        axes: &PADDLE_4_AXIS,
    },
];

/// The Atari 2600 as a [`UiSystem`] for the shared harness.
pub struct Atari2600System {
    model: Model,
    controllers: Controllers,
}

impl UiApp for Atari2600 {
    type System = Atari2600System;

    fn ui_system(&self) -> Atari2600System {
        Atari2600System {
            model: self.model,
            controllers: self.controllers,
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
            Controllers::Joysticks => &OTHER_JOYSTICKS,
            Controllers::Paddles => &OTHER_PADDLES,
        }
    }

    /// The mouse turns the first paddle.
    fn aim_port(&self) -> Option<u8> {
        (self.controllers == Controllers::Paddles).then_some(1)
    }

    /// The first paddle's button is the joystick's right line.
    fn map_aim_button(&self, button: MouseButton) -> Option<&'static str> {
        (button == MouseButton::Left).then_some("right")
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

    #[test]
    fn the_mouse_and_four_gamepads_turn_the_paddles() {
        let system = Atari2600 {
            controllers: Controllers::Paddles,
            ..Atari2600::default()
        }
        .ui_system();
        assert_eq!(system.aim_port(), Some(1));
        assert_eq!(system.map_aim_button(MouseButton::Left), Some("right"));
        assert_eq!(system.map_aim_button(MouseButton::Right), None);
        let first = PlayerInputMap {
            buttons: system.button_map(),
            axes: system.axis_map(),
        };
        let players: Vec<_> = std::iter::once(&first)
            .chain(system.other_players())
            .map(|player| {
                (
                    player.axes.target(HostAxis::LeftStickX),
                    player.buttons.target(HostControl::South),
                )
            })
            .collect();
        let paddle = |port, axis, button| {
            (
                Some(AxisTarget::new(port, axis)),
                Some(ButtonTarget::new(port, button)),
            )
        };
        assert_eq!(
            players,
            [
                paddle(1, "x", "right"),
                paddle(1, "y", "left"),
                paddle(2, "x", "right"),
                paddle(2, "y", "left"),
            ]
        );
        // A joystick's directions share the paddles' button lines.
        assert_eq!(first.buttons.target(HostControl::Left), None);
        assert_eq!(
            first.buttons.target(HostControl::Start),
            Some(ButtonTarget::new(1, "reset"))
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

    #[test]
    fn the_mouse_turns_and_fires_the_first_paddle() {
        let system = Atari2600 {
            controllers: Controllers::Paddles,
            ..Atari2600::default()
        }
        .ui_system();
        let port = system.aim_port().expect("paddles follow the mouse");
        let name = system.map_aim_button(MouseButton::Left).expect("button");
        let mut runtime =
            Atari2600Runtime::new(Model::default(), paddle_reader()).expect("runtime");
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
        assert_eq!(seen(&runtime), (0x7F, [true, false, false, false]));
    }
}
