//! Firmware flags and board construction; the shared launcher owns control.
use emu198x_runtime_apple_ii::profiles::{self, Model};
use emu198x_runtime_apple_ii::{AppleIIQueries, AppleIIRuntime};
use emu198x_shell::launch::{Args, LaunchError, MachineApp, read_media};
use emu198x_shell::{FirmwareOverrides, MediaKind, MediaSlot, build_variant};
use serde_json::{Map, Value};
use std::path::PathBuf;

#[derive(Default)]
pub struct AppleII {
    firmware: FirmwareOverrides,
    disks: [Option<PathBuf>; 2],
}
impl MachineApp for AppleII {
    type Runtime = AppleIIRuntime;
    type Query = AppleIIQueries;
    const BIN_NAME: &'static str = "emu198x-apple-ii";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");
    const MACHINE_OPTIONS: &'static str =
        "    --rom PATH         original E000-FFFF Monitor/Integer BASIC ROM (8192 bytes);
                       default ~/.emu198x/roms/apple-ii/original-e000.rom
    --characters PATH  normalized 64-glyph character bitmap (512 bytes);
                       default characters-64.bin in the same directory
    --p5 PATH          optional slot-6 Disk II bootstrap PROM (256 bytes);
                       used when disk-ii-p5.bin is there
    --p6 PATH          optional Disk II sequencer PROM (256 bytes; requires P5);
                       used when disk-ii-p6.bin is there
    --rom-dir DIR      firmware directory (or set EMU198X_APPLE_II_ROM_DIR)
    --disk PATH        drive 1 WOZ image, or a .zip of one (read-only)
    --disk-2 PATH      drive 2 WOZ image, or a .zip of one (read-only)
    Writable work copies use the shared load_media operation.";
    const CONTROLS: &'static str =
        "    Host-layout typing encodes the original keyboard; letters become uppercase.
    Left Alt/Option holds Apple Ctrl (Left Alt+B, Return enters Integer BASIC).
    Machine menu: Pause/Resume and Reset; shared View menu controls presentation.
    Shared type_string and press_key tools encode the original keyboard.
    ASCII letters become uppercase; Ctrl+B enters Integer BASIC from Monitor.
    RESET preserves RAM/media; save states are not available.";
    fn firmware_help() -> String {
        emu198x_shell::firmware_help::<Self::Runtime>()
    }

    fn parse_flag(&mut self, flag: &str, args: &mut Args) -> Result<bool, LaunchError> {
        let image = match flag {
            "--rom" => 0,
            "--characters" => 1,
            "--p5" => 2,
            "--p6" => 3,
            "--rom-dir" => {
                self.firmware.dir = Some(args.path(flag)?);
                return Ok(true);
            }
            "--disk" => {
                self.disks[0] = Some(args.path(flag)?);
                return Ok(true);
            }
            "--disk-2" => {
                self.disks[1] = Some(args.path(flag)?);
                return Ok(true);
            }
            _ => return Ok(false),
        };
        self.firmware
            .pin(profiles::FIRMWARE[image], args.path(flag)?);
        Ok(true)
    }
    fn frame_ticks(&self) -> u64 {
        profiles::FRAME_TICKS
    }
    fn query_provider(&self) -> AppleIIQueries {
        AppleIIQueries
    }
    fn build_runtime(&self) -> Result<AppleIIRuntime, LaunchError> {
        build_variant::<AppleIIRuntime>(Model::default(), &self.firmware)
            .map_err(|err| LaunchError::Run(err.to_string()))
    }
    fn startup_media(&self) -> Result<Vec<(String, MediaKind, Vec<u8>)>, LaunchError> {
        let mut images = Vec::new();
        for (i, path) in self.disks.iter().enumerate() {
            if let Some(path) = path {
                images.push((
                    format!("floppy-{i}"),
                    MediaKind::Disk,
                    read_media(path, MediaKind::Disk, "WOZ disk")?,
                ));
            }
        }
        Ok(images)
    }
    fn mcp_startup_media(
        &self,
        _slots: &[MediaSlot],
        _args: &[String],
    ) -> Result<Vec<(String, MediaKind, Vec<u8>)>, LaunchError> {
        self.startup_media()
    }
    fn report(&self, runtime: &AppleIIRuntime, report: &mut Map<String, Value>) {
        report.insert("rom_loaded".into(), true.into());
        report.insert("frames_run".into(), runtime.machine().frame_count().into());
        report.insert(
            "master_clock".into(),
            runtime.machine().master_clock().into(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// A zip holding a text file and `bytes` as `member`.
    fn zipped(member: &str, bytes: &[u8]) -> PathBuf {
        use std::io::Write as _;
        let path = std::env::temp_dir().join(format!(
            "emu198x-apple-ii-{}-{member}.zip",
            std::process::id()
        ));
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
    fn zipped_disks_are_opened() {
        let path = zipped("game.woz", b"media");
        let app = AppleII {
            disks: [None, Some(path.clone())],
            ..AppleII::default()
        };
        let media = app.startup_media();
        std::fs::remove_file(&path).expect("remove");
        assert_eq!(
            media.expect("reads"),
            [("floppy-1".to_owned(), MediaKind::Disk, b"media".to_vec())]
        );
    }
}
