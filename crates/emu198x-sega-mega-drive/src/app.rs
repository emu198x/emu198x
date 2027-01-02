//! The Sega Mega Drive / Genesis as a [`MachineApp`]: its flags, runtime,
//! battery save and report fields.

use std::path::{Path, PathBuf};

use emu198x_shell::launch::{Args, LaunchError, MachineApp, read_media};
use emu198x_shell::{
    FirmwareOverrides, HeadlessSession, MediaKind, build_variant, read_media_asset,
};
use runtime_sega_mega_drive::cartridge::{header_model, normalise};
use runtime_sega_mega_drive::{
    InputDevices, MegaDriveRuntime, MegaDriveSessionQueryProvider, Model, TMSS_FIRMWARE_ID,
};
use serde_json::{Map, Value};

/// The model when neither the flags nor the cartridge choose one.
const DEFAULT_MODEL: Model = Model::Genesis;

/// The machine configuration the flags build up.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct MegaDrive {
    /// `--cart PATH`, or the one positional argument.
    pub cart: Option<PathBuf>,
    /// `--model ID`, when given.
    pub model: Option<Model>,
    /// `--power-base`: run the cartridge as a Master System one, through
    /// the Power Base Converter, whatever its headers say.
    pub power_base: bool,
    /// `--input`: what is plugged into the controller ports.
    pub input_devices: InputDevices,
    /// `--battery-save PATH`, in place of `<cart>.sav`.
    pub battery_save: Option<PathBuf>,
    /// `--no-battery-save`: neither load nor write the save file.
    pub no_battery_save: bool,
    /// `--tmss-rom PATH`: the licence check's boot ROM, in place of the one
    /// installed.
    pub tmss_rom: Option<PathBuf>,
}

/// Where `model` finds its firmware: the boot ROM asked for, if it has one,
/// else the one installed.
pub fn firmware(model: Model, tmss_rom: Option<&Path>) -> FirmwareOverrides {
    let mut firmware = FirmwareOverrides::none();
    if let Some(path) = tmss_rom.filter(|_| model.tmss()) {
        firmware.pin(TMSS_FIRMWARE_ID, path);
    }
    firmware
}

/// Where a cartridge's battery RAM or EEPROM is kept.
#[derive(Debug, Default)]
pub struct BatterySave {
    path: PathBuf,
    /// The cartridge the file belongs to. A saved state can bring in another
    /// while the console runs, which must not overwrite this one's saved games.
    rom: Vec<u8>,
}

impl BatterySave {
    /// The file beside the cartridge at `path`, which has just gone in.
    #[cfg(feature = "ui")]
    pub fn beside(path: &Path, runtime: &MegaDriveRuntime) -> Option<Self> {
        runtime.has_battery_backed_ram().then(|| Self {
            path: path.with_extension("sav"),
            rom: runtime
                .machine()
                .map(|machine| machine.rom().to_vec())
                .unwrap_or_default(),
        })
    }

    /// Fill the battery RAM from the file, if there is one yet.
    pub fn load(&self, runtime: &mut MegaDriveRuntime) -> Result<(), LaunchError> {
        let path = self.path.display();
        match std::fs::read(&self.path) {
            Ok(bytes) => runtime.restore_cartridge_save_image(&bytes).map_err(|err| {
                LaunchError::Run(format!("failed to restore battery save {path}: {err}"))
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(LaunchError::Run(format!(
                "failed to read battery save {path}: {err}"
            ))),
        }
    }

    /// Write the battery RAM to the file if it has changed.
    pub fn write(&self, runtime: &MegaDriveRuntime) -> Result<(), String> {
        let Some(image) = runtime.cartridge_save_image() else {
            return Ok(());
        };
        let path = self.path.display();
        if runtime.machine().map(|machine| machine.rom()) != Some(&self.rom) {
            eprintln!("battery save not written: {path} belongs to another cartridge");
            return Ok(());
        }
        std::fs::write(&self.path, image)
            .map_err(|err| format!("failed to write battery save {path}: {err}"))
    }
}

fn parse_input_devices(name: &str) -> Result<InputDevices, LaunchError> {
    Ok(match name {
        "controllers" | "pads" => InputDevices::Controllers,
        "team-player" => InputDevices::TeamPlayer,
        "team-player-1" => InputDevices::TeamPlayerPort1,
        "4-way-play" => InputDevices::FourWayPlay,
        _ => {
            return Err(LaunchError::Usage(format!(
                "unknown --input `{name}`; expected controllers, team-player, \
                 team-player-1 or 4-way-play"
            )));
        }
    })
}

impl MegaDrive {
    fn cart_path(&self) -> Result<&Path, LaunchError> {
        self.cart
            .as_deref()
            .ok_or_else(|| LaunchError::Run("provide a cartridge with --cart PATH".to_owned()))
    }

    /// The launched cartridge's save file: the one asked for, else
    /// `<cart>.sav`.
    pub fn battery_save(&self) -> Option<BatterySave> {
        let cart = self.cart.as_deref().filter(|_| !self.no_battery_save)?;
        let image = read_media(cart, MediaKind::Cartridge, "--cart").ok()?;
        Some(BatterySave {
            path: self
                .battery_save
                .clone()
                .unwrap_or_else(|| cart.with_extension("sav")),
            rom: normalise(image),
        })
    }

    /// Whether the cartridge goes in through the Power Base Converter by
    /// the user's say: the flag, or a `.sms` file, zipped or not. Without
    /// either, the runtime still reads a Master System header.
    pub fn forces_power_base(&self) -> bool {
        let is_sms = |path: &Path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("sms"))
        };
        self.power_base
            || self.cart.as_deref().is_some_and(|path| {
                is_sms(path)
                    || read_media_asset(path, MediaKind::Cartridge)
                        .ok()
                        .and_then(|loaded| loaded.archive_member)
                        .is_some_and(|member| is_sms(Path::new(&member)))
            })
    }

