//! The Commodore PET as a [`MachineApp`]: its flags, runtime, and report fields.

use emu198x_runtime_commodore_pet::{
    BASIC_FIRMWARE_ID, CHAR_FIRMWARE_ID, EDITOR_FIRMWARE_ID, KERNAL_FIRMWARE_ID, Model, PetRuntime,
    PetSessionQueryProvider,
};
use emu198x_shell::export::write_new_file;
use emu198x_shell::launch::{Args, LaunchError, MachineApp, read_media};
use emu198x_shell::{
    ControlCommand, FirmwareOverrides, HeadlessSession, MachineCore, MediaImage, MediaKind,
    MediaSet, MediaTransportAction, MediaTransportCommand, build_variant, build_variant_or_blank,
};
use serde_json::{Map, Value};
use std::path::PathBuf;

/// The machine configuration the flags build up.
#[derive(Debug, PartialEq, Eq)]
pub struct CommodorePet {
    pub firmware: FirmwareOverrides,
    pub model: Model,
    /// `--prg PATH`: a program loaded after boot and auto-RUN.
    pub prg: Option<PathBuf>,
    /// `--tape PATH`: a TAP image in the Datasette.
    pub tape: Option<PathBuf>,
    /// `--start-tape`: press PLAY at startup.
    pub start_tape: bool,
    /// `--save-tape PATH`: record on a blank tape and write it after the run.
    pub save_tape: Option<PathBuf>,
}

impl Default for CommodorePet {
    fn default() -> Self {
        Self {
            firmware: FirmwareOverrides::none(),
            model: Model::Pet40Col,
            prg: None,
            tape: None,
            start_tape: false,
            save_tape: None,
        }
    }
}

impl CommodorePet {
    /// Put a tape in the deck if the flags ask for one, and press its keys.
    fn insert_tape(&self, mut runtime: PetRuntime) -> Result<PetRuntime, LaunchError> {
        let usage = |message: &str| Err(LaunchError::Usage(message.to_owned()));
        if self.start_tape && self.tape.is_none() && self.save_tape.is_none() {
            return usage("--start-tape requires --tape PATH or --save-tape PATH");
        }
        if self.save_tape.is_some() && self.tape.is_some() {
            return usage("--save-tape records on a blank tape, so it can't be used with --tape");
        }
        let bytes = match &self.tape {
            Some(path) => read_media(path, MediaKind::Tape, "--tape")?,
            None if self.save_tape.is_some() => Vec::new(),
            None => return Ok(runtime),
        };
        let failed = |err: emu198x_shell::MachineError| LaunchError::Run(err.to_string());
        let mut media = MediaSet::new();
        media.push(
            MediaImage::new("tape-1", MediaKind::Tape, &bytes).writable(self.save_tape.is_some()),
        );
        runtime.load_media(&media).map_err(failed)?;
        if self.start_tape {
            let play = MediaTransportCommand::new("tape-1", MediaTransportAction::Start);
            runtime
                .command(&ControlCommand::MediaTransport(play))
                .map_err(failed)?;
        }
        Ok(runtime)
    }
}

impl MachineApp for CommodorePet {
    type Runtime = PetRuntime;
    type Query = PetSessionQueryProvider;

