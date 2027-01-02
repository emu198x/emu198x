//! The Amiga as a [`MachineApp`]: its flags, runtime construction, and MCP
//! tool set.
//!
//! Script mode is the bespoke runner in `script.rs`, reached through
//! [`MachineApp::run_script`]: its report carries boot detection and
//! printed queries, and it intercepts `set_machine` steps to swap the
//! chipset variant mid-script. MCP mode is the launcher's default server
//! with the Amiga debugging tools registered on top. Model selection and
//! Kickstart resolution live in `model.rs`, which the MCP tools share.

use std::path::{Path, PathBuf};

use emu198x_shell::launch::{Args, CommonCli, LaunchError, MachineApp};
use emu198x_shell::mcp::ToolRegistry;
use emu198x_shell::mcp_tools::register_tools_for;
use emu198x_shell::{
    FirmwareOverrides, HeadlessSession, MachineCore, MediaImage, MediaKind, MediaSet,
    build_variant_with, read_firmware, read_media_asset,
};
use motorola_68000::CpuModel;
use runtime_commodore_amiga::{
    AmigaConfig, AmigaRuntimeKind, AmigaSessionQueryProvider, MAX_COMPACT_FLASH_BYTES,
    MAX_HDF_BYTES, Model,
};
use serde_json::{Map, Value};

use crate::mcp::tools::register_amiga_tools;
use crate::printer::{self, Pages};

pub(crate) const DEFAULT_FLOPPY_SLOT: &str = "floppy-0";

/// Media slots of the external drives, DF1 to DF3.
const EXTERNAL_FLOPPY_SLOTS: [&str; 3] = ["floppy-1", "floppy-2", "floppy-3"];

/// The most drives an Amiga takes: DF0 and three external drives.
const MAX_FLOPPY_DRIVES: usize = 4;

/// The machine configuration the flags build up. The default is the
/// canonical Amiga — A500 OCS PAL with Kickstart 1.3 — that vAmiga /
/// FS-UAE / WinUAE also default to.
#[derive(Debug, PartialEq, Eq)]
pub struct Amiga {
    pub model: Model,
    /// A processor in place of the model's own (`--cpu`).
    pub cpu: Option<CpuModel>,
    /// RAM in KiB in place of the model's own (`--chip-ram`, `--slow-ram`
    /// and `--fast-ram`).
    pub chip_ram: Option<u32>,
    pub slow_ram: Option<u32>,
    /// One size for each fast RAM board, in the order they are fitted.
    pub fast_ram: Option<Vec<u32>>,
    pub rom_dir: Option<PathBuf>,
    pub kickstart: Option<PathBuf>,
    pub disk: Option<PathBuf>,
    /// Whether the disks named on the command line have their write-protect
    /// tabs off (`--disk-writable`). The host's files are never changed.
    pub disk_writable: bool,
    pub hdf: Option<PathBuf>,
    pub hdf_writable: bool,
    /// The contents of a RAM card for the PCMCIA slot (`--memory-card`).
    pub memory_card: Option<PathBuf>,
    pub memory_card_writable: bool,
    /// The contents of a CompactFlash card for the PCMCIA slot
    /// (`--compact-flash`).
    pub compact_flash: Option<PathBuf>,
    pub compact_flash_writable: bool,
    /// Disks for DF1 to DF3 (`--disk1` to `--disk3`); each fits its drive.
    pub external_disks: [Option<PathBuf>; 3],
    /// Drives to fit, DF0 included, whether or not they hold a disk.
    pub drives: Option<usize>,
    pub drive_sounds: bool,
    /// The four-player joystick adapter in the parallel port.
    pub parallel_joysticks: bool,
    /// A printer in the parallel port, and the file for what it prints.
    pub printer_output: Option<PathBuf>,
    /// A printer in the parallel port, and the picture of its first page.
    pub printer_pages: Option<PathBuf>,
    /// Nothing plugged into the two controller ports.
    pub empty_ports: bool,
    pub wait_for_boot: Option<u32>,
    pub print_queries: Vec<String>,
}

impl Default for Amiga {
    fn default() -> Self {
        Self {
            model: Model::A500OcsPal,
            cpu: None,
            chip_ram: None,
            slow_ram: None,
            fast_ram: None,
            rom_dir: None,
            kickstart: None,
            disk: None,
            disk_writable: false,
            hdf: None,
            hdf_writable: false,
            memory_card: None,
            memory_card_writable: false,
            compact_flash: None,
            compact_flash_writable: false,
            external_disks: [None, None, None],
            drives: None,
            drive_sounds: false,
            parallel_joysticks: false,
            printer_output: None,
            printer_pages: None,
            empty_ports: false,
            wait_for_boot: None,
            print_queries: Vec::new(),
        }
    }
}

