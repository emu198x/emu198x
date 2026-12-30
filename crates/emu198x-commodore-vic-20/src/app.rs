//! The Commodore VIC-20 as a [`MachineApp`]: its flags, runtime, and report fields.

use emu198x_runtime_commodore_vic_20::{
    BASIC_FIRMWARE_ID, CHAR_FIRMWARE_ID, DRIVE_1541_FIRMWARE_ID, KERNAL_FIRMWARE_ID, Model,
    Vic20RamExpansion, Vic20Runtime, Vic20SessionQueryProvider,
};
use emu198x_shell::export::write_new_file;
use emu198x_shell::launch::{Args, LaunchError, MachineApp, read_media};
use emu198x_shell::{
    ControlCommand, FirmwareOverrides, HeadlessSession, MachineCore, MediaImage, MediaKind,
    MediaSet, MediaTransportAction, MediaTransportCommand, build_variant, build_variant_or_blank,
};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

/// The machine configuration the flags build up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Vic20 {
    pub firmware: FirmwareOverrides,
    pub model: Model,
    pub ram_expansion: Vic20RamExpansion,
    /// `--prg PATH`: a program injected after boot and auto-RUN.
    pub prg: Option<PathBuf>,
    /// `--prg-sys`: launch the program with SYS (machine code) instead of RUN.
    pub prg_sys: bool,
    /// `--tape PATH`: a TAP image in the Datasette.
    pub tape: Option<PathBuf>,
    /// `--start-tape`: press PLAY at startup.
    pub start_tape: bool,
    /// `--disk PATH`: a D64 or G64 image in drive 8.
    pub disk: Option<PathBuf>,
    /// Let the machine write to `--disk` in memory. The window does; it can
    /// export the result. The file is never changed.
    pub disk_writable: bool,
    /// `--save-tape PATH`: record on a blank tape and write it after the run.
    pub save_tape: Option<PathBuf>,
    /// `--save-disk PATH`: make `--disk` writable and write it after the run.
    pub save_disk: Option<PathBuf>,
    /// `--esp-at-tcp`: attach an ESP-AT modem with a real TCP bridge.
    pub esp_at_tcp: bool,
}

impl Default for Vic20 {
    fn default() -> Self {
        Self {
            firmware: FirmwareOverrides::none(),
            model: Model::Vic20Pal,
            ram_expansion: Vic20RamExpansion::NONE,
            prg: None,
            prg_sys: false,
            tape: None,
            start_tape: false,
            disk: None,
            disk_writable: false,
            save_tape: None,
            save_disk: None,
            esp_at_tcp: false,
        }
    }
}

impl Vic20 {
    fn configure_runtime(&self, mut runtime: Vic20Runtime) -> Result<Vic20Runtime, LaunchError> {
        self.check_media_flags()?;
        if runtime.machine().is_some()
            && runtime.drive8().is_none()
            && self.firmware.dir.is_none()
            && let Some(rom) = c64_folder_dos_rom()
        {
            runtime
                .attach_drive_1541(rom)
                .map_err(|err| LaunchError::Run(err.to_string()))?;
        }
        runtime.set_ram_expansion(self.ram_expansion);
        self.insert_media(&mut runtime)?;
        if self.esp_at_tcp {
            let cycles_per_bit = match self.model {
                Model::Vic20Pal => 115,
                Model::Vic20Ntsc => 107,
            };
            runtime.attach_esp_at_tcp_bridge(cycles_per_bit, 64);
        }
        if let Some(path) = self.prg.as_deref().filter(|_| self.prg_sys) {
            let bytes = read_media(path, MediaKind::Program, "--prg")?;
            let mut session = HeadlessSession::new_with_query_provider(
                runtime,
                self.frame_ticks(),
                Vic20SessionQueryProvider,
            );
            session
                .run_frames(150)
                .map_err(|err| LaunchError::Run(format!("boot-to-READY run failed: {err}")))?;
            session
                .machine_mut()
                .autoload_prg(&bytes, true)
                .map_err(|err| LaunchError::Run(format!("PRG autoload failed: {err}")))?;
            return Ok(session.into_machine());
        }
        Ok(runtime)
    }

    /// Refuse media flags that contradict each other.
    fn check_media_flags(&self) -> Result<(), LaunchError> {
        let usage = |message: &str| Err(LaunchError::Usage(message.to_owned()));
        if self.start_tape && self.tape.is_none() {
            return usage("--start-tape requires --tape PATH");
        }
        if self.save_tape.is_some() && self.tape.is_some() {
            return usage("--save-tape records on a blank tape, so it can't be used with --tape");
        }
        if self.save_disk.is_some() && self.disk.is_none() {
            return usage("--save-disk requires --disk PATH");
        }
        Ok(())
    }

