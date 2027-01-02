//! The Atari 7800 as a [`MachineApp`]: its flags, runtime, and report fields.

use std::path::PathBuf;

use emu198x_runtime_atari_7800::{
    Atari7800Runtime, Atari7800SessionQueryProvider, BIOS_FIRMWARE_ID, Model,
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
}

impl Atari7800 {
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
    --region MODE   ntsc | pal [default: ntsc]";
    const CONTROLS: &'static str = "    Close window    quit (or use the platform Quit shortcut)
    Cmd/Ctrl+Shift+R  emulator hard reset
    Cmd/Ctrl+P      pause / resume
    Arrow keys      joystick (player 1)
    Gamepads        one per player, in the order first used
    Z / X           fire buttons 1 and 2
    Enter           console Select
    Backspace       console Reset
    Delete          console Pause";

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

    #[test]
    fn region_frame_ticks_match() {
        assert_eq!(Model::A7800Ntsc.frame_ticks(), 263 * 908);
        assert_eq!(Model::A7800Pal.frame_ticks(), 313 * 908);
    }
}
