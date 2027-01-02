//! The Tatung Einstein as a [`MachineApp`]: its flags, runtime, and report fields.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use emu198x_runtime_tatung_einstein::{
    EinsteinRuntime, EinsteinSessionQueryProvider, Model, PortOutput,
};
use emu198x_shell::launch::{Args, LaunchError, MachineApp, read_media};
use emu198x_shell::{
    FirmwareOverrides, HeadlessSession, MediaKind, build_variant, build_variant_or_blank,
};
use serde_json::{Map, Value};

// The frame-granular runtime always finishes the current frame, so a budget
// longer than one frame crosses the next boundary and emits two frames per
// MCP call. The old 80,000-tick nominal (4 MHz / 50 Hz) did exactly that.
//
// The VDP is clocked from the CPU through a rational accumulator, so the PAL
// frame alternates 79,747 and 79,746 T-states -- 79,746.5 on average, with no
// exact integer period. Take the floor: every real frame is then at least as
// long as the budget, so `run_frames(n)` never overshoots, and the half-tick
// shortfall only costs a frame once it accumulates past one full frame
// (n > 159,492, roughly 53 minutes of emulated time).
pub const FRAME_TICKS_PAL: u64 = Model::Einstein.frame_ticks();

/// The drives: the one the machine came with, room for a second beside it, and
/// two on the external connector.
pub const DISK_SLOTS: [&str; 4] = ["floppy-0", "floppy-1", "floppy-2", "floppy-3"];

/// The machine configuration the flags build up.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Einstein {
    pub firmware: FirmwareOverrides,
    /// `--disk PATH` and `--disk-1 PATH` to `--disk-3 PATH`: a disk for each
    /// drive, with the numbers XtalDOS gives them.
    pub disks: [Option<PathBuf>; 4],
    /// A printer in the printer socket, and the file for what it prints.
    pub printer_output: Option<PathBuf>,
    /// A cable in the RS-232 socket, and the file for what comes down it.
    pub serial_output: Option<PathBuf>,
}

impl Einstein {
    /// Plug in what `--printer-output` and `--serial-output` ask for.
    fn plug_in_outputs(&self, runtime: &mut EinsteinRuntime) -> Result<(), LaunchError> {
        if let Some(path) = &self.printer_output {
            runtime.connect_printer(new_output(path, "printer")?);
        }
        if let Some(path) = &self.serial_output {
            runtime.connect_serial(new_output(path, "serial cable")?);
        }
        Ok(())
    }
}

/// Somewhere for `device` to send what it receives. The file must be new, so
/// that a mistyped name can't cost someone a file.
fn new_output(path: &Path, device: &'static str) -> Result<PortOutput, LaunchError> {
    let file = File::create_new(path).map_err(|err| {
        format!(
            "failed to create {} for the {device}: {err}",
            path.display()
        )
    })?;
    Ok(PortOutput::new(OutputFile {
        file,
        path: path.to_owned(),
        device,
    }))
}

/// A file that says so when a write fails, because in the window the machine
/// only sees its device go away.
struct OutputFile {
    file: File,
    path: PathBuf,
    device: &'static str,
}

