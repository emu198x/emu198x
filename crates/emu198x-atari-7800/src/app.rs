//! The Atari 7800 as a [`MachineApp`]: its flags, runtime, and report fields.

use std::path::PathBuf;

use emu198x_runtime_atari_7800::{
    Atari7800Runtime, Atari7800SessionQueryProvider, BIOS_FIRMWARE_ID, Model, PortDevice,
};
use emu198x_shell::launch::{Args, LaunchError, MachineApp, read_media};
use emu198x_shell::{FirmwareOverrides, MediaKind, build_variant};
use serde_json::{Map, Value};

/// The variables that ask for a BIOS: one file per region, then the directory.
const BIOS_VARIABLES: [&str; 3] = [
    "EMU198X_A7800_BIOS",
    "EMU198X_A7800_PAL_BIOS",
    "EMU198X_A7800_ROM_DIR",
];

/// What is plugged into the controller ports.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Controllers {
    /// A joystick in each.
    #[default]
    Joysticks,
    /// A pair of paddles in each, one of them turned by the mouse.
    Paddles,
    /// An XG-1 light gun in the left port, aimed by the mouse, and a joystick
    /// in the right.
    LightGun,
}

impl Controllers {
    /// What is in the left port and the right.
    fn devices(self) -> [PortDevice; 2] {
        match self {
            Self::Joysticks => [PortDevice::Controller; 2],
            Self::Paddles => [PortDevice::Paddles; 2],
            Self::LightGun => [PortDevice::LightGun, PortDevice::Controller],
        }
    }
}

/// One of the four paddles, in the order of the lines they charge: the first
/// two are in the left port.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Paddle {
    #[default]
    One,
    Two,
    Three,
    Four,
}

impl Paddle {
    #[cfg(test)]
    pub const ALL: [Self; 4] = [Self::One, Self::Two, Self::Three, Self::Four];

    /// The controller port it is in, 1 (left) or 2.
    pub fn port(self) -> u8 {
        match self {
            Self::One | Self::Two => 1,
            Self::Three | Self::Four => 2,
        }
    }

    /// Whether it is the second of its pair.
    pub fn is_second(self) -> bool {
        matches!(self, Self::Two | Self::Four)
    }
}

/// The machine configuration the flags build up.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Atari7800 {
    /// `--cart PATH`, or the one positional argument.
    pub cart: Option<PathBuf>,
    pub model: Model,
    /// Where to find the console's optional BIOS.
    pub firmware: FirmwareOverrides,
    /// `--use-bios`: start through the installed BIOS.
    pub use_bios: bool,
    /// `--input`: what the window's mouse and gamepads stand in for.
    pub controllers: Controllers,
    /// `--paddle`, if it was given: see [`Atari7800::first_paddle`].
    pub chosen_paddle: Option<Paddle>,
}

impl Atari7800 {
    /// The paddle that the mouse and the first gamepad turn.
    pub fn first_paddle(&self) -> Paddle {
        self.chosen_paddle.unwrap_or_default()
    }

    /// Whether the player asked for a BIOS. Without that an installed one is
    /// left alone: the NTSC BIOS refuses unsigned cartridges, and the screen
    /// is then black.
    pub fn wants_bios(&self) -> bool {
        self.flags_want_bios()
            || BIOS_VARIABLES
                .iter()
                .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
    }

    fn flags_want_bios(&self) -> bool {
        self.use_bios || self.firmware != FirmwareOverrides::none()
    }
}

impl MachineApp for Atari7800 {
    type Runtime = Atari7800Runtime;
    type Query = Atari7800SessionQueryProvider;