    const BIN_NAME: &'static str = "emu198x-commodore-pet";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");
    const SCRIPT_FLAGS: &'static [&'static str] = &["--save-tape"];
    const MACHINE_OPTIONS: &'static str = "    --kernal PATH   KERNAL ROM (4 KB)
    --basic PATH    BASIC ROM (8 KB BASIC 1/2 / 12 KB BASIC 4)
    --editor PATH   editor ROM (2 KB)
    --char PATH     character ROM (2 KB)
                    ROM defaults: $EMU198X_PET_{KERNAL,BASIC,EDITOR,CHAR}, then
                    ~/.emu198x/roms/commodore-pet/ with model-specific part filenames
    --rom ID=PATH  pin one of the four catalogue ROM images
    --rom-dir DIR  firmware directory (or EMU198X_PET_ROM_DIR)
    --model ID     commodore-pet-2001-320008-8k | commodore-pet-2001n-32k | commodore-pet-40col | commodore-pet-80col
    --columns N     40 or 80 [default: 40]
    --prg PATH      load a .prg, or a .zip of one, after boot and auto-RUN it
    --tape PATH     put a TAP image, or a .zip of one, in the tape deck
    --start-tape    press the deck's keys at startup: PLAY, or RECORD and
                    PLAY with --save-tape
    --save-tape PATH
                    put a blank tape in, and write what SAVE recorded to a
                    new .tap (headless)";
    const CONTROLS: &'static str = "    Close window    quit (or use the platform Quit shortcut)
    Cmd/Ctrl+Shift+R  hard reset
    Cmd/Ctrl+P      pause / resume
    Cmd/Ctrl+T      start / stop tape
    Cmd/Ctrl+Shift+E  export the tape recording to a new file
    A-Z 0-9 etc.    the PET keyboard
    Enter           RETURN";

    fn firmware_help() -> String {
        emu198x_shell::firmware_help::<Self::Runtime>()
    }

    fn parse_flag(&mut self, flag: &str, args: &mut Args) -> Result<bool, LaunchError> {
        match flag {
            "--kernal" => self.firmware.pin(KERNAL_FIRMWARE_ID, args.path(flag)?),
            "--basic" => self.firmware.pin(BASIC_FIRMWARE_ID, args.path(flag)?),
            "--editor" => self.firmware.pin(EDITOR_FIRMWARE_ID, args.path(flag)?),
            "--char" => self.firmware.pin(CHAR_FIRMWARE_ID, args.path(flag)?),
            "--columns" | "--model" => {
                let id = args.value(flag)?;
                self.model = Model::from_variant_id(&id).ok_or_else(|| {
                    LaunchError::Usage(format!(
                        "{flag} expects a PET profile ID (or 40/80), got {id}"
                    ))
                })?;
            }
            "--rom-dir" => self.firmware.dir = Some(args.path(flag)?),
            "--rom" => self
                .firmware
                .add_spec(
                    &args.value(flag)?,
                    self.model.variant_id(),
                    &self.model.firmware_sources(),
                )
                .map_err(|err| LaunchError::Usage(err.to_string()))?,
            "--prg" => self.prg = Some(args.path(flag)?),
            "--tape" => self.tape = Some(args.path(flag)?),
            "--start-tape" => self.start_tape = true,
            "--save-tape" => self.save_tape = Some(args.path(flag)?),
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// A saved tape is a capture: with nothing to run it would be written
    /// blank and read as a success.
    fn requests_capture(&self) -> bool {
        self.save_tape.is_some()
    }

    fn after_run(
        &self,
        session: &mut HeadlessSession<PetRuntime, PetSessionQueryProvider>,
    ) -> Result<(), LaunchError> {
        let Some(path) = &self.save_tape else {
            return Ok(());
        };
        let tape = session
            .machine()
            .export_media("tape-1", "tap")
            .map_err(|err| LaunchError::Run(format!("--save-tape: {err}")))?;
        write_new_file(path, &tape)
            .map_err(|err| LaunchError::Run(format!("failed to write {}: {err}", path.display())))
    }

    fn frame_ticks(&self) -> u64 {
        self.model.frame_ticks()
    }

    fn query_provider(&self) -> PetSessionQueryProvider {
        PetSessionQueryProvider
    }

    fn build_runtime(&self) -> Result<PetRuntime, LaunchError> {
        build_variant::<PetRuntime>(self.model, &self.firmware)
            .map_err(|err| LaunchError::Run(err.to_string()))
            .and_then(|runtime| self.insert_tape(runtime))
    }

    fn build_mcp_runtime(&self) -> Result<PetRuntime, LaunchError> {
        build_variant_or_blank::<PetRuntime>(self.model, &self.firmware, PetRuntime::blank)
            .map_err(|err| LaunchError::Run(err.to_string()))
            .and_then(|runtime| self.insert_tape(runtime))
    }

    fn mcp_startup_media(
        &self,
        _slots: &[emu198x_shell::MediaSlot],
        _raw_args: &[String],
    ) -> Result<Vec<(String, MediaKind, Vec<u8>)>, LaunchError> {
        self.startup_media()
    }

    fn startup_media(&self) -> Result<Vec<(String, MediaKind, Vec<u8>)>, LaunchError> {
        let Some(path) = &self.prg else {
            return Ok(Vec::new());
        };
        let bytes = read_media(path, MediaKind::Program, "--prg")?;
        Ok(vec![("program-1".to_owned(), MediaKind::Program, bytes)])
    }

    fn report(&self, runtime: &PetRuntime, report: &mut Map<String, Value>) {
        let roms_loaded = runtime.machine().is_some();
        let frames_run = runtime.machine().map_or(0, |m| m.frame_count());
        report.insert("roms_loaded".to_owned(), roms_loaded.into());
        report.insert("frames_run".to_owned(), frames_run.into());
        report.insert("columns".to_owned(), runtime.model().screen_chars().into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu198x_shell::launch::{Mode, Parsed, parse};

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn defaults_to_forty_columns() {
        let parsed = parse::<CommodorePet>(&[]).expect("parses");
        let Parsed::Run { app, common, mode } = parsed else {
            panic!("expected a run");
        };
        assert!(app.firmware.by_id.is_empty());
        assert_eq!(app.model, Model::Pet40Col);
        assert_eq!(common.frames, 0);
        assert_eq!(mode, Mode::Ui);
    }

    #[test]
    fn flags_set_roms_columns_scale_video() {
        let parsed = parse::<CommodorePet>(&args(&[
            "--kernal",
            "k.rom",
            "--columns",
            "80",
            "--scale",
            "2",
            "--video",
            "crt",
            "--prg",
            "hello.prg",
        ]))
        .expect("parses");
        let Parsed::Run { app, common, mode } = parsed else {
            panic!("expected a run");
        };
        assert_eq!(
            app.firmware.by_id.get(KERNAL_FIRMWARE_ID),
            Some(&PathBuf::from("k.rom"))
        );
        assert_eq!(app.model, Model::Pet80Col);
        assert_eq!(app.prg, Some(PathBuf::from("hello.prg")));
        assert_eq!(common.scale, Some(2));
        assert_eq!(common.video.as_deref(), Some("crt"));
        // A bare `--columns` is shared with the UI, so it opens the window.
        assert_eq!(mode, Mode::Ui);
    }

    #[test]
    fn original_static_board_has_an_explicit_profile_choice() {
        let parsed = parse::<CommodorePet>(&args(&[
            "--model",
            "commodore-pet-2001-320008-8k",
            "--frames",
            "120",
        ]))
        .expect("original board CLI");
        let Parsed::Run { app, .. } = parsed else {
            panic!("run");
        };
        assert_eq!(app.model, Model::Pet2001Original8k);
    }

    #[test]
    fn a_bad_column_count_is_a_usage_error() {
        let err = parse::<CommodorePet>(&args(&["--columns", "forty"])).expect_err("rejects");
        assert_eq!(
            err,
            LaunchError::Usage(
                "--columns expects a PET profile ID (or 40/80), got forty".to_owned()
            )
        );
    }

    #[test]
    fn model_selects_by_columns() {
        assert_eq!(Model::from_variant_id("40"), Some(Model::Pet40Col));
        assert_eq!(Model::from_variant_id("80"), Some(Model::Pet80Col));
    }

    /// A zip holding a text file and `bytes` as `member`.
    fn zipped(member: &str, bytes: &[u8]) -> PathBuf {
        use std::io::Write as _;
        let path =
            std::env::temp_dir().join(format!("emu198x-pet-{}-{member}.zip", std::process::id()));
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).expect("create zip"));
        for (name, bytes) in [("readme.txt", &b"notes"[..]), (member, bytes)] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .expect("start zip member");
            zip.write_all(bytes).expect("write zip member");
        }
        zip.finish().expect("finish zip");
        path
    }

    fn runtime() -> PetRuntime {
        PetRuntime::new(
            Model::Pet40Col,
            vec![0xEA; 4096],
            vec![0; 12288],
            vec![0; 2048],
            vec![0; 2048],
        )
        .expect("test ROMs")
    }

    #[test]
    fn tape_flags_that_cannot_work_together_are_refused() {
        for flags in [
            &["--start-tape"][..],
            &["--tape", "in.tap", "--save-tape", "out.tap"],
        ] {
            let Parsed::Run { app, .. } = parse::<CommodorePet>(&args(flags)).expect("parses")
            else {
                panic!("expected a run");
            };
            assert!(
                matches!(app.insert_tape(runtime()), Err(LaunchError::Usage(_))),
                "{flags:?}"
            );
        }
        assert!(!CommodorePet::default().requests_capture());
    }

    #[test]
    fn a_zipped_tape_goes_in_the_deck_and_plays() {
        let mut tap = b"C64-TAPE-RAW\x01\x03\0\0\x04\0\0\0".to_vec();
        tap.extend([0x30; 4]);
        let path = zipped("game.tap", &tap);
        let app = CommodorePet {
            tape: Some(path.clone()),
            start_tape: true,
            ..CommodorePet::default()
        };
        let runtime = app.insert_tape(runtime());
        std::fs::remove_file(&path).expect("remove");
        let runtime = runtime.expect("the tape goes in");
        let deck = runtime.machine().expect("machine").datasette();
        assert_eq!(deck.pulse_count(), 4);
        assert!(deck.sense_active());
    }

    #[test]
    fn a_blank_tape_with_nothing_on_it_is_not_written() {
        let app = CommodorePet {
            save_tape: Some(PathBuf::from("/nonexistent/out.tap")),
            start_tape: true,
            ..CommodorePet::default()
        };
        assert!(app.requests_capture());
        let runtime = app.insert_tape(runtime()).expect("blank tape");
        let mut session = HeadlessSession::new_with_query_provider(
            runtime,
            app.frame_ticks(),
            PetSessionQueryProvider,
        );
        assert!(matches!(
            app.after_run(&mut session),
            Err(LaunchError::Run(reason)) if reason.contains("no cassette recording")
        ));
    }

    #[test]
    fn a_zipped_program_is_opened() {
        let path = zipped("game.prg", b"media");
        let parsed = parse::<CommodorePet>(&args(&["--prg", path.to_str().expect("UTF-8 path")]))
            .expect("parses");
        let Parsed::Run { app, .. } = parsed else {
            panic!("expected a run");
        };
        let media = app.startup_media();
        std::fs::remove_file(&path).expect("remove");
        assert_eq!(
            media.expect("reads"),
            [(
                "program-1".to_owned(),
                MediaKind::Program,
                b"media".to_vec()
            )]
        );
    }
}
