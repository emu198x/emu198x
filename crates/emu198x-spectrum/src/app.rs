//! The Spectrum as a [`MachineApp`]: its flags, runtime, and report fields.
//!
//! The shared launcher owns mode detection, the common flags, `--help`,
//! and the exit codes. Script mode and MCP mode keep their own bodies —
//! `script::runner` intercepts the family's steps before the shell
//! executor sees them and picks the boot variant from the script's first
//! portable snapshot, and `mcp` boots the requested variant eagerly and
//! registers the Spectrum tool set — so [`MachineApp::run_script`] and
//! [`MachineApp::run_mcp`] are overridden to call them.

use std::path::{Path, PathBuf};

use emu198x_common_sinclair_zx_spectrum::snapshot::Snapshot;
use emu198x_runtime_sinclair_zx_spectrum::{
    DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES, DEFAULT_TAPE_AUTOLOAD_SLOT, Model, ROM_CARTRIDGE_SLOT,
    SD_CARD_SLOT, SpectrumLiveAccess, SpectrumRuntimeKind, SpectrumSessionQueryProvider,
    autoload_basic_tape,
};
use emu198x_shell::launch::{Args, CommonCli, LaunchError, MachineApp};
use emu198x_shell::mcp::ToolRegistry;
use emu198x_shell::{
    AssetLoadError, ControlCommand, FirmwareOverrides, HeadlessSession, MachineCore, MachineError,
    MediaImage, MediaKind, MediaSet, MediaTransportAction, MediaTransportCommand, NativeAudioError,
    QueryError, build_variant, read_media_asset,
};
use serde_json::{Map, Value};
use thiserror::Error;

use crate::mcp::tools::SpectrumSession;
use crate::portable_snapshot::{is_portable_snapshot_path, parse_portable_snapshot_at};
use crate::printer;
use crate::script::runner::{ScriptInputs, resolve_boot_model, run_script};

const DEFAULT_TAPE_SLOT: &str = "tape-1";
pub(crate) const DEFAULT_DISK_SLOT: &str = "disk-a";

/// Whether `model` has the Beta 128 disk interface, whose disks can be written
/// in memory and exported.
pub(crate) fn has_beta_disk(model: Model) -> bool {
    matches!(model, Model::Pentagon128 | Model::ScorpionZS256)
}

/// The Interface 1's Microdrive slots, in drive order.
const MICRODRIVE_SLOTS: [&str; 8] = [
    "microdrive-1",
    "microdrive-2",
    "microdrive-3",
    "microdrive-4",
    "microdrive-5",
    "microdrive-6",
    "microdrive-7",
    "microdrive-8",
];

