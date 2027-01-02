//! The Mattel Aquarius as a [`MachineApp`]: its flags, runtime, and report
//! fields.

use std::path::PathBuf;

use emu198x_runtime_mattel_aquarius::{AquariusRuntime, AquariusSessionQueryProvider, Model};
use emu198x_shell::export::write_new_file;
use emu198x_shell::launch::{Args, LaunchError, MachineApp, read_media};
use emu198x_shell::{
    FirmwareOverrides, HeadlessSession, MediaKind, build_variant, build_variant_or_blank,
};
use serde_json::{Map, Value};

use crate::autoload::autoload_tape;

#[cfg(test)]
pub const FRAME_TICKS: u64 = Model::Aquarius.frame_ticks();

/// The machine configuration the flags build up.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Aquarius {
    pub model: Model,
    pub firmware: FirmwareOverrides,
    pub cart: Option<PathBuf>,
    pub expansion_kb: usize,
    /// `--tape PATH`: a `.caq` image put in the recorder, stopped.
    pub tape: Option<PathBuf>,
    /// `--autoload-tape`: type `CLOAD` and start the `--tape`.
    pub autoload_tape: bool,
    /// `--save-tape PATH`: record on a blank tape and write it after the run.
    pub save_tape: Option<PathBuf>,
}

impl Aquarius {
    fn install_tape(&self, mut runtime: AquariusRuntime) -> Result<AquariusRuntime, LaunchError> {
        let usage = |message: &str| Err(LaunchError::Usage(message.to_owned()));
        if self.tape.is_some() && self.save_tape.is_some() {
            return usage("--save-tape records on a blank tape, so it can't be used with --tape");
        }
        if self.autoload_tape && self.tape.is_none() {
            return usage("--autoload-tape requires --tape PATH");
        }
        // A cartridge goes in with the power off, so BASIC would be lost.
        if self.autoload_tape && self.cart.is_some() {
            return usage("--autoload-tape starts BASIC, so it can't be used with --cart");
        }
        if self.save_tape.is_some() {
            runtime.insert_blank_tape();
        }
        if let Some(path) = &self.tape {
            runtime
                .insert_tape(&read_media(path, MediaKind::Tape, "--tape")?)
                .map_err(|err| LaunchError::Run(format!("--tape: {}: {err}", path.display())))?;
        }
        if self.autoload_tape {
            return autoload_tape(runtime);
        }
        Ok(runtime)
    }
}

impl MachineApp for Aquarius {
    type Runtime = AquariusRuntime;
    type Query = AquariusSessionQueryProvider;