impl Amiga {
    /// The machine the flags describe: the model, with `--cpu` in its
    /// processor socket and the RAM flags' memory fitted.
    pub(crate) fn config(&self) -> Result<AmigaConfig, LaunchError> {
        let config = self
            .model
            .config()
            .with_memory(self.chip_ram, self.slow_ram, None)
            .and_then(|config| match &self.fast_ram {
                Some(sizes) => config.with_fast_boards(sizes),
                None => Ok(config),
            })
            .map_err(LaunchError::Usage)?;
        Ok(match self.cpu {
            Some(cpu) => config.with_cpu_model(cpu),
            None => config,
        })
    }

    /// What the firmware flags add to the convention: `--rom-dir` as the
    /// directory, `--kickstart` pinning the model's one ROM (Kickstart, or
    /// the A1000's bootstrap).
    pub(crate) fn firmware_overrides(&self) -> FirmwareOverrides {
        let mut overrides = FirmwareOverrides {
            dir: self.rom_dir.clone(),
            ..FirmwareOverrides::none()
        };
        if let Some(path) = &self.kickstart {
            for source in self.model.firmware_sources() {
                overrides.pin(source.id, path.clone());
            }
        }
        overrides
    }

    /// Fit the drives `--drives` asks for, then load every disk named on
    /// the command line into its drive.
    pub(crate) fn load_disks(&self, runtime: &mut AmigaRuntimeKind) -> Result<(), LaunchError> {
        if let Some(count) = self.drives {
            runtime
                .fit_floppy_drives(count)
                .map_err(|err| err.to_string())?;
        }
        runtime.set_drive_sounds(self.drive_sounds);
        runtime.set_parallel_joysticks(self.parallel_joysticks);
        runtime.set_controller_ports_empty(self.empty_ports);
        let disks = self.read_disks()?;
        let mut media = MediaSet::new();
        for (slot, bytes) in &disks {
            media.push(MediaImage::new(*slot, MediaKind::Disk, bytes).writable(self.disk_writable));
        }
        runtime.load_media(&media).map_err(|err| err.to_string())?;
        self.load_hdf(runtime)?;
        self.load_pcmcia_card(runtime)?;
        self.load_printer(runtime)?;
        Ok(())
    }

    pub(crate) fn load_hdf(&self, runtime: &mut AmigaRuntimeKind) -> Result<(), LaunchError> {
        let Some(path) = &self.hdf else {
            return if self.hdf_writable {
                Err(LaunchError::Usage(
                    "--hdf-writable requires --hdf PATH".into(),
                ))
            } else {
                Ok(())
            };
        };
        let bytes = read_up_to(
            path,
            MAX_HDF_BYTES,
            "it is larger than 4 GiB, the most the Amiga's ROM can address",
        )
        .map_err(|err| format!("failed to read HDF {}: {err}", path.display()))?;
        if self.hdf_writable {
            runtime.mount_writable_hdf(bytes)
        } else {
            runtime.mount_read_only_hdf(bytes)
        }
        .map_err(|err| err.to_string().into())
    }

    /// Put the card the flags name, of either kind, in the PCMCIA slot.
    pub(crate) fn load_pcmcia_card(
        &self,
        runtime: &mut AmigaRuntimeKind,
    ) -> Result<(), LaunchError> {
        if self.memory_card.is_some() && self.compact_flash.is_some() {
            return Err(LaunchError::Usage(
                "--memory-card and --compact-flash both need the PCMCIA slot, which takes one card"
                    .into(),
            ));
        }
        self.load_memory_card(runtime)?;
        self.load_compact_flash(runtime)
    }

    fn load_compact_flash(&self, runtime: &mut AmigaRuntimeKind) -> Result<(), LaunchError> {
        let Some(path) = &self.compact_flash else {
            return if self.compact_flash_writable {
                Err(LaunchError::Usage(
                    "--compact-flash-writable requires --compact-flash PATH".into(),
                ))
            } else {
                Ok(())
            };
        };
        let bytes = read_up_to(path, MAX_COMPACT_FLASH_BYTES, "it is larger than 4 GiB")
            .map_err(|err| format!("failed to read CompactFlash {}: {err}", path.display()))?;
        runtime
            .insert_compact_flash(bytes, self.compact_flash_writable)
            .map_err(|err| err.to_string().into())
    }

    fn load_memory_card(&self, runtime: &mut AmigaRuntimeKind) -> Result<(), LaunchError> {
        let Some(path) = &self.memory_card else {
            return if self.memory_card_writable {
                Err(LaunchError::Usage(
                    "--memory-card-writable requires --memory-card PATH".into(),
                ))
            } else {
                Ok(())
            };
        };
        let bytes = std::fs::read(path)
            .map_err(|err| format!("failed to read memory card {}: {err}", path.display()))?;
        runtime
            .insert_memory_card(bytes, self.memory_card_writable)
            .map_err(|err| err.to_string().into())
    }