    /// The console asked for, with nothing in the slot.
    fn console(&self) -> Result<MegaDriveRuntime, LaunchError> {
        let model = self.model();
        if self.tmss_rom.is_some() && !model.tmss() {
            return Err(LaunchError::Run(format!(
                "--tmss-rom needs --model genesis-tmss or mega-drive-europe-tmss, not {}",
                model.variant_id()
            )));
        }
        let mut runtime =
            build_variant::<MegaDriveRuntime>(model, &firmware(model, self.tmss_rom.as_deref()))
                .map_err(|err| LaunchError::Run(err.to_string()))?;
        runtime.set_input_devices(self.input_devices);
        Ok(runtime)
    }

    /// The model to run: the one asked for, else the one the cartridge's
    /// header names, else the Genesis. The header is read from the file
    /// here, so the launcher's frame budget and the runtime agree.
    pub fn model(&self) -> Model {
        self.model.unwrap_or_else(|| {
            self.cart
                .as_deref()
                .and_then(|path| read_media(path, MediaKind::Cartridge, "--cart").ok())
                .and_then(|image| header_model(&normalise(image)))
                .unwrap_or(DEFAULT_MODEL)
        })
    }
}

impl MachineApp for MegaDrive {
    type Runtime = MegaDriveRuntime;
    type Query = MegaDriveSessionQueryProvider;