/// Error type used by the script runner, the MCP server, and the
/// portable-snapshot helpers. The launcher turns one into its run-time
/// failure (exit 1) through `Display`.
#[derive(Debug, Error)]
pub enum AppError {
    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Asset(#[from] AssetLoadError),

    #[error(transparent)]
    Machine(#[from] MachineError),

    #[error(transparent)]
    Query(#[from] QueryError),

    #[error(transparent)]
    Session(#[from] emu198x_shell::SessionError),

    #[error(transparent)]
    SpectrumAutoload(#[from] emu198x_runtime_sinclair_zx_spectrum::SpectrumAutoloadError),

    /// `NativeAudioError` lives in `emu198x-shell` (which always
    /// pulls cpal), so this arm is available regardless of the `ui`
    /// feature. The error itself is only constructed by the UI mode.
    #[error(transparent)]
    Audio(#[from] NativeAudioError),

    // `path` also carries a `FirmwareError`'s message on the boot paths
    // that flatten one into here, so the wording has to fit both a bare
    // path and a sentence. It used to say "no ROM supplied", which became
    // wrong the moment `--rom` could supply one (#842).
    #[error("Spectrum ROM unavailable: {path}")]
    MissingRom { path: String },

    /// The machine hosts no ULAplus.
    #[error("--ulaplus: {reason}")]
    Ulaplus {
        /// Why the machine refused it.
        reason: String,
    },

    /// The machine hosts no ZX Printer.
    #[error("--zx-printer: {reason}")]
    ZxPrinter {
        /// Why the machine refused it.
        reason: String,
    },

    /// The printout wasn't kept.
    #[error("{reason}")]
    Printout {
        /// Why, starting with the flag.
        reason: String,
    },

    /// The machine refused the ROM cartridge.
    #[error("--cartridge {}: {reason}", path.display())]
    Cartridge {
        /// The image that was given.
        path: PathBuf,
        /// Why the machine refused it.
        reason: String,
    },

    #[error("tape transport requested without tape media")]
    MissingTape,

    /// `--machine` named an unknown variant, or one contradicted by the
    /// script's first portable snapshot.
    #[error("--machine: {reason}")]
    InvalidMachine {
        /// Why the requested variant was refused.
        reason: String,
    },

    #[error("--autoload-tape conflicts with --play-tape")]
    ConflictingTapeWorkflow,

    /// One script step is recognised by the shell vocabulary but not
    /// handled by this binary. `set_machine` was the last such step;
    /// it has been supported since #456 and now routes through
    /// `HeadlessSession::swap_machine`.
    #[error("script step `{step}` is unsupported: {reason}")]
    ScriptUnsupported {
        /// The step's serde tag (e.g. `"set_machine"`).
        step: &'static str,
        /// Human-readable reason for the binary's refusal.
        reason: String,
    },

    /// One script step's arguments were rejected by the active machine
    /// (e.g. a zero-length watch range, or an out-of-range address).
    #[error("script step `{step}` rejected: {reason}")]
    ScriptStepRejected {
        /// The step's serde tag (e.g. `"watch_memory_start"`).
        step: &'static str,
        /// Why the machine rejected the request.
        reason: String,
    },
}

impl From<AppError> for LaunchError {
    fn from(err: AppError) -> Self {
        Self::Run(err.to_string())
    }
}

/// The machine configuration the flags build up.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Spectrum {
    /// Raw `--rom` values, resolved against the boot variant's bundle
    /// once that variant is known, because `ID=PATH` is checked against
    /// it and a bare `PATH` only means anything on a single-ROM variant.
    /// Empty resolves the whole bundle under `~/.emu198x/roms`.
    pub rom: Vec<String>,
    /// `--machine ID`: the variant to boot, as a family variant id.
    /// `None` keeps the default 48K boot policy. Not validated at parse
    /// time — the boot path resolves it against `Model::from_variant_id`
    /// so the error carries the catalogue's list of accepted ids.
    pub machine: Option<String>,
    /// Tape media to load into `tape-1` before anything runs. A bare
    /// positional argument is the tape too, the UI's original spelling.
    pub tape: Option<PathBuf>,
    /// Portable snapshot to start from, in place of a power-on boot. A bare
    /// `.sna`, `.z80` or `.szx` argument is one too.
    pub snapshot: Option<PathBuf>,
    /// Floppy to mount in drive A at startup. The window lets a Pentagon or a
    /// Scorpion write to it in memory; the file is never changed.
    pub disk: Option<PathBuf>,
    /// Start tape transport on `tape-1` immediately.
    pub play_tape: bool,
    /// Run the BASIC autoload sequence on `tape-1` once boot is detected.
    pub autoload_tape: bool,
    /// `--turbo-tape`: open the window with the tape fast-forwarding. The
    /// real load runs, without waiting between frames.
    pub turbo_tape: bool,
    /// `--kempston-mouse`: capture the host mouse as a Kempston mouse on
    /// the machines that host one (16K, 48K, +, 128K, +2).
    pub kempston_mouse: bool,
    /// `--multiface PATH`: the 8 KB Multiface ROM to plug in. A Multiface
    /// 128 on the 48K- and 128K-class variants, a Multiface 3 on the
    /// +2A, +2B and +3. The ROM is Romantic Robot's, so it is never
    /// bundled.
    pub multiface: Option<PathBuf>,
    /// `--interface1 PATH`: the 8 KB Interface 1 ROM to plug in. The ROM
    /// is Sinclair's, so it is never bundled.
    pub interface1: Option<PathBuf>,
    /// `--microdrive PATH`, repeatable: `.mdr` cartridges for Microdrives
    /// 1 to 8, in order. Needs `--interface1`.
    pub microdrives: Vec<PathBuf>,
    /// `--cartridge PATH`: a 16 KB ROM cartridge for the Interface 2.
    pub cartridge: Option<PathBuf>,
    /// `--divmmc PATH`: the 8 KB DivMMC EEPROM image, such as esxDOS, to
    /// plug in. It is never bundled.
    pub divmmc: Option<PathBuf>,
    /// `--sd-card PATH`: an SD card image for the DivMMC. Needs
    /// `--divmmc`.
    pub sd_card: Option<PathBuf>,
    /// `--ulaplus`: fit a ULAplus, on the machines that host one (16K, 48K,
    /// +, 128K, +2).
    pub ulaplus: bool,
    /// `--zx-printer`: fit a ZX Printer, on the same machines.
    pub zx_printer: bool,
    /// `--printer-output FILE.png`: fit a ZX Printer, and write what it has
    /// printed here at the end.
    pub printer_output: Option<PathBuf>,
}

impl Spectrum {
    /// Whether the flags ask for a ZX Printer. Somewhere to put a printout
    /// asks for one too.
    fn fits_zx_printer(&self) -> bool {
        self.zx_printer || self.printer_output.is_some()
    }

    /// Where the printouts go, if `--printer-output` says.
    ///
    /// # Errors
    ///
    /// When the file can't be one.
    pub(crate) fn printer_output(&self) -> Result<Option<printer::Output>, LaunchError> {
        self.printer_output
            .as_deref()
            .map(printer::Output::new)
            .transpose()
            .map_err(LaunchError::Usage)
    }

    /// The variant to boot, and the snapshot to put in it. `--machine` picks
    /// the variant, then the snapshot, else 48K.
    ///
    /// # Errors
    ///
    /// A usage error naming the accepted identifiers when the id is not
    /// a variant, and an error when the snapshot cannot be read or is of
    /// another machine.
    pub(crate) fn boot(&self) -> Result<(Model, Option<Snapshot>), LaunchError> {
        if self.snapshot.is_some() && self.autoload_tape {
            return Err(LaunchError::Usage(
                "--snapshot and --autoload-tape are mutually exclusive".to_owned(),
            ));
        }
        let snapshot = match &self.snapshot {
            Some(path) => Some(
                parse_portable_snapshot_at(path)
                    .map_err(|e| format!("--snapshot {}: {e}", path.display()))?,
            ),
            None => None,
        };
        let model = resolve_boot_model(
            self.machine.as_deref(),
            snapshot.as_ref().map(|snapshot| snapshot.model),
        )
        .map_err(|e| LaunchError::Usage(e.to_string()))?;
        Ok((model, snapshot))
    }
}

/// The `--rom` values as firmware pins against `model`'s bundle.
///
/// # Errors
///
/// The resolver's message for a bare path on a multi-ROM variant or a
/// malformed spec.
pub(crate) fn firmware_overrides(
    specs: &[String],
    model: Model,
) -> Result<FirmwareOverrides, String> {
    let sources = model.firmware_sources();
    let mut overrides = FirmwareOverrides::none();
    for spec in specs {
        overrides
            .add_spec(spec, model.variant_id(), &sources)
            .map_err(|err| err.to_string())?;
    }
    Ok(overrides)
}

/// Puts the 16 KB image at `path` in the Interface 2's socket, which starts
/// the machine again.
///
/// # Errors
///
/// When the file cannot be read, or the machine refuses it.
pub(crate) fn insert_rom_cartridge(
    runtime: &mut SpectrumRuntimeKind,
    path: &Path,
) -> Result<(), AppError> {
    let cartridge = read_media_asset(path, MediaKind::Cartridge)?;
    let mut media = MediaSet::new();
    media.push(MediaImage::new(
        ROM_CARTRIDGE_SLOT,
        MediaKind::Cartridge,
        &cartridge.bytes,
    ));
    runtime
        .load_media(&media)
        .map_err(|error| AppError::Cartridge {
            path: path.to_owned(),
            reason: error.to_string(),
        })
}

/// Fits a ULAplus, for `--ulaplus`.
///
/// # Errors
///
/// When the machine hosts none.
pub(crate) fn attach_ulaplus(runtime: &mut SpectrumRuntimeKind) -> Result<(), AppError> {
    runtime
        .attach_ulaplus()
        .map_err(|reason| AppError::Ulaplus { reason })
}

impl MachineApp for Spectrum {
    type Runtime = SpectrumRuntimeKind;
    type Query = SpectrumSessionQueryProvider;

    const BIN_NAME: &'static str = "emu198x-spectrum";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");
    const MACHINE_OPTIONS: &'static str =
        "    --rom PATH      ROM image or zip, for a single-ROM variant
    --rom ID=PATH   one entry of a multi-ROM variant's bundle; repeatable,
                    the rest still resolve under ~/.emu198x/roms. An ID
                    the variant does not have is an error, not a silent
                    fallback.
                    48K family:  sinclair-zx-spectrum-48k-rom
                    128K:        sinclair-zx-spectrum-128k-rom-{0,1}
                    +2:          sinclair-zx-spectrum-plus2-rom-{0,1}
                    +2A/+3:      sinclair-zx-spectrum-plus3-rom-{0..3}
                    Pentagon TR-DOS: pentagon-trdos-rom (optional 16 KiB overlay)
    --machine ID    boot this profile (default: spectrum_issue3_48k).
                    One of:
                    spectrum_issue1_16k, spectrum_48k_issue1, spectrum_issue2_16k,
                    spectrum_48k_issue2, spectrum_issue3_16k, spectrum_issue3_48k,
                    spectrum_issue3b_16k, spectrum_issue3b_48k, spectrum_issue4a_16k,
                    spectrum_issue4a_48k, spectrum_issue4b_16k, spectrum_issue4b_48k,
                    spectrum_issue5_6c001e6_16k, spectrum_issue5_6c001e6_48k,
                    spectrum_issue5_6c001e7_16k, spectrum_issue5_6c001e7_48k,
                    spectrum_issue6a_16k, spectrum_issue6a_48k, spectrum_128k,
                    spectrum_plus2, spectrum_plus2a, spectrum_plus2b, spectrum_plus3,
                    pentagon_128, scorpion_zs256, timex_tc2048, timex_tc2068,
                    timex_ts2068
                    Use a mid-script { \"action\": \"set_machine\" }
                    step to change profile during a run.
    --tape PATH     TAP/TZX/PZX/CSW image or zip containing one tape candidate,
                    loaded into slot tape-1 (a bare PATH argument means
                    the same)
    --snapshot PATH start from a .sna, .z80 or .szx snapshot, or a zip holding
                    one, instead of booting. Picks the machine unless
                    --machine is given (a bare PATH with one of those
                    three extensions means the same)
    --disk PATH     put a floppy in drive A on a disk-capable profile, read-only
                    Pentagon and Scorpion accept TRD and SCL images, and in
                    the window can write to them. The file is never changed:
                    File menu > Export saves the disk as a new TRD
    --play-tape     start tape transport on tape-1 immediately
    --autoload-tape wait for boot, type LOAD \"\", and start tape-1
    --turbo-tape    in the window, run without waiting while a tape plays;
                    Cmd/Ctrl+Shift+F turns it off. Headless always does
    --kempston-mouse  capture the host mouse as a Kempston mouse
                    (all classic PCB/RAM profiles, 128K and +2)
    --multiface PATH
                    plug in a Multiface with this 8 KB ROM image: a
                    Multiface 128, or a Multiface 3 on the +2A/+2B/+3.
                    F5 is its red button
    --interface1 PATH
                    plug in an Interface 1 with this 8 KB ROM image, on
                    classic PCB/RAM profiles and the 128K/+2
    --microdrive PATH
                    an .mdr cartridge for the next Microdrive, 1 to 8;
                    repeatable, needs --interface1
    --cartridge PATH
                    start with this 16 KB Interface 2 ROM cartridge, on
                    classic PCB/RAM profiles and the 128K/+2. Not with
                    --multiface or --divmmc
    --divmmc PATH   plug in a DivMMC with this 8 KB EEPROM image (esxDOS)
    --sd-card PATH  a raw SD card image, a whole number of 512 KB, for the
                    DivMMC; needs --divmmc
    --ulaplus       fit a ULAplus, which gives programs written for it 64
                    colours of their choice, on classic PCB/RAM profiles
                    and the 128K/+2. Works headless and with --mcp too
    --zx-printer    plug in a ZX Printer, for LPRINT, LLIST and COPY, on
                    the same machines; the 128K and +2 print to it only
                    from 48 BASIC. Works headless and with --mcp too
    --printer-output FILE.png
                    plug in a ZX Printer, and save what it prints to this
                    new file at the end";
    const CONTROLS: &'static str = "    Close window    quit (or use the platform Quit shortcut)
    Cmd/Ctrl+T         start / stop tape
    Cmd/Ctrl+Shift+F   toggle fast-load (turbo)
    Cmd/Ctrl+Shift+E  export tape recording to a new .tap file
    Cmd/Ctrl+Shift+K  toggle Host / Original keyboard (also Machine → Keyboard)
    Home / Pause      EDIT / BREAK in Host keyboard mode
    Cmd/Ctrl+Shift+R   hard reset
    Cmd/Ctrl+P         pause / resume
    Cmd/Ctrl+S / +L    quick save / load state
    F5                 Multiface red button (NMI), with --multiface
    Arrow keys         Spectrum cursor keys (Caps Shift + 5/6/7/8)
    Alt                Symbol Shift
    Gamepad            Kempston on 16K/48K/+/128K/+2; IF2 on +2A/+2B/+3
    Machine menu       switch between the 15 variants live
    File > Open State  load a .sna / .z80 / .emu198x-state file";

    fn firmware_help() -> String {
        emu198x_shell::firmware_help::<Self::Runtime>()
    }

    fn parse_flag(&mut self, flag: &str, args: &mut Args) -> Result<bool, LaunchError> {
        match flag {
            // Resolution needs the boot variant, which `--machine` may
            // not have supplied yet, so keep the raw spec and resolve
            // once the variant is known.
            "--rom" => self.rom.push(args.value(flag)?),
            "--machine" => self.machine = Some(args.value(flag)?),
            "--tape" => self.tape = Some(args.path(flag)?),
            "--snapshot" => self.snapshot = Some(args.path(flag)?),
            "--disk" => self.disk = Some(args.path(flag)?),
            "--play-tape" => self.play_tape = true,
            "--autoload-tape" => self.autoload_tape = true,
            "--turbo-tape" => self.turbo_tape = true,
            "--kempston-mouse" => self.kempston_mouse = true,
            "--multiface" => self.multiface = Some(args.path(flag)?),
            "--interface1" => self.interface1 = Some(args.path(flag)?),
            "--microdrive" => self.microdrives.push(args.path(flag)?),
            "--cartridge" => self.cartridge = Some(args.path(flag)?),
            "--divmmc" => self.divmmc = Some(args.path(flag)?),
            "--sd-card" => self.sd_card = Some(args.path(flag)?),
            "--ulaplus" => self.ulaplus = true,
            "--zx-printer" => self.zx_printer = true,
            "--printer-output" => self.printer_output = Some(args.path(flag)?),
            // A zip can hold either, and has always been a tape here.
            positional
                if !positional.starts_with('-')
                    && !positional.to_ascii_lowercase().ends_with(".zip")
                    && is_portable_snapshot_path(Path::new(positional)) =>
            {
                if self.snapshot.is_some() {
                    return Err(LaunchError::Usage(
                        "only one snapshot is supported".to_owned(),
                    ));
                }
                self.snapshot = Some(PathBuf::from(positional));
            }
            positional if !positional.starts_with('-') => {
                if self.tape.is_some() {
                    return Err(LaunchError::Usage(
                        "only one positional tape path is supported".to_owned(),
                    ));
                }
                self.tape = Some(PathBuf::from(positional));
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// The 48K frame, in master-clock half-cycles. Both headless bodies
    /// pace their session from the runtime they build
    /// (`native_frame_ticks`), which follows the variant; this stands in
    /// for the trait only.
    fn frame_ticks(&self) -> u64 {
        u64::from(emu198x_common_sinclair_zx_spectrum::timing::TIMING_48K.halfcycles_per_frame)
    }

    fn query_provider(&self) -> SpectrumSessionQueryProvider {
        SpectrumSessionQueryProvider
    }

    /// Boot the variant and apply the tape workflow — the window's
    /// start-up. A temporary [`HeadlessSession`] is used for the tape
    /// load/autoload (reusing the shared helpers), then unwrapped into
    /// the bare runtime the harness drives.
    fn build_runtime(&self) -> Result<SpectrumRuntimeKind, LaunchError> {
        if self.play_tape && self.autoload_tape {
            return Err(LaunchError::Usage(
                "--play-tape and --autoload-tape are mutually exclusive".to_owned(),
            ));
        }
        if !self.microdrives.is_empty() && self.interface1.is_none() {
            return Err(LaunchError::Usage(
                "--microdrive needs --interface1".to_owned(),
            ));
        }
        if self.microdrives.len() > MICRODRIVE_SLOTS.len() {
            return Err(LaunchError::Usage(format!(
                "at most {} --microdrive cartridges",
                MICRODRIVE_SLOTS.len()
            )));
        }
        if self.sd_card.is_some() && self.divmmc.is_none() {
            return Err(LaunchError::Usage("--sd-card needs --divmmc".to_owned()));
        }
        let (model, snapshot) = self.boot()?;
        let overrides = firmware_overrides(&self.rom, model)?;
        let mut runtime =
            build_variant::<SpectrumRuntimeKind>(model, &overrides).map_err(|e| e.to_string())?;
        if let Some(path) = &self.multiface {
            let rom =
                std::fs::read(path).map_err(|e| format!("--multiface {}: {e}", path.display()))?;
            runtime
                .attach_multiface(&rom)
                .map_err(|e| format!("--multiface {}: {e}", path.display()))?;
        }
        if let Some(path) = &self.divmmc {
            let eeprom =
                std::fs::read(path).map_err(|e| format!("--divmmc {}: {e}", path.display()))?;
            runtime
                .attach_divmmc(&eeprom)
                .map_err(|e| format!("--divmmc {}: {e}", path.display()))?;
        }
        if let Some(path) = &self.interface1 {
            let rom =
                std::fs::read(path).map_err(|e| format!("--interface1 {}: {e}", path.display()))?;
            runtime
                .attach_interface1(&rom)
                .map_err(|e| format!("--interface1 {}: {e}", path.display()))?;
        }

        if self.ulaplus {
            attach_ulaplus(&mut runtime).map_err(|e| e.to_string())?;
        }
        if self.fits_zx_printer() {
            self.printer_output()?;
            printer::attach(&mut runtime).map_err(|e| e.to_string())?;
        }

        // A cartridge restarts the machine, so the snapshot goes in after it.
        if let Some(path) = &self.cartridge {
            insert_rom_cartridge(&mut runtime, path).map_err(|e| e.to_string())?;
        }

        if let Some(snapshot) = &snapshot {
            runtime.apply_snapshot(snapshot);
        }

        let frame_ticks = u64::from(runtime.frame_halfcycles());
        let mut session = HeadlessSession::new_with_query_provider(
            runtime,
            frame_ticks,
            SpectrumSessionQueryProvider,
        );

        if let Some(tape_path) = &self.tape {
            let tape = read_media_asset(tape_path, MediaKind::Tape).map_err(|e| e.to_string())?;
            let mut media = MediaSet::new();
            media.push(MediaImage::new(
                DEFAULT_TAPE_SLOT,
                MediaKind::Tape,
                &tape.bytes,
            ));
            session.load_media(&media).map_err(|e| e.to_string())?;
        }

        if let Some(path) = &self.disk {
            let disk = read_media_asset(path, MediaKind::Disk).map_err(|err| err.to_string())?;
            let mut media = MediaSet::new();
            media.push(
                MediaImage::new(DEFAULT_DISK_SLOT, MediaKind::Disk, &disk.bytes)
                    .writable(has_beta_disk(model)),
            );
            session.load_media(&media).map_err(|err| err.to_string())?;
        }

        for (path, slot) in self.microdrives.iter().zip(MICRODRIVE_SLOTS) {
            let bytes =
                std::fs::read(path).map_err(|e| format!("--microdrive {}: {e}", path.display()))?;
            let mut media = MediaSet::new();
            media.push(MediaImage::new(slot, MediaKind::Cartridge, &bytes));
            session
                .load_media(&media)
                .map_err(|e| format!("--microdrive {}: {e}", path.display()))?;
        }

        if let Some(path) = &self.sd_card {
            let bytes =
                std::fs::read(path).map_err(|e| format!("--sd-card {}: {e}", path.display()))?;
            let mut media = MediaSet::new();
            media.push(MediaImage::new(SD_CARD_SLOT, MediaKind::Disk, &bytes));
            session
                .load_media(&media)
                .map_err(|e| format!("--sd-card {}: {e}", path.display()))?;
        }

        if self.autoload_tape {
            if self.tape.is_none() {
                return Err(LaunchError::Usage(
                    "--autoload-tape needs a --tape".to_owned(),
                ));
            }
            autoload_basic_tape(
                &mut session,
                DEFAULT_TAPE_AUTOLOAD_SLOT,
                DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES,
            )
            .map_err(|e| e.to_string())?;
        } else if self.play_tape {
            if self.tape.is_none() {
                return Err(LaunchError::Usage("--play-tape needs a --tape".to_owned()));
            }
            session
                .command(&ControlCommand::MediaTransport(MediaTransportCommand::new(
                    DEFAULT_TAPE_SLOT,
                    MediaTransportAction::Start,
                )))
                .map_err(|e| e.to_string())?;
        }

        Ok(session.into_machine())
    }

    fn report(&self, runtime: &SpectrumRuntimeKind, report: &mut Map<String, Value>) {
        report.insert("tape_loaded".to_owned(), runtime.tape_is_loaded().into());
        report.insert("tape_playing".to_owned(), runtime.tape_is_playing().into());
    }

    /// Script mode keeps its own runner: it picks the boot variant from
    /// `--machine` or the script's first portable snapshot, intercepts
    /// the family's steps (`set_machine`, `autoload_tape`,
    /// `load_basic_program`, portable `load_snapshot`) before the shell
    /// executor, and routes the capture flags through the same steps a
    /// script would use.
    ///
    /// Output: the runner's report as JSON when a script file is
    /// supplied, or a one-line tape-state summary otherwise.
    fn run_script(&self, common: &CommonCli, _raw_args: &[String]) -> Result<(), LaunchError> {
        if (common.screenshot.is_some() || common.audio_capture.is_some())
            && common.frames == 0
            && common.script.is_none()
        {
            return Err(LaunchError::Usage(
                "capture requests require either --frames or --script so the machine emits output"
                    .to_owned(),
            ));
        }

        if self.snapshot.is_some() {
            self.boot()?;
        }
        let report = run_script(ScriptInputs {
            script: common.script.clone(),
            frames: common.frames,
            screenshot: common.screenshot.clone(),
            audio_capture: common.audio_capture.clone(),
            machine: self.machine.clone(),
            snapshot: self.snapshot.clone(),
            tape: self.tape.clone(),
            disk: self.disk.clone(),
            cartridge: self.cartridge.clone(),
            play_tape: self.play_tape,
            autoload_tape: self.autoload_tape,
            ulaplus: self.ulaplus,
            zx_printer: self.fits_zx_printer(),
            printer_output: self.printer_output()?,
            rom: self.rom.clone(),
        })?;

        if common.script.is_some() {
            let json = serde_json::to_string(&report).map_err(|err| {
                LaunchError::Run(format!("failed to serialize runner report: {err}"))
            })?;
            println!("{json}");
        } else {
            println!(
                "Spectrum runtime: time={} tape_loaded={} tape_playing={}",
                report.time, report.tape_loaded, report.tape_playing
            );
        }
        Ok(())
    }

    /// MCP mode boots the requested variant and resolves `--rom` against
    /// that bundle. The bespoke server preserves the Spectrum tool surface.
    fn run_mcp(&self, _raw_args: &[String]) -> Result<(), LaunchError> {
        if self.snapshot.is_some() {
            return Err(LaunchError::Usage(
                "--snapshot is not for MCP mode; call its load_snapshot tool".to_owned(),
            ));
        }
        let fittings = crate::mcp::Fittings {
            ulaplus: self.ulaplus,
            zx_printer: self.fits_zx_printer(),
            printer_output: self.printer_output()?,
        };
        crate::mcp::run(self.boot()?.0, &self.rom, fittings).map_err(LaunchError::from)
    }

    fn register_mcp_tools(
        &self,
        registry: &mut ToolRegistry<SpectrumSession>,
        session: &SpectrumSession,
    ) {
        crate::mcp::register_full_surface(registry, session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu198x_runtime_sinclair_zx_spectrum::{SpectrumIssue3Ram48kRuntime, SpectrumPlus3Runtime};
    use emu198x_shell::launch::{Mode, Outcome, Parsed, parse, run_headless, usage};

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    fn parsed(list: &[&str]) -> (Spectrum, CommonCli, Mode) {
        match parse::<Spectrum>(&args(list)).expect("parses") {
            Parsed::Run { app, common, mode } => (app, common, mode),
            Parsed::Help => panic!("expected a run"),
        }
    }

    #[test]
    fn defaults_are_empty() {
        let (app, common, mode) = parsed(&[]);
        assert_eq!(app, Spectrum::default());
        assert_eq!(common, CommonCli::default());
        assert_eq!(mode, Mode::Ui);
    }

    #[test]
    fn flags_accept_rom_tape_scale_and_positional() {
        let (app, common, _) = parsed(&[
            "--rom",
            "48.rom",
            "--tape",
            "manic.zip",
            "--autoload-tape",
            "--scale",
            "3",
        ]);
        assert_eq!(app.rom, vec!["48.rom".to_owned()]);
        assert_eq!(app.tape, Some(PathBuf::from("manic.zip")));
        assert!(app.autoload_tape);
        assert_eq!(common.scale, Some(3));

        let (positional, _, _) = parsed(&["manic.zip"]);
        assert_eq!(positional.tape, Some(PathBuf::from("manic.zip")));
    }

    #[test]
    fn a_bare_snapshot_is_told_from_a_tape_by_its_extension() {
        let snapshot = Some(PathBuf::from("Game.Z80"));
        for list in [&["Game.Z80"][..], &["--snapshot", "Game.Z80"]] {
            let (app, _, _) = parsed(list);
            assert_eq!((&app.snapshot, &app.tape), (&snapshot, &None));
        }
        let (app, _, _) = parsed(&["game.sna", "level2.tap"]);
        assert_eq!(app.snapshot, Some(PathBuf::from("game.sna")));
        assert_eq!(app.tape, Some(PathBuf::from("level2.tap")));
        // A zip has always been a tape.
        assert_eq!(parsed(&["game.zip"]).0.snapshot, None);
        assert!(parse::<Spectrum>(&args(&["a.sna", "b.szx"])).is_err());
    }

    #[test]
    fn a_second_positional_tape_is_a_usage_error() {
        let err = parse::<Spectrum>(&args(&["a.tap", "b.tap"])).expect_err("rejects");
        assert_eq!(
            err,
            LaunchError::Usage("only one positional tape path is supported".to_owned())
        );
    }

    #[test]
    fn convenience_aliases_select_script_mode() {
        let (app, common, mode) = parsed(&[
            "--headless",
            "--tape",
            "manic.tzx",
            "--autoload-tape",
            "--script",
            "run.json",
        ]);
        assert_eq!(mode, Mode::Script);
        assert_eq!(common.script, Some(PathBuf::from("run.json")));
        assert_eq!(
            app,
            Spectrum {
                tape: Some(PathBuf::from("manic.tzx")),
                autoload_tape: true,
                ..Spectrum::default()
            }
        );
    }

    #[test]
    fn machine_id_is_kept_raw_and_not_validated() {
        // The boot path resolves it against `Model::from_variant_id` so
        // the error carries the catalogue's list of accepted ids.
        let (app, _, _) = parsed(&["--headless", "--machine", "spectrum_999k"]);
        assert_eq!(app.machine.as_deref(), Some("spectrum_999k"));
        assert!(app.boot().is_err());
        let (app, _, _) = parsed(&["--machine", "spectrum_128k"]);
        assert_eq!(app.boot().expect("known id").0, Model::Spectrum128KPal);
    }

    #[test]
    fn play_tape_alone_is_supported() {
        let (app, _, _) = parsed(&["--tape", "demo.tap", "--play-tape"]);
        assert!(app.play_tape);
        assert!(!app.autoload_tape);
        assert_eq!(app.tape, Some(PathBuf::from("demo.tap")));
    }

    /// #1187: twenty-nine binaries took these and the Spectrum did not,
    /// so the machine the curriculum leads with was the only one that
    /// needed a JSON file to take a picture.
    #[test]
    fn the_capture_flags_parse() {
        let (_, common, mode) = parsed(&[
            "--headless",
            "--frames",
            "120",
            "--screenshot",
            "boot.png",
            "--audio-capture",
            "boot.wav",
        ]);
        assert_eq!(mode, Mode::Script);
        assert_eq!(common.frames, 120);
        assert_eq!(common.screenshot, Some(PathBuf::from("boot.png")));
        assert_eq!(common.audio_capture, Some(PathBuf::from("boot.wav")));
    }

    /// #1576: `--no-audio` still opens the window, with sound turned off,
    /// and `--help` lists it.
    #[test]
    fn no_audio_opens_the_window_without_sound() {
        let (_, common, mode) = parsed(&["--rom", "48.rom", "--no-audio"]);
        assert_eq!(mode, Mode::Ui);
        assert!(common.no_audio);

        match run_headless::<Spectrum>(args(&["--no-audio"])) {
            Ok(Outcome::WantsUi { audio, .. }) => assert!(!audio),
            other => panic!("expected the window, got {other:?}"),
        }
        match run_headless::<Spectrum>(args(&[])) {
            Ok(Outcome::WantsUi { audio, .. }) => assert!(audio),
            other => panic!("expected the window, got {other:?}"),
        }
        assert!(usage::<Spectrum>().contains("--no-audio"));
    }

    #[test]
    fn rom_is_repeatable() {
        let (app, _, _) = parsed(&[
            "--rom",
            "sinclair-zx-spectrum-128k-rom-0=/a/0.rom",
            "--rom",
            "sinclair-zx-spectrum-128k-rom-1=/a/1.rom",
        ]);
        assert_eq!(app.rom.len(), 2);
    }

    #[test]
    fn interface1_and_microdrive_flags_parse() {
        let (app, _, _) = parsed(&[
            "--interface1",
            "if1.rom",
            "--microdrive",
            "a.mdr",
            "--microdrive",
            "b.mdr",
        ]);
        assert_eq!(app.interface1, Some(PathBuf::from("if1.rom")));
        assert_eq!(
            app.microdrives,
            vec![PathBuf::from("a.mdr"), PathBuf::from("b.mdr")]
        );
        let (app, _, _) = parsed(&["--microdrive", "a.mdr"]);
        assert!(
            app.build_runtime().is_err(),
            "a Microdrive needs the Interface 1"
        );
    }

    #[test]
    fn a_ulaplus_is_fitted_only_when_asked_for() {
        assert!(!parsed(&["game.tap"]).0.ulaplus);
        assert!(parsed(&["--ulaplus", "game.tap"]).0.ulaplus);
        assert!(usage::<Spectrum>().contains("--ulaplus"));

        let mut runtime =
            SpectrumRuntimeKind::Issue3Ram48k(Box::new(SpectrumIssue3Ram48kRuntime::blank()));
        attach_ulaplus(&mut runtime).expect("the 48K hosts one");
        let mut runtime =
            SpectrumRuntimeKind::SpectrumPlus3(Box::new(SpectrumPlus3Runtime::blank()));
        let refused = attach_ulaplus(&mut runtime).expect_err("the +3 does not");
        assert!(refused.to_string().starts_with("--ulaplus: "));
    }

    #[test]
    fn a_zx_printer_is_fitted_only_when_asked_for() {
        assert!(!parsed(&["game.tap"]).0.fits_zx_printer());
        assert!(parsed(&["--zx-printer", "game.tap"]).0.fits_zx_printer());
        let (app, _, _) = parsed(&["--printer-output", "page.png"]);
        assert!(app.fits_zx_printer());
        assert_eq!(app.printer_output, Some(PathBuf::from("page.png")));
        let (app, _, _) = parsed(&["--printer-output", "page.txt"]);
        assert!(matches!(app.printer_output(), Err(LaunchError::Usage(_))));
        let usage = usage::<Spectrum>();
        assert!(usage.contains("--zx-printer") && usage.contains("--printer-output"));
    }

    #[test]
    fn the_cartridge_flag_parses() {
        let (app, _, _) = parsed(&["--cartridge", "jetpac.rom"]);
        assert_eq!(app.cartridge, Some(PathBuf::from("jetpac.rom")));
        assert_eq!(app.tape, None);
    }

    #[test]
    fn a_cartridge_goes_into_the_interface_2() {
        let path = std::env::temp_dir().join(format!(
            "emu198x-spectrum-cartridge-{}.rom",
            std::process::id()
        ));
        std::fs::write(&path, [0x5a; 16 * 1024]).expect("write the image");
        let mut runtime =
            SpectrumRuntimeKind::Issue3Ram48k(Box::new(SpectrumIssue3Ram48kRuntime::blank()));
        let result = insert_rom_cartridge(&mut runtime, &path);
        std::fs::write(&path, [0x5a; 8 * 1024]).expect("write a short image");
        let refused = insert_rom_cartridge(&mut runtime, &path);
        std::fs::remove_file(&path).expect("remove the image");
        result.expect("a 16 KB image fits");
        assert!(matches!(refused, Err(AppError::Cartridge { .. })));
        assert_eq!(runtime.read_byte(0), 0x5a);
    }

    #[test]
    fn divmmc_and_sd_card_flags_parse() {
        let (app, _, _) = parsed(&["--divmmc", "esxmmc.bin", "--sd-card", "card.img"]);
        assert_eq!(app.divmmc, Some(PathBuf::from("esxmmc.bin")));
        assert_eq!(app.sd_card, Some(PathBuf::from("card.img")));
        let (app, _, _) = parsed(&["--sd-card", "card.img"]);
        assert!(matches!(
            app.build_runtime(),
            Err(LaunchError::Usage(reason)) if reason.contains("needs --divmmc")
        ));
    }
}