    /// Plug in a printer, if `--printer-output` or `--printer-pages` asks for
    /// one, and return its pages.
    pub(crate) fn load_printer(
        &self,
        runtime: &mut AmigaRuntimeKind,
    ) -> Result<Option<Pages>, LaunchError> {
        let (bytes, pages) = (
            self.printer_output.as_deref(),
            self.printer_pages.as_deref(),
        );
        if self.parallel_joysticks && (bytes.is_some() || pages.is_some()) {
            let flag = if bytes.is_some() { "output" } else { "pages" };
            return Err(LaunchError::Usage(format!(
                "--printer-{flag} and --parallel-joysticks both need the parallel port"
            )));
        }
        printer::connect(runtime, bytes, pages)
    }

    /// Every disk named on the command line, with the slot it goes in.
    pub(crate) fn read_disks(&self) -> Result<Vec<(&'static str, Vec<u8>)>, LaunchError> {
        std::iter::once((DEFAULT_FLOPPY_SLOT, &self.disk))
            .chain(EXTERNAL_FLOPPY_SLOTS.into_iter().zip(&self.external_disks))
            .filter_map(|(slot, path)| path.as_ref().map(|path| (slot, path)))
            .map(|(slot, path)| {
                read_media_asset(path, MediaKind::Disk)
                    .map(|disk| (slot, disk.bytes))
                    .map_err(|err| format!("failed to read disk {}: {err}", path.display()).into())
            })
            .collect()
    }
}

/// A RAM size in KiB from `512K`, `2M` or `0`.
fn ram_size(flag: &str, value: &str) -> Result<u32, LaunchError> {
    let (digits, unit) = match value.as_bytes().last() {
        Some(b'K' | b'k') => (&value[..value.len() - 1], 1),
        Some(b'M' | b'm') => (&value[..value.len() - 1], 1024),
        _ if value == "0" => (value, 1),
        _ => ("", 1),
    };
    digits
        .parse::<u32>()
        .ok()
        .and_then(|size| size.checked_mul(unit))
        .ok_or_else(|| {
            LaunchError::Usage(format!(
                "{flag} expects a size such as 512K or 2M, got {value}"
            ))
        })
}

impl MachineApp for Amiga {
    type Runtime = AmigaRuntimeKind;
    type Query = AmigaSessionQueryProvider;