    /// Put the tape and disk in, and press PLAY if asked.
    fn insert_media(&self, runtime: &mut Vic20Runtime) -> Result<(), LaunchError> {
        let load = |runtime: &mut Vic20Runtime, image: MediaImage<'_>| {
            let mut media = MediaSet::new();
            media.push(image);
            runtime
                .load_media(&media)
                .map_err(|err| LaunchError::Run(err.to_string()))
        };
        if let Some(path) = &self.tape {
            let bytes = read_media(path, MediaKind::Tape, "--tape")?;
            load(runtime, MediaImage::new("tape-1", MediaKind::Tape, &bytes))?;
        } else if self.save_tape.is_some() {
            let blank = MediaImage::new("tape-1", MediaKind::Tape, &[]).writable(true);
            load(runtime, blank)?;
        }
        if let Some(path) = &self.disk {
            let bytes = read_media(path, MediaKind::Disk, "--disk")?;
            let disk = MediaImage::new("drive-8", MediaKind::Disk, &bytes)
                .writable(self.disk_writable || self.save_disk.is_some());
            load(runtime, disk)?;
        }
        if self.start_tape {
            runtime
                .command(&ControlCommand::MediaTransport(MediaTransportCommand::new(
                    "tape-1",
                    MediaTransportAction::Start,
                )))
                .map_err(|err| LaunchError::Run(err.to_string()))?;
        }
        Ok(())
    }
}

/// The 1541's DOS ROM from the C64's folder, where most people already have it.
fn c64_folder_dos_rom() -> Option<Vec<u8>> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    std::fs::read(Path::new(&home).join(".emu198x/roms/commodore-c64/1541.rom")).ok()
}

fn write_image(path: &Path, bytes: &[u8]) -> Result<(), LaunchError> {
    write_new_file(path, bytes)
        .map_err(|err| LaunchError::Run(format!("failed to write {}: {err}", path.display())))
}

impl MachineApp for Vic20 {
    type Runtime = Vic20Runtime;
    type Query = Vic20SessionQueryProvider;