    const BIN_NAME: &'static str = "emu198x-mattel-aquarius";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");
    const SCRIPT_FLAGS: &'static [&'static str] = &["--save-tape"];
    const MACHINE_OPTIONS: &'static str =
        "    --model ID      mattel-aquarius (default) or mattel-aquarius-pal
    --bios PATH     Aquarius BASIC ROM (8 KB); default
                    ~/.emu198x/roms/mattel-aquarius/aquarius.rom
                    (or set EMU198X_AQUARIUS_BIOS)
    --char PATH     Aquarius character ROM (2 KB); default
                    ~/.emu198x/roms/mattel-aquarius/aquarius-char.rom
                    (or set EMU198X_AQUARIUS_CHAR)
    --rom ID=PATH   pin mattel-aquarius-rom or mattel-aquarius-char-rom (repeatable)
    --rom-dir DIR   firmware directory (or set EMU198X_AQUARIUS_ROM_DIR)
    --cart PATH     cartridge ROM (mapped at $E000-$FFFF, up to 8 KB),
                    or a .zip of one
    --expansion-kb N
                    RAM expansion in KiB (0..=32) [default: 0]
    --tape PATH     put a .caq image in the cassette recorder, stopped; type
                    CLOAD, press RETURN at the prompt, then start the tape
    --autoload-tape
                    do all that for the --tape, then type RUN after Ok
    --save-tape PATH
                    put a blank tape in, with RECORD pressed, and write what
                    the Aquarius saved to a new .caq (headless)";
    const CONTROLS: &'static str = "    Close window    quit (or use the platform Quit shortcut)
    Cmd/Ctrl+Shift+R  hard reset
    Cmd/Ctrl+P      pause / resume
    Cmd/Ctrl+T      stop / start the tape
    Cmd/Ctrl+Shift+E  export the tape recording to a new file
    A-Z 0-9 etc.    the Aquarius keyboard
    Shift / Ctrl    the two Aquarius shift keys
    Arrow keys      hand controller disc (player 1)
    Alt             hand controller fire";

    fn firmware_help() -> String {
        emu198x_shell::firmware_help::<Self::Runtime>()
    }

    fn parse_flag(&mut self, flag: &str, args: &mut Args) -> Result<bool, LaunchError> {
        match flag {
            "--model" => {
                let id = args.value(flag)?;
                self.model = Model::from_variant_id(&id)
                    .ok_or_else(|| LaunchError::Usage(format!("unknown Aquarius model {id}")))?;
            }
            "--bios" | "--char" => {
                let id = if flag == "--bios" {
                    emu198x_runtime_mattel_aquarius::BIOS_FIRMWARE_ID
                } else {
                    emu198x_runtime_mattel_aquarius::CHAR_FIRMWARE_ID
                };
                self.firmware.by_id.insert(id.to_owned(), args.path(flag)?);
            }
            "--rom" => self
                .firmware
                .add_spec(
                    &args.value(flag)?,
                    self.model.variant_id(),
                    &self.model.firmware_sources(),
                )
                .map_err(|err| LaunchError::Usage(err.to_string()))?,
            "--rom-dir" => self.firmware.dir = Some(args.path(flag)?),
            "--cart" => self.cart = Some(args.path(flag)?),
            "--expansion-kb" => self.expansion_kb = args.parse(flag, "a non-negative integer")?,
            "--tape" => self.tape = Some(args.path(flag)?),
            "--autoload-tape" => self.autoload_tape = true,
            "--save-tape" => self.save_tape = Some(args.path(flag)?),
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn requests_capture(&self) -> bool {
        self.save_tape.is_some()
    }

    fn after_run(
        &self,
        session: &mut HeadlessSession<AquariusRuntime, AquariusSessionQueryProvider>,
    ) -> Result<(), LaunchError> {
        let Some(path) = &self.save_tape else {
            return Ok(());
        };
        let failed = |reason: String| LaunchError::Run(format!("--save-tape: {reason}"));
        let tape = session.machine().recorded_tape().map_err(failed)?;
        write_new_file(path, &tape).map_err(|err| failed(format!("{}: {err}", path.display())))
    }

    fn frame_ticks(&self) -> u64 {
        self.model.frame_ticks()
    }

    fn query_provider(&self) -> AquariusSessionQueryProvider {
        AquariusSessionQueryProvider
    }

    fn build_runtime(&self) -> Result<AquariusRuntime, LaunchError> {
        let mut runtime = build_variant::<AquariusRuntime>(self.model, &self.firmware)
            .map_err(|err| LaunchError::Run(err.to_string()))?;
        runtime.set_expansion_kb(self.expansion_kb);
        self.install_tape(runtime)
    }

    fn build_mcp_runtime(&self) -> Result<AquariusRuntime, LaunchError> {
        let mut runtime =
            build_variant_or_blank(self.model, &self.firmware, AquariusRuntime::blank)
                .map_err(|err| LaunchError::Run(err.to_string()))?;
        runtime.set_expansion_kb(self.expansion_kb);
        self.install_tape(runtime)
    }

    fn startup_media(&self) -> Result<Vec<(String, MediaKind, Vec<u8>)>, LaunchError> {
        let Some(path) = &self.cart else {
            return Ok(Vec::new());
        };
        Ok(vec![(
            "cartridge-1".to_owned(),
            MediaKind::Cartridge,
            read_media(path, MediaKind::Cartridge, "--cart")?,
        )])
    }

    fn mcp_startup_media(
        &self,
        _slots: &[emu198x_shell::MediaSlot],
        _raw_args: &[String],
    ) -> Result<Vec<(String, MediaKind, Vec<u8>)>, LaunchError> {
        self.startup_media()
    }

    fn report(&self, runtime: &AquariusRuntime, report: &mut Map<String, Value>) {
        let bios_loaded = runtime.machine().is_some();
        let frame_count = runtime.machine().map_or(0, |m| m.frame_count());
        report.insert("bios_loaded".to_owned(), bios_loaded.into());
        report.insert("cart_loaded".to_owned(), runtime.cartridge_loaded().into());
        report.insert("frames_run".to_owned(), frame_count.into());
        report.insert("expansion_kb".to_owned(), runtime.expansion_kb().into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu198x_shell::HeadlessSession;

    #[test]
    fn one_budgeted_frame_is_one_machine_frame() {
        let runtime = AquariusRuntime::new(Model::Aquarius, vec![0; 8 * 1024]).expect("blank BIOS");
        let mut session = HeadlessSession::new(runtime, FRAME_TICKS);
        session.run_frames(1).expect("one frame");
        assert_eq!(
            session.machine().machine().expect("machine").frame_count(),
            1
        );
        session.run_frames(4).expect("four more");
        assert_eq!(
            session.machine().machine().expect("machine").frame_count(),
            5
        );
    }
    use emu198x_shell::launch::{Mode, Parsed, parse};
    use std::path::Path;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn parse_cli_defaults() {
        let Parsed::Run { app, .. } = parse::<Aquarius>(&[]).expect("parses") else {
            panic!("expected a run");
        };
        assert!(app.firmware.by_id.is_empty());
        assert!(app.cart.is_none());
        assert_eq!(app.expansion_kb, 0);
    }

    #[test]
    fn parse_cli_accepts_full_flags() {
        let parsed = parse::<Aquarius>(&args(&[
            "--bios",
            "/tmp/aq.rom",
            "--cart",
            "/tmp/game",
            "--expansion-kb",
            "16",
            "--frames",
            "60",
        ]))
        .expect("parses");
        let Parsed::Run { app, common, mode } = parsed else {
            panic!("expected a run");
        };
        assert_eq!(
            app.firmware
                .by_id
                .get(emu198x_runtime_mattel_aquarius::BIOS_FIRMWARE_ID)
                .map(PathBuf::as_path),
            Some(Path::new("/tmp/aq.rom"))
        );
        assert_eq!(app.expansion_kb, 16);
        assert_eq!(common.frames, 60);
        assert_eq!(mode, Mode::Script);
    }

    #[test]
    fn parse_cli_accepts_bios_char_cart_expansion_scale_video() {
        let parsed = parse::<Aquarius>(&args(&[
            "--bios",
            "aq.rom",
            "--char",
            "aq-char.rom",
            "--cart",
            "game.bin",
            "--expansion-kb",
            "16",
            "--scale",
            "4",
            "--video",
            "crt",
        ]))
        .expect("parses");
        let Parsed::Run { app, common, mode } = parsed else {
            panic!("expected a run");
        };
        assert_eq!(
            app.firmware
                .by_id
                .get(emu198x_runtime_mattel_aquarius::BIOS_FIRMWARE_ID),
            Some(&PathBuf::from("aq.rom"))
        );
        assert_eq!(
            app.firmware
                .by_id
                .get(emu198x_runtime_mattel_aquarius::CHAR_FIRMWARE_ID),
            Some(&PathBuf::from("aq-char.rom"))
        );
        assert_eq!(app.cart, Some(PathBuf::from("game.bin")));
        assert_eq!(app.expansion_kb, 16);
        assert_eq!(common.scale, Some(4));
        assert_eq!(common.video.as_deref(), Some("crt"));
        assert_eq!(mode, Mode::Ui);
    }

    fn refused(list: &[&str]) -> String {
        let Parsed::Run { app, .. } = parse::<Aquarius>(&args(list)).expect("parses") else {
            panic!("expected a run");
        };
        match app.install_tape(AquariusRuntime::blank(Model::Aquarius)) {
            Err(LaunchError::Usage(message)) => message,
            _ => panic!("{list:?} should be refused"),
        }
    }

    #[test]
    fn tape_flags_that_cannot_work_together_are_refused() {
        assert!(refused(&["--tape", "a.caq", "--save-tape", "b.caq"]).contains("blank tape"));
        assert!(refused(&["--autoload-tape"]).contains("requires --tape"));
        assert!(
            refused(&["--autoload-tape", "--tape", "a.caq", "--cart", "b.rom"]).contains("--cart")
        );
    }

    #[test]
    fn a_bad_expansion_is_a_usage_error() {
        let err = parse::<Aquarius>(&args(&["--expansion-kb", "lots"])).expect_err("rejects");
        assert_eq!(
            err,
            LaunchError::Usage(
                "--expansion-kb expects a non-negative integer, got lots".to_owned()
            )
        );
    }
}

#[cfg(test)]
mod regional_tests {
    use super::*;
    use emu198x_shell::launch::{Parsed, parse};
    #[test]
    fn canonical_pal_model_selects_its_native_budget() {
        let args = vec!["--model".into(), "mattel-aquarius-pal".into()];
        let Parsed::Run { app, .. } = parse::<Aquarius>(&args).expect("PAL flags") else {
            panic!("run")
        };
        assert_eq!(app.model, Model::AquariusPal);
        assert_eq!(app.frame_ticks(), Model::AquariusPal.frame_ticks());
        assert!(parse::<Aquarius>(&["--model".into(), "unknown".into()]).is_err());
    }
}