    const BIN_NAME: &'static str = "emu198x-sega-mega-drive";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");
    const MACHINE_OPTIONS: &'static str =
        "    --cart PATH     cartridge image, raw (.bin/.md/.gen) or .smd, or a
                    Master System .sms through the Power Base Converter,
                    or a .zip of any of these (required; a bare PATH is accepted too)
    --power-base    run the cartridge as a Master System one, whatever
                    its file name or headers say
    --model ID      mega-drive-japan | genesis | mega-drive-europe |
                    genesis-tmss | mega-drive-europe-tmss, or a full
                    profile id (alias: --variant) [default: the
                    cartridge header's region, else genesis]. The tmss
                    models are the consoles of 1991 on, whose licence
                    check stops games that came before it
    --tmss-rom PATH the licence check's boot ROM, which shows the licence
                    message, for a tmss model [default: tmss_usa.bin in
                    ~/.emu198x/roms/sega-mega-drive; without one the
                    cartridge starts at once]
    --input DEVICES controllers | team-player (Sega's adapter: four pads
                    in port 2) | team-player-1 (the same in port 1) |
                    4-way-play (Electronic Arts' adapter: four pads)
                    [default: controllers]
    --battery-save PATH  load/write the cartridge's saved games here,
                    from its battery RAM or EEPROM
                    [default: <cart>.sav]
    --no-battery-save  neither load nor write it";
    const CONTROLS: &'static str = "    Close window    quit (or use the platform Quit shortcut)
    Cmd/Ctrl+Shift+R  emulator hard reset
    Cmd/Ctrl+P      pause / resume
    Arrow keys      d-pad (player 1)
    Gamepads        one per player, in the order first used
    Z / X / C       A, B and C
    A / S / D       X, Y and Z (six-button pad)
    Right Shift     Mode (six-button pad)
    Enter           Start";

    fn parse_flag(&mut self, flag: &str, args: &mut Args) -> Result<bool, LaunchError> {
        match flag {
            "--cart" => self.cart = Some(args.path(flag)?),
            "--input" => self.input_devices = parse_input_devices(&args.value(flag)?)?,
            "--power-base" => self.power_base = true,
            "--battery-save" => self.battery_save = Some(args.path(flag)?),
            "--no-battery-save" => self.no_battery_save = true,
            "--tmss-rom" => self.tmss_rom = Some(args.path(flag)?),
            "--variant" | "--model" => {
                let id = args.value(flag)?;
                self.model = Some(Model::from_variant_id(&id).ok_or_else(|| {
                    LaunchError::Usage(format!(
                        "{flag} expects {}, got {id}",
                        Model::VARIANT_IDS.join("|")
                    ))
                })?);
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
        self.model().frame_ticks()
    }

    fn query_provider(&self) -> MegaDriveSessionQueryProvider {
        MegaDriveSessionQueryProvider
    }

    fn build_runtime(&self) -> Result<MegaDriveRuntime, LaunchError> {
        if self.no_battery_save && self.battery_save.is_some() {
            return Err(LaunchError::Run(
                "--battery-save conflicts with --no-battery-save".to_owned(),
            ));
        }
        let cart = read_media(self.cart_path()?, MediaKind::Cartridge, "--cart")?;
        let mut runtime = self.console()?;
        if self.forces_power_base() {
            runtime.insert_master_system_cartridge(cart);
        } else {
            runtime.insert_cartridge(cart);
        }
        if runtime.has_battery_backed_ram() {
            if let Some(save) = self.battery_save() {
                save.load(&mut runtime)?;
            }
        } else if self.battery_save.is_some() {
            return Err(LaunchError::Run(
                "loaded cartridge does not have battery-backed RAM".to_owned(),
            ));
        }
        Ok(runtime)
    }

    /// Without a cartridge MCP starts empty and waits for load_media.
    fn build_mcp_runtime(&self) -> Result<MegaDriveRuntime, LaunchError> {
        if self.cart.is_some() {
            return self.build_runtime();
        }
        self.console()
    }

    fn mcp_startup_media(
        &self,
        _slots: &[emu198x_shell::MediaSlot],
        _raw_args: &[String],
    ) -> Result<Vec<(String, emu198x_shell::MediaKind, Vec<u8>)>, LaunchError> {
        // build_mcp_runtime already loaded the parsed cartridge and its save.
        self.startup_media()
    }

    /// Write the battery save once the script and frames have run.
    fn after_run(
        &self,
        session: &mut HeadlessSession<MegaDriveRuntime, MegaDriveSessionQueryProvider>,
    ) -> Result<(), LaunchError> {
        if let Some(save) = self.battery_save() {
            save.write(session.machine())?;
        }
        Ok(())
    }

    fn report(&self, runtime: &MegaDriveRuntime, report: &mut Map<String, Value>) {
        let cart_loaded = runtime.machine().is_some();
        let frame_count = runtime.machine().map_or(0, |m| m.vdp().frames());
        report.insert("cart_loaded".to_owned(), cart_loaded.into());
        report.insert("frames_run".to_owned(), frame_count.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu198x_shell::launch::{Mode, Parsed, parse};

    #[test]
    fn input_names_what_is_plugged_in() {
        for (name, expected) in [
            ("controllers", InputDevices::Controllers),
            ("team-player", InputDevices::TeamPlayer),
            ("team-player-1", InputDevices::TeamPlayerPort1),
            ("4-way-play", InputDevices::FourWayPlay),
        ] {
            let parsed = parse::<MegaDrive>(&args(&["game.md", "--input", name]));
            let Ok(Parsed::Run { app, .. }) = parsed else {
                panic!("--input {name} should parse");
            };
            assert_eq!(app.input_devices, expected);
        }
        assert!(parse::<MegaDrive>(&args(&["game.md", "--input", "mouse"])).is_err());
    }

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn parse_cli_defaults() {
        let Parsed::Run { app, common, .. } = parse::<MegaDrive>(&[]).expect("parses") else {
            panic!("expected a run");
        };
        assert!(app.cart.is_none());
        assert_eq!(app.model, None);
        assert_eq!(app.model(), Model::Genesis);
        assert_eq!(common.frames, 0);
    }

    #[test]
    fn parse_cli_accepts_full_flags() {
        let parsed = parse::<MegaDrive>(&args(&[
            "--cart",
            "/tmp/cart.md",
            "--model",
            "mega-drive-europe",
            "--frames",
            "60",
        ]))
        .expect("parses");
        let Parsed::Run { app, common, mode } = parsed else {
            panic!("expected a run");
        };
        assert_eq!(app.cart.as_deref(), Some(Path::new("/tmp/cart.md")));
        assert_eq!(app.model, Some(Model::MegaDriveEurope));
        assert_eq!(common.frames, 60);
        assert_eq!(mode, Mode::Script);
    }

    #[test]
    fn parse_cli_accepts_positional_cart_and_variant_alias() {
        let Parsed::Run { app, mode, .. } =
            parse::<MegaDrive>(&args(&["sonic.gen", "--variant", "mega-drive-japan"]))
                .expect("parses")
        else {
            panic!("expected a run");
        };
        assert_eq!(app.cart, Some(PathBuf::from("sonic.gen")));
        assert_eq!(app.model, Some(Model::MegaDriveJapan));
        assert_eq!(mode, Mode::Ui);
    }

    #[test]
    fn variant_frame_ticks_match() {
        let app = |model| MegaDrive {
            model: Some(model),
            ..MegaDrive::default()
        };
        assert_eq!(app(Model::Genesis).frame_ticks(), 262 * 3420);
        assert_eq!(app(Model::MegaDriveEurope).frame_ticks(), 313 * 3420);
    }

    /// The header chooses only when the flags do not.
    #[test]
    fn the_cartridge_header_picks_the_model_unless_one_is_given() {
        let path = std::env::temp_dir().join(format!(
            "emu198x-md-header-{}-{}.bin",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock should follow Unix epoch")
                .as_nanos()
        ));
        let mut rom = vec![0x20; 0x200];
        rom[0x1F0] = b'E';
        std::fs::write(&path, rom).expect("write cartridge");
        let mut app = MegaDrive {
            cart: Some(path.clone()),
            ..MegaDrive::default()
        };
        assert_eq!(app.model(), Model::MegaDriveEurope);
        assert_eq!(app.frame_ticks(), Model::MegaDriveEurope.frame_ticks());
        app.model = Some(Model::MegaDriveJapan);
        assert_eq!(app.model(), Model::MegaDriveJapan);
        std::fs::remove_file(path).expect("temporary cartridge should be removable");
    }

    /// Both choices come from the cartridge in the zip, not from the zip. The
    /// two archives hold authored bytes, not games.
    #[test]
    fn a_zipped_cartridge_is_read_for_its_header_and_its_kind() {
        let app = |name: &str| MegaDrive {
            cart: Some(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/data")
                    .join(name),
            ),
            ..MegaDrive::default()
        };
        let european = app("european-header.zip");
        assert_eq!(european.model(), Model::MegaDriveEurope);
        assert!(!european.forces_power_base());
        assert!(app("master-system.zip").forces_power_base());
    }

    #[test]
    fn a_sms_file_or_the_flag_chooses_the_power_base() {
        let app = |cart: &str, power_base| MegaDrive {
            cart: Some(PathBuf::from(cart)),
            power_base,
            ..MegaDrive::default()
        };
        assert!(app("alex-kidd.SMS", false).forces_power_base());
        assert!(app("game.bin", true).forces_power_base());
        assert!(!app("sonic.gen", false).forces_power_base());
        let Parsed::Run { app, .. } =
            parse::<MegaDrive>(&args(&["game.bin", "--power-base"])).expect("parses")
        else {
            panic!("expected a run");
        };
        assert!(app.power_base);
    }

    /// A boot ROM is no use to a console with nowhere to put it.
    #[test]
    fn a_boot_rom_needs_a_console_with_the_licence_check() {
        let run = |model: &str| {
            let flags = args(&["--model", model, "--tmss-rom", "/nowhere/boot.bin"]);
            let Ok(Parsed::Run { app, .. }) = parse::<MegaDrive>(&flags) else {
                panic!("{model} should parse");
            };
            assert_eq!(
                app.tmss_rom.as_deref(),
                Some(Path::new("/nowhere/boot.bin"))
            );
            app.console().err().map(|err| err.to_string())
        };
        let refused = run("genesis").expect("no chip");
        assert!(refused.contains("--tmss-rom needs"), "{refused}");
        let missing = run("genesis-tmss").expect("no such file");
        assert!(!missing.contains("--tmss-rom needs"), "{missing}");
    }
}