    const BIN_NAME: &'static str = "emu198x-commodore-vic-20";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");
    const SCRIPT_FLAGS: &'static [&'static str] = &["--save-tape", "--save-disk"];
    const MACHINE_OPTIONS: &'static str = "    --kernal PATH   KERNAL ROM (8 KB)
    --basic PATH    BASIC ROM (8 KB)
    --char PATH     character ROM (4 KB)
                    ROM defaults: $EMU198X_VIC20_{KERNAL,BASIC,CHAR}, then
                    ~/.emu198x/roms/commodore-vic-20/{kernal,basic,chargen}.rom
    --drive-rom PATH  1541 DOS ROM (16 KB), needed for disks. Default:
                    1541.rom in the VIC-20's ROM folder, then in
                    ~/.emu198x/roms/commodore-c64
    --rom ID=PATH   pin one of the catalogue ROM images
    --rom-dir DIR   firmware directory (or EMU198X_VIC20_ROM_DIR)
    --model ID      commodore-vic-20-ntsc | commodore-vic-20-pal
    --region MODE   ntsc | pal [default: pal]
    --ram-expansion SPEC
                    RAM expansion cartridges [default: none]
                    none | 3k | 8k | 16k | 24k, or a DIP-switched
                    8k@2000 | 8k@4000 | 8k@6000 | 8k@a000, joined
                    with + (3k+8k, 8k@2000+8k@6000)
    --prg PATH      inject a .PRG, the first program in a .T64, or a
                    .zip of either, after boot and auto-RUN it. A
                    canonical BASIC load address fits what it needs
                    ($0401 -> 3k, $1201 -> BLK1); cartridges already
                    named by --ram-expansion are kept
    --prg-sys       launch the --prg with SYS <load-addr> (machine
                    code) instead of RUN (BASIC)
    --tape PATH     put a TAP image, or a .zip of one, in the tape deck
    --start-tape    press PLAY on the --tape at startup
    --disk PATH     put a D64 or G64 image, or a .zip of one, in drive 8
    --save-tape PATH
                    put a blank tape in, with RECORD pressed, and write
                    what SAVE recorded to a new .tap (headless)
    --save-disk PATH
                    let the machine write to the --disk, and write the
                    changed disk to a new file (headless)
    --esp-at-tcp    attach an ESP-AT modem (9600 baud initially,
                    with AT+UART_CUR support); CIPSTART opens a real
                    TCP connection (64-byte frame reassembly)";
    const CONTROLS: &'static str = "    Close window    quit (or use the platform Quit shortcut)
    Cmd/Ctrl+Shift+R  hard reset
    Cmd/Ctrl+P      pause / resume
    Cmd/Ctrl+T      start / stop tape
    Cmd/Ctrl+Shift+E  export the tape recording to a new file
    A-Z 0-9 etc.    the VIC-20 keyboard
    Right / Down    the two cursor keys; Tab = RUN/STOP, Alt = Commodore
    Gamepad         joystick (single control port)";

    fn firmware_help() -> String {
        emu198x_shell::firmware_help::<Self::Runtime>()
    }

    fn parse_flag(&mut self, flag: &str, args: &mut Args) -> Result<bool, LaunchError> {
        match flag {
            "--kernal" => self.firmware.pin(KERNAL_FIRMWARE_ID, args.path(flag)?),
            "--basic" => self.firmware.pin(BASIC_FIRMWARE_ID, args.path(flag)?),
            "--char" => self.firmware.pin(CHAR_FIRMWARE_ID, args.path(flag)?),
            "--drive-rom" => self.firmware.pin(DRIVE_1541_FIRMWARE_ID, args.path(flag)?),
            "--rom-dir" => self.firmware.dir = Some(args.path(flag)?),
            "--rom" => self
                .firmware
                .add_spec(
                    &args.value(flag)?,
                    self.model.variant_id(),
                    &self.model.firmware_sources(),
                )
                .map_err(|err| LaunchError::Usage(err.to_string()))?,
            "--model" => {
                let id = args.value(flag)?;
                self.model = Model::from_variant_id(&id).ok_or_else(|| {
                    LaunchError::Usage(format!(
                        "unknown VIC-20 model `{id}`; expected {}",
                        Model::VARIANT_IDS.join(", ")
                    ))
                })?;
            }
            "--region" => {
                self.model = match args.value(flag)?.as_str() {
                    "ntsc" => Model::Vic20Ntsc,
                    "pal" => Model::Vic20Pal,
                    other => {
                        return Err(LaunchError::Usage(format!(
                            "--region expects ntsc|pal, got {other}"
                        )));
                    }
                };
            }
            "--ram-expansion" => {
                let spec = args.value(flag)?;
                self.ram_expansion = Vic20RamExpansion::parse(&spec).map_err(|reason| {
                    LaunchError::Usage(format!("--ram-expansion {spec}: {reason}"))
                })?;
            }
            // Removed in #1363. The old value folded the 3K expander and the
            // block cartridges into one number, so silently reinterpreting it
            // would change which RAM a script gets.
            "--ram-expansion-kb" => {
                return Err(LaunchError::Usage(
                    "--ram-expansion-kb was removed because it could not express a plain 8K \
                     cartridge; use --ram-expansion (none|3k|8k|16k|24k, e.g. 3k+8k for what \
                     --ram-expansion-kb 11 used to mean)"
                        .to_owned(),
                ));
            }
            "--prg" => self.prg = Some(args.path(flag)?),
            "--prg-sys" => self.prg_sys = true,
            "--tape" => self.tape = Some(args.path(flag)?),
            "--start-tape" => self.start_tape = true,
            "--disk" => self.disk = Some(args.path(flag)?),
            "--save-tape" => self.save_tape = Some(args.path(flag)?),
            "--save-disk" => self.save_disk = Some(args.path(flag)?),
            "--esp-at-tcp" => self.esp_at_tcp = true,
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// A saved tape or disk is a capture: with nothing to run it would be
    /// written unchanged and read as a success.
    fn requests_capture(&self) -> bool {
        self.save_tape.is_some() || self.save_disk.is_some()
    }

    fn after_run(
        &self,
        session: &mut HeadlessSession<Vic20Runtime, Vic20SessionQueryProvider>,
    ) -> Result<(), LaunchError> {
        let runtime = session.machine();
        if let Some(path) = &self.save_tape {
            let tape = runtime
                .flush_tape_image()
                .map_err(LaunchError::Run)?
                .ok_or_else(|| LaunchError::Run("--save-tape: no tape was recorded".to_owned()))?;
            write_image(path, &tape)?;
        }
        if let Some(path) = &self.save_disk {
            let disk = runtime.flush_drive8_image().ok_or_else(|| {
                LaunchError::Run("--save-disk: there is no disk in drive 8".to_owned())
            })?;
            write_image(path, &disk)?;
        }
        Ok(())
    }

    fn frame_ticks(&self) -> u64 {
        self.model.frame_ticks()
    }

    fn query_provider(&self) -> Vic20SessionQueryProvider {
        Vic20SessionQueryProvider
    }

    fn build_runtime(&self) -> Result<Vic20Runtime, LaunchError> {
        let runtime = build_variant::<Vic20Runtime>(self.model, &self.firmware)
            .map_err(|err| LaunchError::Run(err.to_string()))?;
        self.configure_runtime(runtime)
    }

    fn build_mcp_runtime(&self) -> Result<Vic20Runtime, LaunchError> {
        let runtime =
            build_variant_or_blank::<Vic20Runtime>(self.model, &self.firmware, Vic20Runtime::blank)
                .map_err(|err| LaunchError::Run(err.to_string()))?;
        self.configure_runtime(runtime)
    }

    fn mcp_startup_media(
        &self,
        _slots: &[emu198x_shell::MediaSlot],
        _raw_args: &[String],
    ) -> Result<Vec<(String, MediaKind, Vec<u8>)>, LaunchError> {
        self.startup_media()
    }

    /// Ordinary BASIC PRGs use the standard media path; the runtime delays
    /// their injection until the KERNAL has reached READY.
    fn startup_media(&self) -> Result<Vec<(String, MediaKind, Vec<u8>)>, LaunchError> {
        let Some(path) = self.prg.as_deref().filter(|_| !self.prg_sys) else {
            return Ok(Vec::new());
        };
        let bytes = read_media(path, MediaKind::Program, "--prg")?;
        Ok(vec![("program-1".to_owned(), MediaKind::Program, bytes)])
    }

    fn report(&self, runtime: &Vic20Runtime, report: &mut Map<String, Value>) {
        let roms_loaded = runtime.machine().is_some();
        let frames_run = runtime.machine().map_or(0, |m| m.frame_count());
        let bridge = runtime.esp_at_tcp_bridge();
        report.insert("roms_loaded".to_owned(), roms_loaded.into());
        report.insert("frames_run".to_owned(), frames_run.into());
        report.insert(
            "ram_expansion".to_owned(),
            runtime.ram_expansion().to_string().into(),
        );
        report.insert(
            "ram_expansion_kb".to_owned(),
            runtime.ram_expansion_kb().into(),
        );
        report.insert(
            "esp_at_tcp_error".to_owned(),
            bridge.and_then(|bridge| bridge.last_error()).into(),
        );
        report.insert(
            "esp_at_received_hex".to_owned(),
            bridge
                .map(|bridge| {
                    bridge
                        .diagnostic_received()
                        .iter()
                        .map(|byte| format!("{byte:02x}"))
                        .collect::<Vec<_>>()
                        .join("")
                })
                .into(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu198x_shell::launch::{Mode, Parsed, parse};

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    fn app(list: &[&str]) -> Vic20 {
        match parse::<Vic20>(&args(list)).expect("parses") {
            Parsed::Run { app, .. } => app,
            Parsed::Help => panic!("expected a run"),
        }
    }

    #[test]
    fn defaults_to_pal_with_no_expansion() {
        let Parsed::Run { app, mode, .. } = parse::<Vic20>(&[]).expect("parses") else {
            panic!("expected a run");
        };
        assert_eq!(app.model, Model::Vic20Pal);
        assert_eq!(app.ram_expansion, Vic20RamExpansion::NONE);
        assert_eq!(mode, Mode::Ui);
    }

    #[test]
    fn flags_set_roms_region_scale_video() {
        let parsed = parse::<Vic20>(&args(&[
            "--kernal",
            "k.rom",
            "--region",
            "ntsc",
            "--scale",
            "2",
            "--video",
            "crt",
            "--prg",
            "game.prg",
            "--prg-sys",
            "--esp-at-tcp",
        ]))
        .expect("parses");
        let Parsed::Run { app, common, mode } = parsed else {
            panic!("expected a run");
        };
        assert_eq!(
            app.firmware.by_id.get(KERNAL_FIRMWARE_ID),
            Some(&PathBuf::from("k.rom"))
        );
        assert_eq!(app.model, Model::Vic20Ntsc);
        assert_eq!(app.prg, Some(PathBuf::from("game.prg")));
        assert!(app.prg_sys);
        assert!(app.esp_at_tcp);
        assert_eq!(common.scale, Some(2));
        assert_eq!(common.video.as_deref(), Some("crt"));
        // A bare `--region` is shared with the UI, so it opens the window.
        assert_eq!(mode, Mode::Ui);
    }

    #[test]
    fn ram_expansion_flag_accepts_hardware_shaped_specs() {
        for (spec, expected) in [
            ("none", Vic20RamExpansion::NONE),
            ("3k", Vic20RamExpansion::EXP_3K),
            ("8k", Vic20RamExpansion::EXP_8K),
            ("16k", Vic20RamExpansion::EXP_16K),
            ("24k", Vic20RamExpansion::EXP_24K),
        ] {
            assert_eq!(
                app(&["--ram-expansion", spec]).ram_expansion,
                expected,
                "{spec}"
            );
        }

        let module = app(&["--ram-expansion", "3k+8k"]);
        assert!(module.ram_expansion.exp_3k && module.ram_expansion.blk1);

        let dipped = app(&["--ram-expansion", "8k@4000"]);
        assert!(dipped.ram_expansion.blk2 && !dipped.ram_expansion.blk1);
    }

    #[test]
    fn removed_ram_expansion_kb_flag_is_a_usage_error() {
        let err = parse::<Vic20>(&args(&["--ram-expansion-kb", "11"])).expect_err("rejects");
        assert!(matches!(err, LaunchError::Usage(message) if message.contains("--ram-expansion")));
    }

    #[test]
    fn media_flags_that_cannot_work_together_are_refused() {
        for flags in [
            &["--start-tape"][..],
            &["--save-disk", "out.d64"],
            &["--tape", "in.tap", "--save-tape", "out.tap"],
        ] {
            assert!(
                matches!(app(flags).check_media_flags(), Err(LaunchError::Usage(_))),
                "{flags:?}"
            );
        }
        let app = app(&["--disk", "in.d64", "--save-disk", "out.d64"]);
        assert!(app.check_media_flags().is_ok());
        assert!(app.requests_capture());
        assert!(!Vic20::default().requests_capture());
    }

    #[test]
    fn region_frame_ticks_match() {
        assert_eq!(Model::Vic20Pal.frame_ticks(), 71 * 312);
        assert_eq!(Model::Vic20Ntsc.frame_ticks(), 65 * 261);
    }

    /// A zip holding a text file and `bytes` as `member`.
    fn zipped(member: &str, bytes: &[u8]) -> PathBuf {
        use std::io::Write as _;
        let path =
            std::env::temp_dir().join(format!("emu198x-vic20-{}-{member}.zip", std::process::id()));
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).expect("create zip"));
        for (name, bytes) in [("readme.txt", &b"notes"[..]), (member, bytes)] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .expect("start zip member");
            zip.write_all(bytes).expect("write zip member");
        }
        zip.finish().expect("finish zip");
        path
    }

    #[test]
    fn a_zipped_program_is_opened() {
        for member in ["game.prg", "game.t64"] {
            let path = zipped(member, b"media");
            let parsed = parse::<Vic20>(&args(&["--prg", path.to_str().expect("UTF-8 path")]))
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

    #[test]
    fn a_zipped_machine_code_program_tape_and_disk_reach_the_machine() {
        let mut runtime = Vic20Runtime::new(
            Model::Vic20Pal,
            vec![0; 8 * 1024],
            vec![0; 8 * 1024],
            vec![0; 4 * 1024],
        )
        .expect("test ROMs");
        runtime
            .attach_drive_1541(vec![0; 16 * 1024])
            .expect("test DOS ROM");
        let mut tap = b"C64-TAPE-RAW\x01\x01\0\0\x04\0\0\0".to_vec();
        tap.extend([0x30; 4]);
        let disk = vec![0; 174_848];
        let [prg_zip, tape_zip, disk_zip] = [
            zipped("code.prg", &[0x01, 0x10, 0xA9, 0x42]),
            zipped("game.tap", &tap),
            zipped("game.d64", &disk),
        ];
        let app = Vic20 {
            prg: Some(prg_zip.clone()),
            prg_sys: true,
            tape: Some(tape_zip.clone()),
            disk: Some(disk_zip.clone()),
            ..Vic20::default()
        };
        let runtime = app.configure_runtime(runtime);
        for path in [prg_zip, tape_zip, disk_zip] {
            std::fs::remove_file(path).expect("remove");
        }
        let runtime = runtime.expect("zipped media loads");
        let machine = runtime.machine().expect("machine");
        assert_eq!([0x1001, 0x1002].map(|at| machine.peek(at)), [0xA9, 0x42]);
        assert_eq!(runtime.flush_drive8_image(), Some(disk));
    }
}