    const BIN_NAME: &'static str = "emu198x-atari-7800";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");
    const MACHINE_OPTIONS: &'static str =
        "    --cart PATH     Atari 7800 cartridge ROM (.a78 / .bin), or a .zip
                    of one (a bare PATH is accepted too); required unless
                    the console starts through a BIOS
    --use-bios      start through the BIOS in ~/.emu198x/roms/atari-7800, as
                    the console does. The NTSC one refuses unsigned
                    cartridges, and the screen is then black
    --bios PATH     start through this BIOS (or set EMU198X_A7800_BIOS, or
                    EMU198X_A7800_PAL_BIOS for a PAL console)
    --rom-dir DIR   start through the BIOS in DIR (or set
                    EMU198X_A7800_ROM_DIR)
    --model ID      atari-7800-ntsc | atari-7800-pal
    --region MODE   ntsc | pal [default: ntsc]
    --input NAME    joysticks | paddles | light-gun, what is in the two
                    controller ports [default: joysticks]. The light gun is
                    in the left port with a joystick in the right
    --paddle N      with --input paddles: 1 to 4, the paddle that the mouse
                    and the first gamepad turn [default: 1]";
    const CONTROLS: &'static str = "    Close window    quit (or use the platform Quit shortcut)
    Cmd/Ctrl+Shift+R  emulator hard reset
    Cmd/Ctrl+P      pause / resume
    Arrow keys      joystick (player 1)
    Gamepads        one per player, in the order first used
    Z / X           fire buttons 1 and 2
    Enter           console Select
    Backspace       console Reset
    Delete          console Pause
    Light gun (with --input light-gun)
      Mouse         aims it, and the left button is its trigger
      Z / X         its trigger
      Gamepads      the first one's south or east button is its trigger, and
                    the second is player 2's joystick
    Paddles (with --input paddles)
      Mouse         paddle 1, or the one --paddle names: left and right
                    across the picture turn it, the left button is its
                    button
      Gamepads      the same paddle first, then the rest in order: left
                    stick, and the south or east button. 1 and 2 are in the
                    left port, 3 and 4 in the right
      Z / X         the button of the mouse's paddle";

    fn firmware_help() -> String {
        emu198x_shell::firmware_help::<Self::Runtime>()
    }

    fn parse_flag(&mut self, flag: &str, args: &mut Args) -> Result<bool, LaunchError> {
        match flag {
            "--cart" => self.cart = Some(args.path(flag)?),
            "--bios" => self.firmware.pin(BIOS_FIRMWARE_ID, args.path(flag)?),
            "--rom-dir" => self.firmware.dir = Some(args.path(flag)?),
            "--use-bios" => self.use_bios = true,
            "--model" => {
                let id = args.value(flag)?;
                self.model = Model::from_variant_id(&id).ok_or_else(|| {
                    LaunchError::Usage(format!(
                        "unknown Atari 7800 model `{id}`; expected {}",
                        Model::VARIANT_IDS.join(", ")
                    ))
                })?;
            }
            "--region" => {
                self.model = match args.value(flag)?.as_str() {
                    "ntsc" => Model::A7800Ntsc,
                    "pal" => Model::A7800Pal,
                    other => {
                        return Err(LaunchError::Usage(format!(
                            "--region expects ntsc|pal, got {other}"
                        )));
                    }
                };
            }
            "--input" => {
                self.controllers = match args.value(flag)?.as_str() {
                    "joysticks" => Controllers::Joysticks,
                    "paddles" => Controllers::Paddles,
                    "light-gun" => Controllers::LightGun,
                    other => {
                        return Err(LaunchError::Usage(format!(
                            "--input expects joysticks|paddles|light-gun, got {other}"
                        )));
                    }
                };
            }
            "--paddle" => {
                self.chosen_paddle = Some(match args.value(flag)?.as_str() {
                    "1" => Paddle::One,
                    "2" => Paddle::Two,
                    "3" => Paddle::Three,
                    "4" => Paddle::Four,
                    other => {
                        return Err(LaunchError::Usage(format!(
                            "--paddle expects 1 to 4, got {other}"
                        )));
                    }
                });
            }
            _ if flag.starts_with('-') => return Ok(false),
            _ if self.cart.is_none() => self.cart = Some(PathBuf::from(flag)),
            _ => {
                return Err(LaunchError::Usage(
                    "only one positional cart path is supported".to_owned(),
                ));
            }
        }
        Ok(true)
    }