    const BIN_NAME: &'static str = "emu198x-amiga";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");
    /// Headless-only flags; their presence routes to script mode, so
    /// `--wait-for-boot 300 --print-query boot.reason` runs without an
    /// explicit `--headless`. `--disk` and the firmware flags are shared
    /// with the window and do not.
    const SCRIPT_FLAGS: &'static [&'static str] = &["--wait-for-boot", "--print-query"];
    const MACHINE_OPTIONS: &'static str =
        "    --rom-dir DIR        directory containing Amiga ROM images; default
                         EMU198X_AMIGA_ROM_DIR, ~/.emu198x/roms/commodore-amiga,
                         or ~/.emu198x/roms/amiga, holding a MAME set zip,
                         TOSEC files, or kick13.rom, kick204.rom and so on
    --kickstart PATH     explicit ROM path (Kickstart on A500, bootstrap on A1000)
    --model MODEL        a1000 | a500 | a500-gvp-a530 | a500-a501 | a500-plus
                         | a500-maxed | a600 | a1200 | a2000 [default: a500]
                         Unsuffixed ids select PAL; append -ntsc for NTSC.
    --cpu CPU            68000 | 68010: the processor in the 68000 socket
                         [default: the model's own]. A 68010 fits the
                         a1000, a500, a500-a501, a500-maxed and a2000.
    --chip-ram SIZE      chip RAM, such as 512K or 2M [default: the model's own]
                         a1000: 256K, 512K. a500-maxed, a2000: 512K, 1M.
                         a500-plus, a600, a1200: 1M, 2M. Other a500s: 512K.
    --slow-ram SIZE      RAM at $C00000 [default: the model's own]
                         a500s: 0, 512K, 1M, 1536K. a2000: 0, or 512K with
                         --chip-ram 512K. The other models take none.
    --fast-ram SIZE      fast RAM on one expansion board: 0, or 64K to 8M in
                         powers of two, on every model [default: the model's
                         own]. a500-gvp-a530: 1M, 2M, 4M or 8M, on the A530.
                         An a2000 takes a list, such as 2M,512K: up to five
                         boards, fitted in that order, of 8M in all.
                         An a1200 runs it at 16 bits, slower than a CPU-slot card.
    --disk PATH          insert one ADF image into DF0:. It may be packed
                         as a DMS archive (.dms), with gzip (.adz or
                         .adf.gz) or in a zip.
                         Extended ADFs, which hold raw tracks, open too;
                         they are always write-protected.
    --disk1 PATH         insert an ADF into DF1:, fitting that drive
    --disk2 PATH         insert an ADF into DF2:, fitting that drive
    --disk3 PATH         insert an ADF into DF3:, fitting that drive
    --disk-writable      let the machine write to its disks, in memory: some
                         games will not start from a write-protected disk.
                         The files are never changed [default: protected]
    --hdf PATH           fit an IDE hard disk to an A600 or A1200: a raw image
                         of a whole drive, up to 4 GiB, with a Rigid Disk
                         Block. An A600 needs Kickstart 2.05 revision 37.300
                         or 37.350, or 3.1: its first ROM, 37.299, has no
                         hard disk driver.
    --hdf-writable       let the machine write to the hard disk, in memory: the
                         file is never changed. A saved state holds the whole
                         disk, so it is as large as the image.
    --memory-card PATH   plug a battery-backed RAM card into the PCMCIA slot of
                         an A600 or A1200. The file holds its contents and sets
                         its size: 64K to 4M, in powers of two. Kickstart 3.1
                         ignores the card with more than 4M of --fast-ram.
    --memory-card-writable
                         turn the card's write protection off. The machine
                         writes to it in memory; the file is never changed, and
                         a saved state keeps what was written.
    --compact-flash PATH plug a CompactFlash card into the PCMCIA slot of an A600
                         or A1200: a raw image of a whole card, up to 4 GiB. No
                         Kickstart has a driver for one, so the Amiga must load
                         compactflash.device or another from disk.
    --compact-flash-writable
                         let the machine write to the card, in memory: the file
                         is never changed. A saved state holds the whole card,
                         so it is as large as the image.
    --drives N           fit N drives, DF0 included, even if empty (1-4)
    --drive-sounds       mix mechanical floppy sounds into playback and captures
    --parallel-joysticks fit the four-player adapter: joysticks 3 and 4 in the
                         parallel port, for games that support it
    --printer-output FILE
                         plug in a printer and save every byte the Amiga sends
                         it to FILE, which must not exist yet. The bytes are
                         as sent, with the codes of the printer chosen in the
                         Amiga's Preferences. Not with --parallel-joysticks.
    --printer-pages FILE.png
                         plug in an Epson FX-80 with a colour ribbon, and save
                         each page it prints as a picture: FILE.png, FILE-2.png
                         and so on, never replacing a file. Choose EpsonX in the
                         Amiga's Preferences, or Epson on Workbench 1.2. Works
                         with --printer-output too, but not with
                         --parallel-joysticks.
    --empty-ports        plug nothing into the two controller ports, so their
                         button lines float
    --wait-for-boot N    run up to N frames until boot.detected is true (headless)
    --print-query PATH   resolve one query path after running (repeatable, headless)";
    const CONTROLS: &'static str = "    Close window    quit (or use the platform Quit shortcut)
    Cmd/Ctrl+Shift+R     hard reset (keeps the inserted disk)
    Cmd/Ctrl+P           pause / resume
    Cmd/Ctrl+S / +L      quick save / load state
    Mouse                port-1 Amiga mouse (JOY0DAT)
    Gamepad              port-2 Amiga joystick (JOY1DAT); a second gamepad is
                         the joystick in port 1, and a third and fourth need
                         --parallel-joysticks
    Page Up              toggle arrow/space joystick mode for port 2
    A-Z, 0-9             Amiga keyboard
    Space, Enter, Tab    Amiga keyboard
    Backspace            Amiga keyboard
    Machine menu         switch model live (A1000 / A500 family / A600 / A1200 / A2000)";

    fn firmware_help() -> String {
        emu198x_shell::firmware_help::<Self::Runtime>()
    }

    fn parse_flag(&mut self, flag: &str, args: &mut Args) -> Result<bool, LaunchError> {
        match flag {
            "--rom-dir" => self.rom_dir = Some(args.path(flag)?),
            "--kickstart" => self.kickstart = Some(args.path(flag)?),
            "--model" => {
                let value = args.value(flag)?;
                self.model = Model::from_variant_id(&value).ok_or_else(|| {
                    LaunchError::Usage(format!(
                        "--model expects one of {}, got {value}",
                        Model::VARIANT_IDS.join(", ")
                    ))
                })?;
            }
            "--cpu" => {
                let value = args.value(flag)?;
                self.cpu = Some(match value.as_str() {
                    "68000" => CpuModel::M68000,
                    "68010" => CpuModel::M68010,
                    _ => {
                        return Err(LaunchError::Usage(format!(
                            "--cpu expects 68000 or 68010, got {value}"
                        )));
                    }
                });
            }
            "--chip-ram" => self.chip_ram = Some(ram_size(flag, &args.value(flag)?)?),
            "--slow-ram" => self.slow_ram = Some(ram_size(flag, &args.value(flag)?)?),
            "--fast-ram" => {
                self.fast_ram = Some(
                    args.value(flag)?
                        .split(',')
                        .map(|size| ram_size(flag, size))
                        .collect::<Result<_, _>>()?,
                );
            }
            "--disk" => self.disk = Some(args.path(flag)?),
            "--disk-writable" => self.disk_writable = true,
            "--hdf" => self.hdf = Some(args.path(flag)?),
            "--hdf-writable" => self.hdf_writable = true,
            "--memory-card" => self.memory_card = Some(args.path(flag)?),
            "--memory-card-writable" => self.memory_card_writable = true,
            "--compact-flash" => self.compact_flash = Some(args.path(flag)?),
            "--compact-flash-writable" => self.compact_flash_writable = true,
            "--disk1" => self.external_disks[0] = Some(args.path(flag)?),
            "--disk2" => self.external_disks[1] = Some(args.path(flag)?),
            "--disk3" => self.external_disks[2] = Some(args.path(flag)?),
            "--drive-sounds" => self.drive_sounds = true,
            "--parallel-joysticks" => self.parallel_joysticks = true,
            "--printer-output" => self.printer_output = Some(args.path(flag)?),
            "--printer-pages" => self.printer_pages = Some(args.path(flag)?),
            "--empty-ports" => self.empty_ports = true,
            "--drives" => {
                let count: usize = args.parse(flag, "a drive count from 1 to 4")?;
                if !(1..=MAX_FLOPPY_DRIVES).contains(&count) {
                    return Err(LaunchError::Usage(format!(
                        "--drives expects 1 to {MAX_FLOPPY_DRIVES}, got {count}"
                    )));
                }
                self.drives = Some(count);
            }
            "--wait-for-boot" => {
                self.wait_for_boot = Some(args.parse(flag, "a non-negative integer")?);
            }
            "--print-query" => self.print_queries.push(args.value(flag)?),
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Initial frame budget follows the selected preset's region.
    fn frame_ticks(&self) -> u64 {
        self.model.frame_ticks()
    }

    fn query_provider(&self) -> AmigaSessionQueryProvider {
        AmigaSessionQueryProvider
    }

    /// The runtime for the window: resolve the model's Kickstart, build the
    /// chipset variant, fit the drives `--drives` asks for and insert the
    /// ADFs `--disk` to `--disk3` name. Script mode boots for itself in
    /// `script.rs` so its media load is part of the session it reports on.
    fn build_runtime(&self) -> Result<AmigaRuntimeKind, LaunchError> {
        let config = self.config()?;
        let mut runtime = build_variant_with::<AmigaRuntimeKind>(
            self.model,
            &self.firmware_overrides(),
            |firmware| AmigaRuntimeKind::from_firmware_with_config(config, firmware),
        )
        .map_err(|err| err.to_string())?;
        self.load_disks(&mut runtime)?;
        Ok(runtime)
    }

    /// The MCP session boots the chosen model from its raw ROM file, fits
    /// the drives `--drives` asks for and loads the disks `--disk` to
    /// `--disk3` name; the `insert_media` / `set_machine` tools change them
    /// at runtime.
    fn build_mcp_runtime(&self) -> Result<AmigaRuntimeKind, LaunchError> {
        let firmware = read_firmware::<AmigaRuntimeKind>(self.model, &self.firmware_overrides())
            .map_err(|err| LaunchError::Run(format!("Kickstart ROM not found: {err}")))?;
        let (_, rom_bytes) = firmware
            .into_iter()
            .next()
            .ok_or_else(|| LaunchError::Run("the model boots no ROM".to_owned()))?;
        let mut runtime = AmigaRuntimeKind::with_config(self.config()?, rom_bytes)
            .map_err(|err| err.to_string())?;
        self.load_disks(&mut runtime)?;
        Ok(runtime)
    }

    /// [`build_mcp_runtime`](Self::build_mcp_runtime) has already loaded
    /// every disk flag, `--disk1` to `--disk3` included, which the
    /// launcher's generic `--disk` discovery does not know.
    fn mcp_startup_media(
        &self,
        _slots: &[emu198x_shell::MediaSlot],
        _raw_args: &[String],
    ) -> Result<Vec<(String, MediaKind, Vec<u8>)>, LaunchError> {
        Ok(Vec::new())
    }

    /// The Amiga's report is built by `script::run`, which
    /// [`run_script`](Self::run_script) calls; the shared loop and this hook
    /// never run for this machine.
    fn report(&self, _runtime: &AmigaRuntimeKind, _report: &mut Map<String, Value>) {}

    fn run_script(&self, common: &CommonCli, _raw_args: &[String]) -> Result<(), LaunchError> {
        crate::script::run(self, common)
    }

    fn register_mcp_tools(
        &self,
        registry: &mut ToolRegistry<HeadlessSession<AmigaRuntimeKind, AmigaSessionQueryProvider>>,
        session: &HeadlessSession<AmigaRuntimeKind, AmigaSessionQueryProvider>,
    ) {
        // The shared surface as the machine declares it (debug verbs via
        // DebugTarget, memory watch via WatchTarget, keyboard; no AY tier,
        // the Amiga has Paula), then the bespoke chip/exec/copper tools. The
        // richer Amiga overrides win on name collisions (last write).
        register_tools_for(registry, session);
        register_amiga_tools(registry);
    }
}

/// Read a whole file, unless it is over `most` bytes. Reading it takes that much
/// memory, so the size is asked first.
fn read_up_to(path: &Path, most: u64, too_large: &'static str) -> std::io::Result<Vec<u8>> {
    if std::fs::metadata(path)?.len() > most {
        return Err(std::io::Error::other(too_large));
    }
    std::fs::read(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu198x_shell::launch::{Mode, Parsed, parse};

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    fn parsed(list: &[&str]) -> (Amiga, CommonCli, Mode) {
        match parse::<Amiga>(&args(list)).expect("parses") {
            Parsed::Run { app, common, mode } => (app, common, mode),
            Parsed::Help => panic!("expected a run"),
        }
    }

    #[test]
    fn a_hard_disk_over_4_gib_is_refused_before_it_is_read() {
        let path = std::env::temp_dir().join(format!("emu198x-hdf-{}", std::process::id()));
        let file = std::fs::File::create(&path).expect("create the disk");
        // Sparse, so it takes no room.
        file.set_len(MAX_HDF_BYTES + 512).expect("size the disk");
        let (app, _, _) = parsed(&[
            "--model",
            "a600",
            "--hdf",
            path.to_str().expect("a plain path"),
        ]);
        let mut runtime = AmigaRuntimeKind::blank(app.model);
        let refused = app.load_hdf(&mut runtime);
        std::fs::remove_file(&path).expect("remove the disk");
        let error = refused.expect_err("too large").to_string();
        assert!(error.contains("larger than 4 GiB"), "{error}");
    }

    #[test]
    fn a_printer_needs_a_new_file_and_the_port_to_itself() {
        let path = std::env::temp_dir().join(format!("emu198x-printer-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let name = path.to_str().expect("a plain path");
        let (app, _, _) = parsed(&["--printer-output", name]);
        let mut runtime = AmigaRuntimeKind::blank(app.model);
        app.load_printer(&mut runtime).expect("a new file");
        assert!(runtime.disconnect_printer().is_some());

        std::fs::write(&path, "a letter").expect("write the file");
        let error = app.load_printer(&mut runtime).err().expect("it exists");
        assert!(error.to_string().contains(name), "{error}");
        let kept = std::fs::read(&path).expect("read the file");
        std::fs::remove_file(&path).expect("remove the file");
        assert_eq!(kept, b"a letter");

        for flag in ["--printer-output", "--printer-pages"] {
            let (app, _, _) = parsed(&[flag, name, "--parallel-joysticks"]);
            let error = app.load_printer(&mut runtime).err().expect("one port");
            assert!(error.to_string().contains(flag), "{error}");
            assert!(!path.exists(), "refused before the file is made");
            assert!(runtime.disconnect_printer().is_none());
        }
    }

    #[test]
    fn a_memory_card_plugs_in_and_its_file_stays_as_it_was() {
        let path = std::env::temp_dir().join(format!("emu198x-card-{}", std::process::id()));
        let contents = vec![0x5A; 64 * 1024];
        std::fs::write(&path, &contents).expect("write the card");
        let name = path.to_str().expect("a plain path");
        let (app, _, _) = parsed(&[
            "--model",
            "a600",
            "--memory-card",
            name,
            "--memory-card-writable",
        ]);
        let mut runtime = AmigaRuntimeKind::blank(app.model);
        app.load_pcmcia_card(&mut runtime).expect("plug it in");
        let AmigaRuntimeKind::A600Pal(runtime) = &mut runtime else {
            panic!("an A600");
        };
        runtime.machine_mut().poke_word(0x0060_0000, 0x1234);
        assert_eq!(runtime.machine().read_word(0x0060_0000), 0x1234);
        assert!(std::fs::read(&path).expect("read it back") == contents);

        let (app, _, _) = parsed(&["--memory-card", name]);
        let a500 = app.load_pcmcia_card(&mut AmigaRuntimeKind::blank(app.model));
        assert!(a500.is_err(), "an A500 has no slot");
        let (app, _, _) = parsed(&["--model", "a600", "--memory-card-writable"]);
        let no_card = app.load_pcmcia_card(&mut AmigaRuntimeKind::blank(app.model));
        assert!(matches!(no_card, Err(LaunchError::Usage(_))));
        std::fs::remove_file(&path).expect("tidy up");
    }

    #[test]
    fn a_compact_flash_card_plugs_in_and_its_file_stays_as_it_was() {
        let path = std::env::temp_dir().join(format!("emu198x-flash-{}", std::process::id()));
        let contents = vec![0x5A; 1024];
        std::fs::write(&path, &contents).expect("write the card");
        let name = path.to_str().expect("a plain path");
        let a600 = |flags: &[&str]| {
            let (app, _, _) = parsed(&[&["--model", "a600"], flags].concat());
            let mut runtime = AmigaRuntimeKind::blank(app.model);
            let result = app.load_pcmcia_card(&mut runtime);
            (runtime, result)
        };
        for (flags, writable) in [
            (&["--compact-flash", name][..], false),
            (&["--compact-flash", name, "--compact-flash-writable"], true),
        ] {
            let (runtime, result) = a600(flags);
            result.expect("plug it in");
            let AmigaRuntimeKind::A600Pal(runtime) = &runtime else {
                panic!("an A600");
            };
            let card = runtime.machine().compact_flash().expect("in the slot");
            assert!(card.image() == contents);
            assert_eq!(card.is_writable(), writable);
        }
        for flags in [
            &["--compact-flash-writable"][..],
            &["--compact-flash", name, "--memory-card", name],
        ] {
            let (_, result) = a600(flags);
            assert!(matches!(result, Err(LaunchError::Usage(_))), "{flags:?}");
        }
        let (app, _, _) = parsed(&["--compact-flash", name]);
        let a500 = app.load_pcmcia_card(&mut AmigaRuntimeKind::blank(app.model));
        let error = a500.expect_err("no slot").to_string();
        assert!(error.contains("PCMCIA slot"), "{error}");

        // Sparse, so it takes no room.
        let file = std::fs::File::create(&path).expect("empty the card");
        let (_, empty) = a600(&["--compact-flash", name]);
        file.set_len(MAX_COMPACT_FLASH_BYTES + 512)
            .expect("size the card");
        let (_, large) = a600(&["--compact-flash", name]);
        std::fs::remove_file(&path).expect("tidy up");
        let error = empty.expect_err("no sectors").to_string();
        assert!(error.contains("512-byte sectors"), "{error}");
        let error = large.expect_err("too large").to_string();
        assert!(error.contains("larger than 4 GiB"), "{error}");
    }

    #[test]
    fn flags_cover_kickstart_disk_and_capture() {
        let (app, common, mode) = parsed(&[
            "--model",
            "a500-a501",
            "--kickstart",
            "kick13.rom",
            "--disk",
            "workbench.adf",
            "--frames",
            "12",
            "--screenshot",
            "frame.png",
            "--audio-capture",
            "audio.wav",
        ]);

        assert_eq!(
            app,
            Amiga {
                model: Model::A500OcsPalA501,
                kickstart: Some(PathBuf::from("kick13.rom")),
                disk: Some(PathBuf::from("workbench.adf")),
                ..Amiga::default()
            }
        );
        assert_eq!(common.frames, 12);
        assert_eq!(common.screenshot, Some(PathBuf::from("frame.png")));
        assert_eq!(common.audio_capture, Some(PathBuf::from("audio.wav")));
        assert_eq!(mode, Mode::Script);
    }

    #[test]
    fn disks_are_write_protected_unless_asked() {
        let (app, _, _) = parsed(&["--disk", "game.adf"]);
        assert!(!app.disk_writable);
        let (app, _, _) = parsed(&["--disk", "game.adf", "--disk-writable"]);
        assert!(app.disk_writable);
    }

    #[test]
    fn cpu_flag_puts_a_68010_in_the_models_socket() {
        let (app, _, _) = parsed(&["--model", "a2000", "--cpu", "68010"]);
        assert_eq!(app.cpu, Some(CpuModel::M68010));
        assert_eq!(app.config().expect("fits").cpu().model(), CpuModel::M68010);
        assert_eq!(
            app.config().expect("fits").cpu().clock_hz(),
            Model::A2000OcsPal.config().cpu().clock_hz()
        );

        let (app, _, _) = parsed(&["--model", "a2000"]);
        assert_eq!(app.config().expect("fits"), Model::A2000OcsPal.config());

        let err = parse::<Amiga>(&args(&["--cpu", "68020"])).expect_err("rejects");
        assert!(err.to_string().contains("--cpu expects 68000 or 68010"));
    }

    #[test]
    fn ram_flags_fit_memory_in_the_model() {
        let (app, _, mode) = parsed(&["--model", "a1200", "--fast-ram", "8M"]);
        let ram = app.config().expect("fits").ram();
        assert_eq!((ram.chip_kb, ram.slow_kb, ram.fast_kb), (2048, 0, 8192));
        assert_eq!(mode, Mode::Ui);

        let (app, _, _) = parsed(&["--chip-ram", "512k", "--slow-ram", "1m", "--fast-ram", "0"]);
        let ram = app.config().expect("fits").ram();
        assert_eq!((ram.chip_kb, ram.slow_kb, ram.fast_kb), (512, 1024, 0));
    }

    #[test]
    fn a_list_of_fast_ram_sizes_fits_several_boards_in_an_a2000() {
        let (app, _, _) = parsed(&["--fast-ram", "2M,512K", "--model", "a2000"]);
        let config = app.config().expect("fits");
        assert_eq!(config.fast_boards_kb(), [2048, 512]);
        assert_eq!(config.ram().fast_kb, 2560);

        let (app, _, _) = parsed(&["--fast-ram", "2M,512K"]);
        let err = app.config().expect_err("an A500 takes one");
        assert!(matches!(err, LaunchError::Usage(ref text) if text.contains("only the A2000")));

        for list in ["2M,", ",2M", "2M,,2M", "2M 512K"] {
            let err = parse::<Amiga>(&args(&["--fast-ram", list])).expect_err("rejects");
            assert!(
                err.to_string().contains("--fast-ram expects a size"),
                "{list}"
            );
        }
    }

    #[test]
    fn a_ram_size_the_model_cannot_hold_is_a_usage_error() {
        let (app, _, _) = parsed(&["--model", "a600", "--slow-ram", "512K"]);
        let err = app.config().expect_err("refuses");
        assert!(matches!(err, LaunchError::Usage(ref text) if text.contains("no slow RAM")));

        for size in ["8", "K", "-1M", "8G", "", "9999999M", "8é"] {
            let err = parse::<Amiga>(&args(&["--fast-ram", size])).expect_err("rejects");
            assert!(
                err.to_string().contains("--fast-ram expects a size"),
                "{size}"
            );
        }
    }

    #[test]
    fn flags_cover_the_window_and_default_to_the_a500() {
        let (app, common, mode) = parsed(&["--disk", "workbench13.adf", "--scale", "2"]);
        assert_eq!(app.model, Model::A500OcsPal);
        assert!(app.rom_dir.is_none());
        assert!(app.kickstart.is_none());
        assert_eq!(app.disk, Some(PathBuf::from("workbench13.adf")));
        assert_eq!(common.scale, Some(2));
        assert_eq!(mode, Mode::Ui);
    }

    #[test]
    fn flags_cover_the_headless_boot_wait_and_queries() {
        let (app, _, _) = parsed(&[
            "--wait-for-boot",
            "300",
            "--print-query",
            "boot.detected",
            "--print-query",
            "disk.inserted",
            "--rom-dir",
            "roms",
        ]);
        assert_eq!(app.wait_for_boot, Some(300));
        assert_eq!(app.print_queries, ["boot.detected", "disk.inserted"]);
        assert_eq!(app.rom_dir, Some(PathBuf::from("roms")));
    }

    #[test]
    fn every_preset_launches_with_its_regional_frame_budget() {
        use emu198x_shell::FamilyRuntime;
        for model in Model::VARIANTS {
            let (app, _, _) = parsed(&["--model", model.variant_id()]);
            assert_eq!(app.model, model);
            assert_eq!(
                app.frame_ticks(),
                AmigaRuntimeKind::blank(model).native_frame_ticks()
            );
        }
    }

    #[test]
    fn model_flag_covers_the_full_family() {
        let (app, _, _) = parsed(&["--model", "a1200"]);
        assert_eq!(app.model, Model::A1200AgaPal);
        let (app, _, _) = parsed(&["--model", "a500-maxed"]);
        assert_eq!(app.model, Model::A500OcsPalMaxed);
        let (app, _, _) = parsed(&["--model", "a1000"]);
        assert_eq!(app.model, Model::A1000OcsPal);
    }

    #[test]
    fn headless_only_flags_route_to_script_mode() {
        for flags in [
            &["--wait-for-boot", "300"][..],
            &["--disk", "wb.adf", "--print-query", "disk.inserted"],
        ] {
            let (.., mode) = parsed(flags);
            assert_eq!(mode, Mode::Script, "{flags:?} should be script");
        }
        // --disk and the firmware flags are shared with the window.
        let (.., mode) = parsed(&["--model", "a500-a501", "--disk", "wb.adf"]);
        assert_eq!(mode, Mode::Ui);
    }

    #[test]
    fn drive_sounds_are_opt_in_for_window_and_headless_runs() {
        for args in [&[][..], &["--headless"][..]] {
            let (quiet, _, _) = parsed(args);
            assert!(!quiet.drive_sounds);

            let mut args = args.to_vec();
            args.push("--drive-sounds");
            let (audible, _, _) = parsed(&args);
            assert!(audible.drive_sounds);
        }
    }

    #[test]
    fn the_four_player_adapter_is_opt_in() {
        assert!(!parsed(&[]).0.parallel_joysticks);
        assert!(parsed(&["--parallel-joysticks"]).0.parallel_joysticks);
        assert!(!parsed(&[]).0.empty_ports);
        assert!(parsed(&["--empty-ports"]).0.empty_ports);
    }

    #[test]
    fn flags_fit_external_drives() {
        let (app, _, mode) = parsed(&[
            "--disk", "one.adf", "--disk1", "two.adf", "--disk3", "four.adf", "--drives", "3",
        ]);
        assert_eq!(app.disk, Some(PathBuf::from("one.adf")));
        assert_eq!(
            app.external_disks,
            [
                Some(PathBuf::from("two.adf")),
                None,
                Some(PathBuf::from("four.adf"))
            ]
        );
        assert_eq!(app.drives, Some(3));
        assert_eq!(mode, Mode::Ui);
    }

    #[test]
    fn a_drive_count_outside_one_to_four_is_a_usage_error() {
        for count in ["0", "5"] {
            let err = parse::<Amiga>(&args(&["--drives", count])).expect_err("rejects");
            assert!(matches!(err, LaunchError::Usage(ref message) if message.contains("1 to 4")));
        }
    }

    #[test]
    fn a_bad_model_is_a_usage_error() {
        let err = parse::<Amiga>(&args(&["--model", "a4000"])).expect_err("rejects");
        assert!(matches!(err, LaunchError::Usage(ref message) if message.contains("a4000")));
    }
}