impl Write for OutputFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.file.write(bytes).inspect_err(|error| {
            eprintln!(
                "{}: off line, as {} could not be written: {error}",
                self.device,
                self.path.display()
            );
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl MachineApp for Einstein {
    type Runtime = EinsteinRuntime;
    type Query = EinsteinSessionQueryProvider;

    const BIN_NAME: &'static str = "emu198x-tatung-einstein";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");
    const MACHINE_OPTIONS: &'static str = "    --mos PATH      Einstein MOS ROM (8 KB); default
                    ~/.emu198x/roms/tatung-einstein/mos.rom
                    (or set EMU198X_EINSTEIN_MOS)
    --rom PATH|ID=PATH pin the MOS image (firmware ID: tatung-einstein-mos)
    --rom-dir DIR   firmware directory (or set EMU198X_EINSTEIN_ROM_DIR)
    --disk PATH     .dsk floppy, or a .zip of one, for drive 0
    --disk-1 PATH   the same for drive 1, and --disk-2 and --disk-3 for the
                    external drives 2 and 3. These disks are write-protected
    --printer-output FILE
                    plug in a printer and save every byte the Einstein sends it
                    to FILE, which must not exist yet
    --serial-output FILE
                    plug in an RS-232 cable and save every byte the Einstein
                    sends down it to FILE, which must not exist yet";
    const CONTROLS: &'static str = "    Close window    quit (or use the platform Quit shortcut)
    Cmd/Ctrl+Shift+R  hard reset
    Cmd/Ctrl+P      pause / resume
    Ctrl+Pause      Ctrl-BREAK (boot disk)
    A-Z 0-9 etc.    the Einstein keyboard
    Shift / Ctrl    the Einstein SHIFT / CONTROL keys
    Gamepad         joystick (player 1)";

    fn firmware_help() -> String {
        emu198x_shell::firmware_help::<Self::Runtime>()
    }

    fn parse_flag(&mut self, flag: &str, args: &mut Args) -> Result<bool, LaunchError> {
        match flag {
            "--rom" => self
                .firmware
                .add_spec(
                    &args.value(flag)?,
                    Model::Einstein.profile_id(),
                    &Model::Einstein.firmware_sources(),
                )
                .map_err(|err| LaunchError::Usage(err.to_string()))?,
            "--rom-dir" => self.firmware.dir = Some(args.path(flag)?),
            "--mos" => self.firmware.pin(
                emu198x_runtime_tatung_einstein::ROM_FIRMWARE_ID,
                args.path(flag)?,
            ),
            "--disk" => self.disks[0] = Some(args.path(flag)?),
            "--disk-1" => self.disks[1] = Some(args.path(flag)?),
            "--disk-2" => self.disks[2] = Some(args.path(flag)?),
            "--disk-3" => self.disks[3] = Some(args.path(flag)?),
            "--printer-output" => self.printer_output = Some(args.path(flag)?),
            "--serial-output" => self.serial_output = Some(args.path(flag)?),
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn frame_ticks(&self) -> u64 {
        FRAME_TICKS_PAL
    }

    fn query_provider(&self) -> EinsteinSessionQueryProvider {
        EinsteinSessionQueryProvider
    }

    fn build_runtime(&self) -> Result<EinsteinRuntime, LaunchError> {
        let mut runtime = build_variant::<EinsteinRuntime>(Model::Einstein, &self.firmware)
            .map_err(|err| LaunchError::Run(err.to_string()))?;
        self.plug_in_outputs(&mut runtime)?;
        Ok(runtime)
    }

    fn build_mcp_runtime(&self) -> Result<EinsteinRuntime, LaunchError> {
        let mut runtime =
            build_variant_or_blank(Model::Einstein, &self.firmware, EinsteinRuntime::blank)
                .map_err(|err| LaunchError::Run(err.to_string()))?;
        self.plug_in_outputs(&mut runtime)?;
        Ok(runtime)
    }

    fn startup_media(&self) -> Result<Vec<(String, MediaKind, Vec<u8>)>, LaunchError> {
        let mut media = Vec::new();
        for (slot, path) in DISK_SLOTS.into_iter().zip(&self.disks) {
            if let Some(path) = path {
                let bytes = read_media(path, MediaKind::Disk, "--disk")?;
                media.push((slot.to_owned(), MediaKind::Disk, bytes));
            }
        }
        Ok(media)
    }

    fn mcp_startup_media(
        &self,
        _slots: &[emu198x_shell::MediaSlot],
        _raw_args: &[String],
    ) -> Result<Vec<(String, MediaKind, Vec<u8>)>, LaunchError> {
        self.startup_media()
    }

    fn requests_capture(&self) -> bool {
        self.printer_output.is_some() || self.serial_output.is_some()
    }

    fn after_run(
        &self,
        session: &mut HeadlessSession<EinsteinRuntime, EinsteinSessionQueryProvider>,
    ) -> Result<(), LaunchError> {
        let runtime = session.machine();
        for (device, error) in [
            ("printer", runtime.printer_error()),
            ("serial port", runtime.serial_error()),
        ] {
            if let Some(error) = error {
                return Err(format!("the {device}'s output could not be written: {error}").into());
            }
        }
        Ok(())
    }

    fn report(&self, runtime: &EinsteinRuntime, report: &mut Map<String, Value>) {
        let frames_run = runtime.machine().map_or(0, |m| m.frame_count());
        report.insert("mos_loaded".to_owned(), runtime.machine().is_some().into());
        report.insert("frames_run".to_owned(), frames_run.into());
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
    fn headless_script_fits_one_megabyte_stack() {
        use emu198x_runtime_tatung_einstein::ROM_FIRMWARE_ID;
        use emu198x_shell::launch::{CommonCli, script_report};

        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let directory =
            std::env::temp_dir().join(format!("einstein-stack-budget-{}", std::process::id()));
        std::fs::create_dir(&directory).expect("new synthetic fixture directory");
        let fixture = Fixture(directory);
        let mos = fixture.0.join("mos.rom");
        let script = fixture.0.join("script.json");
        std::fs::write(&mos, vec![0x76; 8192]).expect("synthetic MOS");
        std::fs::write(&script, r#"[{"action":"memory_read","addr":0,"len":1}]"#)
            .expect("observation script");
        std::thread::Builder::new()
            .name("einstein-native-stack-budget".to_owned())
            .stack_size(1024 * 1024)
            .spawn(move || {
                let mut app = Einstein::default();
                app.firmware.pin(ROM_FIRMWARE_ID, mos);
                let common = CommonCli {
                    script: Some(script),
                    ..CommonCli::default()
                };
                let report = script_report(&app, &common).expect("bounded-stack script");
                assert_eq!(report["mos_loaded"], true);
                assert_eq!(
                    report["observations"][0]["bytes"],
                    serde_json::json!([0x76])
                );
            })
            .expect("bounded-stack thread")
            .join()
            .expect("bounded-stack execution");
    }

    #[test]
    fn parse_cli_defaults() {
        let Parsed::Run { app, .. } = parse::<Einstein>(&[]).expect("parses") else {
            panic!("expected a run");
        };
        assert_eq!(app.firmware, FirmwareOverrides::none());
        assert_eq!(app.disks, [const { None }; 4]);
    }

    #[test]
    fn parse_cli_accepts_mos_scale_video() {
        let parsed = parse::<Einstein>(&args(&[
            "--mos", "mos.rom", "--scale", "4", "--video", "crt",
        ]))
        .expect("parses");
        let Parsed::Run { app, common, mode } = parsed else {
            panic!("expected a run");
        };
        assert_eq!(
            app.firmware
                .by_id
                .get(emu198x_runtime_tatung_einstein::ROM_FIRMWARE_ID),
            Some(&PathBuf::from("mos.rom"))
        );
        assert_eq!(common.scale, Some(4));
        assert_eq!(common.video.as_deref(), Some("crt"));
        assert_eq!(mode, Mode::Ui);
    }

    /// An MOS that prints `P` and sends `S`: each value goes to its port, as
    /// the real one does it, and then it loops.
    fn printing_mos() -> Vec<u8> {
        let mut mos = Vec::new();
        for (port, value) in [
            (0x28, 0x47),
            (0x28, 13),
            (0x11, 0xCE),
            (0x11, 0x27),
            (0x31, 0x0F),
            (0x30, b'P'),
            (0x10, b'S'),
        ] {
            mos.extend([0x3E, value, 0xD3, port]); // LD A,value : OUT (port),A
        }
        mos.extend([0x18, 0xFE]);
        mos.resize(8 * 1024, 0);
        mos
    }

    #[test]
    fn the_outputs_go_to_new_files_and_never_over_an_old_one() {
        use emu198x_shell::launch::{CommonCli, script_report};

        let directory =
            std::env::temp_dir().join(format!("einstein-outputs-{}", std::process::id()));
        std::fs::create_dir(&directory).expect("a new directory");
        let [mos, paper, line] = ["mos.rom", "paper", "line"].map(|name| directory.join(name));
        std::fs::write(&mos, printing_mos()).expect("write the MOS");
        let flags = [
            ("--mos", &mos),
            ("--printer-output", &paper),
            ("--serial-output", &line),
        ];
        let list: Vec<String> = flags
            .iter()
            .flat_map(|(flag, path)| [(*flag).to_owned(), path.display().to_string()])
            .collect();
        let Parsed::Run { app, .. } = parse::<Einstein>(&list).expect("parses") else {
            panic!("expected a run");
        };
        let common = CommonCli {
            frames: 2,
            ..CommonCli::default()
        };
        script_report(&app, &common).expect("runs");
        let written = [&paper, &line].map(|path| std::fs::read(path).expect("a file"));
        let again = script_report(&app, &common).map(|_| ());
        let kept = [&paper, &line].map(|path| std::fs::read(path).expect("a file"));
        std::fs::remove_dir_all(&directory).expect("tidy up");
        assert_eq!(written, [b"P", b"S"]);
        let error = again.expect_err("the files exist").to_string();
        assert!(error.contains(&paper.display().to_string()), "{error}");
        assert_eq!(kept, written);
    }

    #[test]
    fn native_budget_runs_exact_requested_frame_count() {
        let runtime =
            EinsteinRuntime::new(Model::Einstein, vec![0; 8 * 1024]).expect("valid test ROM");
        let mut session = HeadlessSession::new(runtime, FRAME_TICKS_PAL);

        session.run_frames(1).expect("first frame");
        assert_eq!(
            session.machine().machine().expect("machine").frame_count(),
            1
        );

        session.run_frames(3).expect("three more frames");
        assert_eq!(
            session.machine().machine().expect("machine").frame_count(),
            4
        );
    }

    /// The budget must be the *largest* value that still never overshoots:
    /// equal to the shortest real frame. Any larger and `run_frames(n)`
    /// crosses a boundary and emits n+1 frames; any smaller and the per-frame
    /// shortfall eventually swallows a whole frame on a long run.
    #[test]
    fn native_budget_equals_the_shortest_real_frame() {
        let runtime =
            EinsteinRuntime::new(Model::Einstein, vec![0; 8 * 1024]).expect("valid test ROM");
        let mut session = HeadlessSession::new(runtime, FRAME_TICKS_PAL);

        let mut shortest = u64::MAX;
        for expected in 1..=4 {
            let before = session.time().0;
            session.run_frames(1).expect("one frame");
            // Each call must advance exactly one frame, so the elapsed tick
            // count is that frame's true length.
            assert_eq!(
                session.machine().machine().expect("machine").frame_count(),
                expected,
                "budget {FRAME_TICKS_PAL} crossed a frame boundary",
            );
            shortest = shortest.min(session.time().0 - before);
        }

        assert_eq!(
            FRAME_TICKS_PAL, shortest,
            "budget should equal the shortest real frame",
        );
    }
}