    fn frame_ticks(&self) -> u64 {
        self.model.frame_ticks()
    }

    fn query_provider(&self) -> Atari7800SessionQueryProvider {
        Atari7800SessionQueryProvider
    }

    fn build_runtime(&self) -> Result<Atari7800Runtime, LaunchError> {
        let runtime = self.build_mcp_runtime()?;
        // With a BIOS the console starts with an empty slot too.
        if runtime.machine().is_none() {
            return Err(LaunchError::Run(
                "provide a cartridge with --cart PATH or as a positional argument, \
                 or start the console's BIOS with --use-bios or --bios PATH"
                    .to_owned(),
            ));
        }
        Ok(runtime)
    }

    fn build_mcp_runtime(&self) -> Result<Atari7800Runtime, LaunchError> {
        if self.chosen_paddle.is_some() && self.controllers != Controllers::Paddles {
            return Err(LaunchError::Usage(
                "--paddle needs --input paddles".to_owned(),
            ));
        }
        let mut runtime = if self.wants_bios() {
            build_variant::<Atari7800Runtime>(self.model, &self.firmware)
                .map_err(|err| LaunchError::Run(err.to_string()))?
        } else {
            Atari7800Runtime::blank_without_bios(self.model)
        };
        if self.flags_want_bios() && !has_bios(&runtime) {
            return Err(LaunchError::Run(format!(
                "no BIOS for the {} found; put one in ~/.emu198x/roms/atari-7800 \
                 or name it with --bios PATH",
                self.model.display_name()
            )));
        }
        for (port, device) in [1, 2].into_iter().zip(self.controllers.devices()) {
            runtime.set_port_device(port, device);
        }
        let paddle = self.first_paddle();
        runtime.set_aim_paddle(paddle.port(), paddle.is_second());
        if let Some(path) = &self.cart {
            runtime
                .insert_cartridge(read_media(path, MediaKind::Cartridge, "--cart")?)
                .map_err(|err| LaunchError::Run(err.to_string()))?;
        }
        Ok(runtime)
    }

    fn mcp_startup_media(
        &self,
        _slots: &[emu198x_shell::MediaSlot],
        _raw_args: &[String],
    ) -> Result<Vec<(String, emu198x_shell::MediaKind, Vec<u8>)>, LaunchError> {
        self.startup_media()
    }

    fn report(&self, runtime: &Atari7800Runtime, report: &mut Map<String, Value>) {
        let mut cart_loaded = runtime.machine().is_some();
        let frame_count = runtime.machine().map_or(0, |m| m.frame_count());
        if has_bios(runtime) {
            // The console is there without a cartridge.
            cart_loaded = runtime.cartridge_loaded();
            report.insert("bios_loaded".to_owned(), true.into());
            // "2600" means the BIOS refused the cartridge as a 7800 one, and
            // the screen is black.
            report.insert("console_mode".to_owned(), runtime.console_mode().into());
        }
        report.insert("cart_loaded".to_owned(), cart_loaded.into());
        report.insert("frames_run".to_owned(), frame_count.into());
    }
}

fn has_bios(runtime: &Atari7800Runtime) -> bool {
    runtime
        .machine()
        .is_some_and(|machine| machine.console_rom().is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu198x_shell::launch::{Mode, Parsed, parse};

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn parse_cli_defaults() {
        let Parsed::Run { app, .. } = parse::<Atari7800>(&[]).expect("parses") else {
            panic!("expected a run");
        };
        assert!(app.cart.is_none());
        assert_eq!(app.model, Model::A7800Ntsc);
        assert_eq!(app.firmware, FirmwareOverrides::none());
        assert!(!app.use_bios);
        assert!(!app.flags_want_bios());
    }

    #[test]
    fn each_bios_flag_asks_for_one() {
        for flags in [
            &["--use-bios"][..],
            &["--bios", "7800.u7"],
            &["--rom-dir", "roms"],
        ] {
            let Parsed::Run { app, .. } = parse::<Atari7800>(&args(flags)).expect("parses") else {
                panic!("expected a run");
            };
            assert!(app.wants_bios(), "{flags:?}");
        }
    }

    #[test]
    fn parse_cli_accepts_cart_region_scale_video() {
        let parsed = parse::<Atari7800>(&args(&[
            "--cart", "game.a78", "--region", "pal", "--scale", "4", "--video", "crt",
        ]))
        .expect("parses");
        let Parsed::Run { app, common, mode } = parsed else {
            panic!("expected a run");
        };
        assert_eq!(app.cart, Some(PathBuf::from("game.a78")));
        assert_eq!(app.model, Model::A7800Pal);
        assert_eq!(common.scale, Some(4));
        assert_eq!(common.video.as_deref(), Some("crt"));
        assert_eq!(mode, Mode::Ui);
    }

    #[test]
    fn parse_cli_accepts_positional_cart() {
        let Parsed::Run { app, .. } = parse::<Atari7800>(&args(&["game.a78"])).expect("parses")
        else {
            panic!("expected a run");
        };
        assert_eq!(app.cart, Some(PathBuf::from("game.a78")));
    }

    #[test]
    fn a_bad_region_is_a_usage_error() {
        let err = parse::<Atari7800>(&args(&["--region", "secam"])).expect_err("rejects");
        assert_eq!(
            err,
            LaunchError::Usage("--region expects ntsc|pal, got secam".to_owned())
        );
    }

    fn app(list: &[&str]) -> Atari7800 {
        let Parsed::Run { app, .. } = parse::<Atari7800>(&args(list)).expect("parses") else {
            panic!("expected a run");
        };
        app
    }

    #[test]
    fn input_chooses_what_is_in_the_ports() {
        let (joystick, gun, paddles) = (
            PortDevice::Controller,
            PortDevice::LightGun,
            PortDevice::Paddles,
        );
        for (flags, devices) in [
            (&[][..], [joystick, joystick]),
            (&["--input", "joysticks"], [joystick, joystick]),
            (&["--input", "paddles"], [paddles, paddles]),
            (&["--input", "light-gun"], [gun, joystick]),
        ] {
            let mut runtime = app(flags).build_mcp_runtime().expect("runtime");
            runtime.insert_cartridge(vec![0x5A; 0x4000]).expect("cart");
            let machine = runtime.machine().expect("machine");
            assert_eq!(
                [1, 2].map(|port| machine.port_device(port)),
                devices.map(Some)
            );
        }
        assert_eq!(
            parse::<Atari7800>(&args(&["--input", "trackball"])).expect_err("rejects"),
            LaunchError::Usage(
                "--input expects joysticks|paddles|light-gun, got trackball".to_owned()
            )
        );
    }

    #[test]
    fn paddle_chooses_which_one_player_one_turns() {
        assert_eq!(app(&[]).first_paddle(), Paddle::One);
        for (number, paddle) in ["1", "2", "3", "4"].into_iter().zip(Paddle::ALL) {
            let app = app(&["--input", "paddles", "--paddle", number]);
            assert_eq!(app.first_paddle(), paddle);
            assert!(app.build_mcp_runtime().is_ok());
        }
        for bad in ["0", "5", "two"] {
            assert_eq!(
                parse::<Atari7800>(&args(&["--paddle", bad])).expect_err("rejects"),
                LaunchError::Usage(format!("--paddle expects 1 to 4, got {bad}"))
            );
        }
        for list in [
            &["--paddle", "2"][..],
            &["--input", "light-gun", "--paddle", "2"],
        ] {
            assert_eq!(
                app(list).build_mcp_runtime().err(),
                Some(LaunchError::Usage(
                    "--paddle needs --input paddles".to_owned()
                ))
            );
        }
    }

    #[test]
    fn region_frame_ticks_match() {
        assert_eq!(Model::A7800Ntsc.frame_ticks(), 263 * 908);
        assert_eq!(Model::A7800Pal.frame_ticks(), 313 * 908);
    }
}
