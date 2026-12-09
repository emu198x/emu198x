//! Headless harness — every headless run that is not `--script`.
//!
//! The runtime-backed verification harness: CAS/VDK/PAK/BIN smoke matrices
//! with optional patched-XRoar screenshot comparison for tapes, and
//! typed-command runs. The shared launcher parses the flags into
//! [`Dragon`] and routes here through `MachineApp::run_script` when a
//! harness flag is present; `--script` itself runs on the shared session
//! loop, which this module supplies the firmware loader for.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::time::{SystemTime, UNIX_EPOCH};

use emu198x_common_tandy_coco::{DRAGON_FRAME_CYCLES, ROM_SIZE, StopReason};
use emu198x_motorola_vdg_6847::{
    TEXT_VISIBLE_FRAMEBUFFER_HEIGHT, TEXT_VISIBLE_FRAMEBUFFER_WIDTH,
    VDG_PAL_OVERSCAN_FRAMEBUFFER_HEIGHT, VDG_PAL_OVERSCAN_FRAMEBUFFER_WIDTH,
    VDG_PAL_OVERSCAN_VISIBLE_X, VDG_PAL_OVERSCAN_VISIBLE_Y,
};
use emu198x_runtime_tandy_coco::{DragonRuntime, DragonSessionQueryProvider, Model};
use emu198x_shell::StopReason as RuntimeStopReason;
use emu198x_shell::launch::{CommonCli, LaunchError};
use emu198x_shell::{
    CapturedFrame, FirmwareImage, FirmwareSet, HeadlessSession, InputEvent, MachineCore,
    MachineError, MediaImage, MediaKind, MediaSet, PixelFormat, TraceEvent, TraceSink,
    read_media_asset,
};
use format198x_dragon_data_dragon_bin::parse_dragon_bin;
use format198x_dragon_data_dragon_cas::{CasFileType, CasHeader, CasImage, parse_cas_tolerant};
use format198x_dragon_data_dragon_disk::{DragonDiskImage, parse_vdk};
use format198x_dragon_data_dragon_pak::{PcDragonSnapshot, parse_pcdragon_snapshot};
use serde::Serialize;
use zip::ZipArchive;

use crate::app::Dragon;

pub(crate) const DEFAULT_CYCLES: u64 = 100_000;
pub(crate) const DEFAULT_SMOKE_RUN_LIMIT: usize = 8;
pub(crate) const DEFAULT_XROAR_SETTLE_SECONDS: f32 = 3.0;
pub(crate) const DEFAULT_XROAR_TIMEOUT_SECONDS: f32 = 45.0;
const XROAR_ZOOMED_WIDTH: u32 = 512;
const XROAR_ZOOMED_HEIGHT: u32 = 384;
const BOOT_FRAME_BUDGET: u32 = 100;
const TYPED_COMMAND_BOOT_FRAME_BUDGET: u32 = 600;
const TYPED_COMMAND_POST_BOOT_SETTLE_FRAMES: u32 = 1_000;
const KEY_EDGE_FRAMES: u32 = 8;
const SMOKE_START_SETTLE_FRAMES: u32 = 60;

pub(crate) struct LoadedDragonFirmware {
    model: Model,
    rom: [u8; ROM_SIZE],
}

#[derive(Debug, Serialize)]
struct SmokeMatrixReport {
    tape_count: usize,
    runtime_smokes: usize,
    /// Tapes found but not run, by reason. Present so a scan that runs
    /// nothing says why on its own summary line.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    runtime_skipped: BTreeMap<&'static str, usize>,
    rows: Vec<SmokeMatrixRow>,
}

#[derive(Debug, Serialize)]
struct SmokeMatrixRow {
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    archive_member: Option<String>,
    parse_status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    blocks: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    checksums_valid: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ignored_segments: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ignored_bytes: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    header: Option<CasHeaderSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    runtime: Option<CasRuntimeSmoke>,
    /// Why this tape was not run, when it was not. A scan that runs
    /// nothing used to report only `runtime_smokes: 0`, which reads as
    /// "nothing to do" rather than "everything was declined".
    #[serde(skip_serializing_if = "Option::is_none")]
    runtime_skipped: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct SnapshotSmokeMatrixReport {
    snapshot_count: usize,
    runtime_smokes: usize,
    rows: Vec<SnapshotSmokeRow>,
}

#[derive(Debug, Serialize)]
struct BinSmokeMatrixReport {
    program_count: usize,
    runtime_smokes: usize,
    rows: Vec<BinSmokeRow>,
}

#[derive(Debug, Serialize)]
struct DiskSmokeMatrixReport {
    disk_count: usize,
    runtime_smokes: usize,
    rows: Vec<DiskSmokeRow>,
}

#[derive(Debug, Serialize)]
struct DiskSmokeRow {
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    archive_member: Option<String>,
    parse_status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    tracks: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sides: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sectors_per_track: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sector_size: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    directory_entries: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    directory: Option<Vec<DragonDosDirectoryEntrySummary>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    runtime: Option<DiskRuntimeSmoke>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct DragonDosDirectoryEntrySummary {
    name: String,
    extension: String,
}

#[derive(Debug, Serialize)]
struct BinSmokeRow {
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    archive_member: Option<String>,
    parse_status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_type: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    load_address: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exec_address: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    len: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    runtime: Option<BinRuntimeSmoke>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct BinRuntimeSmoke {
    classification: SnapshotSmokeClassification,
    stop_reason: String,
    cycles: u64,
    instructions: u64,
    pc: u16,
    text_screen_base: u16,
    distinct_colors: usize,
    non_background_pixels: usize,
    screen_text: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    screenshot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    screenshot_cycles: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    screenshot_master_ticks: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    screenshot_frame_phase_cycles: Option<u64>,
    video_phase: VideoPhaseSummary,
    trace_signature: SnapshotTraceSignature,
    #[serde(skip_serializing_if = "Option::is_none")]
    vdg_trace: Option<VdgTraceSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct DiskRuntimeSmoke {
    classification: DiskSmokeClassification,
    command: String,
    stop_reason: String,
    cycles: u64,
    instructions: u64,
    pc: u16,
    text_screen_base: u16,
    distinct_colors: usize,
    non_background_pixels: usize,
    screen_text: Vec<String>,
    disk_trace_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    screenshot: Option<String>,
    trace_signature: SnapshotTraceSignature,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum DiskSmokeClassification {
    Error,
    NoDiskAccess,
    DirectoryError,
    DirectoryVisible,
    NoLaunchCandidate,
    LaunchError,
    LaunchVisible,
    LaunchBlank,
}

#[derive(Debug, Serialize)]
struct SnapshotSmokeRow {
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    archive_member: Option<String>,
    parse_status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    runtime: Option<SnapshotRuntimeSmoke>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct SnapshotRuntimeSmoke {
    classification: SnapshotSmokeClassification,
    stop_reason: String,
    cycles: u64,
    instructions: u64,
    pc: u16,
    load_address: u16,
    ram_len: usize,
    text_screen_base: u16,
    distinct_colors: usize,
    non_background_pixels: usize,
    screen_text: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    screenshot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    screenshot_cycles: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    screenshot_master_ticks: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    screenshot_frame_phase_cycles: Option<u64>,
    video_phase: VideoPhaseSummary,
    trace_signature: SnapshotTraceSignature,
    #[serde(skip_serializing_if = "Option::is_none")]
    xroar_reference_screenshot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    xroar_reference_settle_seconds: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    xroar_reference_trap_pc: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    xroar_reference_trap_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    xroar_reference_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    xroar_reference_comparison: Option<ImageComparison>,
    #[serde(skip_serializing_if = "Option::is_none")]
    xroar_reference_comparison_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    vdg_trace: Option<VdgTraceSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct VideoPhaseSummary {
    frame_master_tick: u64,
    physical_line: usize,
    line_master_tick: u64,
    visible_line: Option<usize>,
    active_y: Option<usize>,
    active_x: Option<usize>,
}

#[derive(Debug, Serialize)]
struct VdgTraceSummary {
    dropped_samples: usize,
    dropped_mode_writes: usize,
    dropped_device_accesses: usize,
    samples: Vec<VdgSampleSummary>,
    mode_writes: Vec<VdgModeWriteSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct SnapshotTraceSignature {
    hash: String,
    trace_entries: usize,
    vdg_samples: usize,
    vdg_mode_writes: usize,
    framebuffer_words: usize,
}

#[derive(Debug, Serialize)]
struct VdgSampleSummary {
    cycle: u64,
    frame_master_tick: u64,
    line: usize,
    active_y: usize,
    byte_x: usize,
    display_base: u16,
    sam_video_mode: u8,
    sam_display_offset: u8,
    pia1_pb: u8,
    graphics: bool,
    css: bool,
    int_ext: bool,
    gm: u8,
}

#[derive(Debug, Serialize)]
struct VdgModeWriteSummary {
    cycle: u64,
    frame_master_tick: u64,
    line: Option<usize>,
    active_y: Option<usize>,
    active_x: Option<usize>,
    addr: u16,
    value: u8,
    graphics: bool,
    css: bool,
    int_ext: bool,
    gm: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum SnapshotSmokeClassification {
    RunningVisible,
    RunningBlank,
    HaltedVisible,
    HaltedBlank,
    Error,
}

#[derive(Debug, Serialize)]
struct CasHeaderSummary {
    name: String,
    file_type: String,
    ascii_flag: u8,
    gap_flag: u8,
    first_address: u16,
    second_address: u16,
}

#[derive(Debug, Serialize)]
struct CasRuntimeSmoke {
    command: String,
    classification: RuntimeSmokeClassification,
    load_result: String,
    start_command: String,
    start_result: String,
    load_visible_change: bool,
    load_basic_error: bool,
    load_pc_before: u16,
    load_pc_after: u16,
    start_pc_after: u16,
    load_video: DragonVideoState,
    start_video: DragonVideoState,
    tape_position_bits: u64,
    tape_length_bits: u64,
    tape_finished: bool,
    visible_change_after_start: bool,
    start_video_changed: bool,
    start_settle_visible_change: bool,
    basic_error: bool,
    load_screen_text: Vec<String>,
    screen_text: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    load_screenshot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    load_audio: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    start_screenshot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    start_audio: Option<String>,
    idle_after_start_frames: u32,
    idle_visible_change: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    idle_screen_text: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    idle_screenshot: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    joystick_steps: Vec<SmokeJoystickStep>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    joystick_axis_steps: Vec<SmokeJoystickAxisStep>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    joystick_axis_sweeps: Vec<SmokeJoystickAxisSweep>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    joystick_axis_sweep_results: Vec<SmokeJoystickAxisSweepResult>,
    joystick_visible_change: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    joystick_screen_text: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    joystick_screenshot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    xroar_reference_screenshot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    xroar_reference_motoroff: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    xroar_reference_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    xroar_reference_comparison: Option<ImageComparison>,
    #[serde(skip_serializing_if = "Option::is_none")]
    xroar_reference_comparison_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct ImageComparison {
    emu_width: u32,
    emu_height: u32,
    reference_width: u32,
    reference_height: u32,
    dimensions_match: bool,
    compared_pixels: u64,
    differing_pixels: u64,
    differing_pixel_percent: f64,
    max_channel_delta: u8,
    mean_abs_channel_delta: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum RuntimeSmokeClassification {
    Error,
    LoadBasicError,
    LoadedNoVisibleChange,
    LoadedVisibleChange,
    MachineCodeRunningAfterLoad,
    StartedBasicError,
    StartedNoVisibleChange,
    StartedTextDrawing,
    StartedVideoControlChanged,
    StartedGraphicsBlank,
    StartedGraphicsDrawing,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
struct DragonVideoState {
    sam_video_mode: u8,
    sam_display_offset: u8,
    display_base: u16,
    pia1_output_b: u8,
    pia1_ddr_b: u8,
    pia1_control_b: u8,
    pia1_cb2: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct XroarReferenceConfig {
    bin: PathBuf,
    output_dir: PathBuf,
    motoroff: Option<usize>,
    settle_seconds: f32,
    timeout_seconds: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmokeScreenshotFormat {
    Diagnostic,
    XroarZoomed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SmokeJoystickStep {
    port: u8,
    control: SmokeJoystickControl,
    frames: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SmokeJoystickAxisStep {
    port: u8,
    axis: SmokeJoystickAxis,
    value: i16,
    frames: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SmokeJoystickAxisSweep {
    port: u8,
    axis: SmokeJoystickAxis,
    start: i16,
    end: i16,
    steps: u32,
    frames: u32,
}

#[derive(Debug, Serialize)]
struct SmokeJoystickAxisSweepResult {
    port: u8,
    axis: SmokeJoystickAxis,
    step: u32,
    value: i16,
    frames: u32,
    visible_change: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    screenshot: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum SmokeJoystickControl {
    Up,
    Down,
    Left,
    Right,
    Fire,
    Idle,
}

impl SmokeJoystickControl {
    const fn name(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Left => "left",
            Self::Right => "right",
            Self::Fire => "fire",
            Self::Idle => "idle",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum SmokeJoystickAxis {
    X,
    Y,
}

impl SmokeJoystickAxis {
    const fn name(self) -> &'static str {
        match self {
            Self::X => "x",
            Self::Y => "y",
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct RuntimeSmokeOptions<'a> {
    run_limit: usize,
    screenshot_stem: Option<&'a Path>,
    screenshot_format: SmokeScreenshotFormat,
    audio_stem: Option<&'a Path>,
    joystick: &'a [SmokeJoystickStep],
    joystick_axis: &'a [SmokeJoystickAxisStep],
    joystick_axis_sweep: &'a [SmokeJoystickAxisSweep],
    idle_after_start_frames: u32,
    xroar: Option<&'a XroarReferenceConfig>,
    xroar_stem: Option<&'a Path>,
}

#[derive(Clone, Copy, Debug)]
struct SnapshotSmokeOptions<'a> {
    run_limit: usize,
    screenshot_path: Option<&'a Path>,
    screenshot_format: SmokeScreenshotFormat,
    cycle_limit: u64,
}

#[derive(Clone, Copy, Debug)]
struct BinSmokeOptions<'a> {
    run_limit: usize,
    screenshot_path: Option<&'a Path>,
    screenshot_format: SmokeScreenshotFormat,
    cycle_limit: u64,
}

#[derive(Clone, Copy, Debug)]
struct DiskSmokeOptions<'a> {
    run_limit: usize,
    screenshot_path: Option<&'a Path>,
    screenshot_format: SmokeScreenshotFormat,
    cycle_limit: u64,
}

/// Run the harness for `app`. The launcher has parsed the flags; the
/// shared `--screenshot` is copied in so the typed-command run can write it.
///
/// # Errors
///
/// Returns the harness's failure: unreadable firmware or media, a flag
/// that needs another, or a run or capture that fails.
pub fn run(app: &Dragon, common: &CommonCli) -> Result<(), LaunchError> {
    let mut cli = app.clone();
    cli.screenshot = common.screenshot.clone();
    run_cli(&cli).map_err(LaunchError::Run)
}

fn write_matrix_report(cli: &Dragon, report: &impl Serialize, what: &str) -> Result<(), String> {
    let json = serde_json::to_string_pretty(report)
        .map_err(|err| format!("failed to serialize {what} report: {err}"))?;
    if let Some(path) = &cli.smoke_report {
        fs::write(path, json.as_bytes())
            .map_err(|err| format!("failed to write {}: {err}", path.display()))?;
    } else {
        println!("{json}");
    }
    Ok(())
}

fn run_cli(cli: &Dragon) -> Result<(), String> {
    let firmware = load_dragon_firmware(cli)?;

    if cli.smoke_root.is_some() {
        let report = run_smoke_matrix(cli, &firmware)?;
        return write_matrix_report(cli, &report, "smoke matrix");
    }
    if cli.bin_smoke_root.is_some() {
        let report = run_bin_smoke_matrix(cli, &firmware)?;
        return write_matrix_report(cli, &report, "BIN smoke");
    }
    if cli.snapshot_smoke_root.is_some() {
        let report = run_snapshot_smoke_matrix(cli, &firmware)?;
        return write_matrix_report(cli, &report, "snapshot smoke");
    }
    if cli.disk_smoke_root.is_some() {
        let report = run_disk_smoke_matrix(cli, &firmware)?;
        return write_matrix_report(cli, &report, "disk smoke");
    }
    let Some(command) = &cli.type_command else {
        return Err("headless harness needs --type-command or a --*smoke-root".to_owned());
    };
    let report = run_typed_command(cli, &firmware, command)?;
    print_typed_command_report(&report);
    if let Some(path) = &cli.screenshot {
        fs::write(path, &report.screenshot_png)
            .map_err(|err| format!("failed to write screenshot {}: {err}", path.display()))?;
    }
    if let Some(path) = &cli.disk_output {
        write_exported_disk(path, report.disk_vdk.as_deref())?;
        println!("disk: {}", path.display());
    }
    Ok(())
}

/// The command-line checks the harness's parser used to make before
/// anything ran: the smoke matrices are exclusive, and firmware is
/// required.
///
/// # Errors
///
/// Returns the usage message for the first check that fails.
pub(crate) fn validate(cli: &Dragon) -> Result<(), String> {
    let smoke_modes = [
        cli.smoke_root.is_some(),
        cli.bin_smoke_root.is_some(),
        cli.snapshot_smoke_root.is_some(),
        cli.disk_smoke_root.is_some(),
    ]
    .into_iter()
    .filter(|enabled| *enabled)
    .count();
    if smoke_modes > 1 {
        return Err(
            "--smoke-root, --bin-smoke-root, --snapshot-smoke-root, and --disk-smoke-root cannot be combined"
                .to_owned(),
        );
    }
    Ok(())
}

pub(crate) fn parse_model(value: &str) -> Result<Model, String> {
    Model::from_variant_id(value).ok_or_else(|| "--model expects coco1, coco or coco2".to_owned())
}

pub(crate) fn parse_u64(value: &str, flag: &str) -> Result<u64, String> {
    if let Some(hex) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        u64::from_str_radix(hex, 16).map_err(|err| format!("invalid {flag} value {value}: {err}"))
    } else {
        value
            .parse()
            .map_err(|err| format!("invalid {flag} value {value}: {err}"))
    }
}

pub(crate) fn parse_usize(value: &str, flag: &str) -> Result<usize, String> {
    let parsed = parse_u64(value, flag)?;
    usize::try_from(parsed).map_err(|err| format!("{flag} value {value} is too large: {err}"))
}

fn parse_u8(value: &str, flag: &str) -> Result<u8, String> {
    let parsed = parse_u64(value, flag)?;
    u8::try_from(parsed).map_err(|err| format!("{flag} value {value} is too large: {err}"))
}

pub(crate) fn parse_u32(value: &str, flag: &str) -> Result<u32, String> {
    let parsed = parse_u64(value, flag)?;
    u32::try_from(parsed).map_err(|err| format!("{flag} value {value} is too large: {err}"))
}

pub(crate) fn parse_f32(value: &str, flag: &str) -> Result<f32, String> {
    let parsed: f32 = value
        .parse()
        .map_err(|err| format!("invalid {flag} value {value}: {err}"))?;
    if !parsed.is_finite() || parsed < 0.0 {
        return Err(format!(
            "{flag} value {value} must be a non-negative finite number"
        ));
    }
    Ok(parsed)
}

pub(crate) fn parse_screenshot_format(
    value: &str,
    flag: &str,
) -> Result<SmokeScreenshotFormat, String> {
    match value {
        "diagnostic" => Ok(SmokeScreenshotFormat::Diagnostic),
        "xroar-zoomed" => Ok(SmokeScreenshotFormat::XroarZoomed),
        _ => Err(format!(
            "invalid {flag} value {value}; expected diagnostic or xroar-zoomed"
        )),
    }
}

pub(crate) fn parse_smoke_joystick_step(value: &str) -> Result<SmokeJoystickStep, String> {
    let mut parts = value.split(',');
    let port = parts
        .next()
        .ok_or_else(|| invalid_smoke_joystick_value(value))?;
    let control = parts
        .next()
        .ok_or_else(|| invalid_smoke_joystick_value(value))?;
    let frames = parts
        .next()
        .ok_or_else(|| invalid_smoke_joystick_value(value))?;
    if parts.next().is_some() {
        return Err(invalid_smoke_joystick_value(value));
    }

    let port = parse_u8(port, "--smoke-joystick port")?;
    if !matches!(port, 1 | 2) {
        return Err(format!(
            "invalid --smoke-joystick port {port}; expected 1 or 2"
        ));
    }
    let frames = parse_u32(frames, "--smoke-joystick frames")?;
    if frames == 0 {
        return Err("--smoke-joystick frames must be greater than zero".to_owned());
    }
    Ok(SmokeJoystickStep {
        port,
        control: parse_smoke_joystick_control(control)?,
        frames,
    })
}

fn invalid_smoke_joystick_value(value: &str) -> String {
    format!("invalid --smoke-joystick value {value}; expected PORT,CONTROL,FRAMES")
}

fn parse_smoke_joystick_control(value: &str) -> Result<SmokeJoystickControl, String> {
    match value.to_ascii_lowercase().as_str() {
        "up" => Ok(SmokeJoystickControl::Up),
        "down" => Ok(SmokeJoystickControl::Down),
        "left" => Ok(SmokeJoystickControl::Left),
        "right" => Ok(SmokeJoystickControl::Right),
        "fire" => Ok(SmokeJoystickControl::Fire),
        "idle" => Ok(SmokeJoystickControl::Idle),
        _ => Err(format!(
            "invalid --smoke-joystick control {value}; expected up, down, left, right, fire, or idle"
        )),
    }
}

pub(crate) fn parse_smoke_joystick_axis_step(value: &str) -> Result<SmokeJoystickAxisStep, String> {
    let mut parts = value.split(',');
    let port = parts
        .next()
        .ok_or_else(|| invalid_smoke_joystick_axis_value(value))?;
    let axis = parts
        .next()
        .ok_or_else(|| invalid_smoke_joystick_axis_value(value))?;
    let axis_value = parts
        .next()
        .ok_or_else(|| invalid_smoke_joystick_axis_value(value))?;
    let frames = parts
        .next()
        .ok_or_else(|| invalid_smoke_joystick_axis_value(value))?;
    if parts.next().is_some() {
        return Err(invalid_smoke_joystick_axis_value(value));
    }

    let port = parse_u8(port, "--smoke-joystick-axis port")?;
    if !matches!(port, 1 | 2) {
        return Err(format!(
            "invalid --smoke-joystick-axis port {port}; expected 1 or 2"
        ));
    }
    let value = parse_smoke_axis_value(axis_value)?;
    let frames = parse_u32(frames, "--smoke-joystick-axis frames")?;
    if frames == 0 {
        return Err("--smoke-joystick-axis frames must be greater than zero".to_owned());
    }
    Ok(SmokeJoystickAxisStep {
        port,
        axis: parse_smoke_joystick_axis(axis)?,
        value,
        frames,
    })
}

pub(crate) fn parse_smoke_joystick_axis_sweep(
    value: &str,
) -> Result<SmokeJoystickAxisSweep, String> {
    let mut parts = value.split(',');
    let port = parts
        .next()
        .ok_or_else(|| invalid_smoke_joystick_axis_sweep_value(value))?;
    let axis = parts
        .next()
        .ok_or_else(|| invalid_smoke_joystick_axis_sweep_value(value))?;
    let start = parts
        .next()
        .ok_or_else(|| invalid_smoke_joystick_axis_sweep_value(value))?;
    let end = parts
        .next()
        .ok_or_else(|| invalid_smoke_joystick_axis_sweep_value(value))?;
    let steps = parts
        .next()
        .ok_or_else(|| invalid_smoke_joystick_axis_sweep_value(value))?;
    let frames = parts
        .next()
        .ok_or_else(|| invalid_smoke_joystick_axis_sweep_value(value))?;
    if parts.next().is_some() {
        return Err(invalid_smoke_joystick_axis_sweep_value(value));
    }

    let port = parse_u8(port, "--smoke-joystick-axis-sweep port")?;
    if !matches!(port, 1 | 2) {
        return Err(format!(
            "invalid --smoke-joystick-axis-sweep port {port}; expected 1 or 2"
        ));
    }
    let steps = parse_u32(steps, "--smoke-joystick-axis-sweep steps")?;
    if steps == 0 {
        return Err("--smoke-joystick-axis-sweep steps must be greater than zero".to_owned());
    }
    let frames = parse_u32(frames, "--smoke-joystick-axis-sweep frames")?;
    if frames == 0 {
        return Err("--smoke-joystick-axis-sweep frames must be greater than zero".to_owned());
    }

    Ok(SmokeJoystickAxisSweep {
        port,
        axis: parse_smoke_joystick_axis(axis)?,
        start: parse_smoke_axis_value(start)?,
        end: parse_smoke_axis_value(end)?,
        steps,
        frames,
    })
}

fn invalid_smoke_joystick_axis_value(value: &str) -> String {
    format!("invalid --smoke-joystick-axis value {value}; expected PORT,AXIS,VALUE,FRAMES")
}

fn invalid_smoke_joystick_axis_sweep_value(value: &str) -> String {
    format!(
        "invalid --smoke-joystick-axis-sweep value {value}; expected PORT,AXIS,START,END,STEPS,FRAMES"
    )
}

fn parse_smoke_joystick_axis(value: &str) -> Result<SmokeJoystickAxis, String> {
    match value.to_ascii_lowercase().as_str() {
        "x" => Ok(SmokeJoystickAxis::X),
        "y" => Ok(SmokeJoystickAxis::Y),
        _ => Err(format!(
            "invalid --smoke-joystick-axis axis {value}; expected x or y"
        )),
    }
}

fn parse_smoke_axis_value(value: &str) -> Result<i16, String> {
    let parsed: f32 = value
        .parse()
        .map_err(|err| format!("invalid --smoke-joystick-axis value {value}: {err}"))?;
    if !parsed.is_finite() || !(-1.0..=1.0).contains(&parsed) {
        return Err(format!(
            "--smoke-joystick-axis value {value} must be a finite number from -1.0 to 1.0"
        ));
    }
    Ok(normalize_axis_value(parsed))
}

fn normalize_axis_value(value: f32) -> i16 {
    let clamped = value.clamp(-1.0, 1.0);
    if clamped <= -1.0 {
        i16::MIN
    } else if clamped >= 1.0 {
        i16::MAX
    } else {
        (clamped * f32::from(i16::MAX)) as i16
    }
}

fn axis_sweep_value(sweep: SmokeJoystickAxisSweep, step: u32) -> i16 {
    if sweep.steps <= 1 {
        return sweep.start;
    }
    let fraction = f64::from(step) / f64::from(sweep.steps - 1);
    let value = f64::from(sweep.start) + (f64::from(sweep.end) - f64::from(sweep.start)) * fraction;
    (value + 0.5).floor() as i16
}

fn run_smoke_matrix(
    cli: &Dragon,
    firmware: &LoadedDragonFirmware,
) -> Result<SmokeMatrixReport, String> {
    let root = cli
        .smoke_root
        .as_deref()
        .ok_or_else(|| "--smoke-root is required".to_owned())?;
    let xroar = xroar_reference_config(cli)?;
    let mut tapes = Vec::new();
    collect_tape_candidates(root, &mut tapes)?;
    tapes.sort();
    if let Some(dir) = &cli.smoke_screenshot_dir {
        fs::create_dir_all(dir)
            .map_err(|err| format!("failed to create {}: {err}", dir.display()))?;
    }
    if let Some(dir) = &cli.smoke_audio_dir {
        fs::create_dir_all(dir)
            .map_err(|err| format!("failed to create {}: {err}", dir.display()))?;
    }
    if let Some(config) = &xroar {
        fs::create_dir_all(&config.output_dir).map_err(|err| {
            format!(
                "failed to create XRoar reference dir {}: {err}",
                config.output_dir.display()
            )
        })?;
    }

    let mut rows = Vec::with_capacity(tapes.len());
    let mut runtime_smokes = 0usize;
    for (index, tape_path) in tapes.iter().enumerate() {
        let screenshot_stem = cli
            .smoke_screenshot_dir
            .as_ref()
            .map(|dir| dir.join(format!("{index:04}-{}", safe_stem(tape_path))));
        let xroar_stem = xroar.as_ref().map(|config| {
            config
                .output_dir
                .join(format!("{index:04}-{}", safe_stem(tape_path)))
        });
        let audio_stem = cli
            .smoke_audio_dir
            .as_ref()
            .map(|dir| dir.join(format!("{index:04}-{}", safe_stem(tape_path))));
        let row = scan_tape_candidate(
            tape_path,
            firmware,
            &mut runtime_smokes,
            RuntimeSmokeOptions {
                run_limit: cli.smoke_run_limit,
                screenshot_stem: screenshot_stem.as_deref(),
                screenshot_format: cli.smoke_screenshot_format,
                audio_stem: audio_stem.as_deref(),
                joystick: &cli.smoke_joystick,
                joystick_axis: &cli.smoke_joystick_axis,
                joystick_axis_sweep: &cli.smoke_joystick_axis_sweep,
                idle_after_start_frames: cli.smoke_idle_after_start,
                xroar: xroar.as_ref(),
                xroar_stem: xroar_stem.as_deref(),
            },
        );
        rows.push(row);
    }

    let mut runtime_skipped: BTreeMap<&'static str, usize> = BTreeMap::new();
    for row in &rows {
        if let Some(reason) = row.runtime_skipped {
            *runtime_skipped.entry(reason).or_default() += 1;
        }
    }

    Ok(SmokeMatrixReport {
        tape_count: rows.len(),
        runtime_smokes,
        runtime_skipped,
        rows,
    })
}

fn run_snapshot_smoke_matrix(
    cli: &Dragon,
    firmware: &LoadedDragonFirmware,
) -> Result<SnapshotSmokeMatrixReport, String> {
    let root = cli
        .snapshot_smoke_root
        .as_deref()
        .ok_or_else(|| "--snapshot-smoke-root is required".to_owned())?;
    if cli.xroar_bin.is_some() || cli.xroar_reference_dir.is_some() {
        return Err(
            "--snapshot-smoke-root does not support XRoar references: they need the Dragon 32 low-level machine, which this emulator does not have"
                .to_owned(),
        );
    }
    let mut snapshots = Vec::new();
    collect_snapshot_candidates(root, &mut snapshots)?;
    snapshots.sort();
    if let Some(dir) = &cli.smoke_screenshot_dir {
        fs::create_dir_all(dir)
            .map_err(|err| format!("failed to create {}: {err}", dir.display()))?;
    }

    let mut rows = Vec::with_capacity(snapshots.len());
    let mut runtime_smokes = 0usize;
    for (index, snapshot_path) in snapshots.iter().enumerate() {
        let screenshot_path = cli
            .smoke_screenshot_dir
            .as_ref()
            .map(|dir| dir.join(format!("{index:04}-{}.png", safe_stem(snapshot_path))));
        let row = scan_snapshot_candidate(
            snapshot_path,
            firmware,
            &mut runtime_smokes,
            SnapshotSmokeOptions {
                run_limit: cli.smoke_run_limit,
                screenshot_path: screenshot_path.as_deref(),
                screenshot_format: cli.smoke_screenshot_format,
                cycle_limit: cli.cycles,
            },
        );
        rows.push(row);
    }

    Ok(SnapshotSmokeMatrixReport {
        snapshot_count: rows.len(),
        runtime_smokes,
        rows,
    })
}

fn run_bin_smoke_matrix(
    cli: &Dragon,
    firmware: &LoadedDragonFirmware,
) -> Result<BinSmokeMatrixReport, String> {
    let root = cli
        .bin_smoke_root
        .as_deref()
        .ok_or_else(|| "--bin-smoke-root is required".to_owned())?;
    let mut programs = Vec::new();
    collect_bin_candidates(root, &mut programs)?;
    programs.sort();
    if let Some(dir) = &cli.smoke_screenshot_dir {
        fs::create_dir_all(dir)
            .map_err(|err| format!("failed to create {}: {err}", dir.display()))?;
    }

    let mut rows = Vec::with_capacity(programs.len());
    let mut runtime_smokes = 0usize;
    for (index, program_path) in programs.iter().enumerate() {
        let screenshot_path = cli
            .smoke_screenshot_dir
            .as_ref()
            .map(|dir| dir.join(format!("{index:04}-{}.png", safe_stem(program_path))));
        let row = scan_bin_candidate(
            program_path,
            firmware,
            &mut runtime_smokes,
            BinSmokeOptions {
                run_limit: cli.smoke_run_limit,
                screenshot_path: screenshot_path.as_deref(),
                screenshot_format: cli.smoke_screenshot_format,
                cycle_limit: cli.cycles,
            },
        );
        rows.push(row);
    }

    Ok(BinSmokeMatrixReport {
        program_count: rows.len(),
        runtime_smokes,
        rows,
    })
}

fn run_disk_smoke_matrix(
    cli: &Dragon,
    firmware: &LoadedDragonFirmware,
) -> Result<DiskSmokeMatrixReport, String> {
    let root = cli
        .disk_smoke_root
        .as_deref()
        .ok_or_else(|| "--disk-smoke-root is required".to_owned())?;
    let mut disks = Vec::new();
    collect_disk_candidates(root, &mut disks)?;
    disks.sort();
    if let Some(dir) = &cli.smoke_screenshot_dir {
        fs::create_dir_all(dir)
            .map_err(|err| format!("failed to create {}: {err}", dir.display()))?;
    }

    let mut rows = Vec::with_capacity(disks.len());
    let mut runtime_smokes = 0usize;
    for (index, disk_path) in disks.iter().enumerate() {
        let screenshot_path = cli
            .smoke_screenshot_dir
            .as_ref()
            .map(|dir| dir.join(format!("{index:04}-{}.png", safe_stem(disk_path))));
        let row = scan_disk_candidate(
            disk_path,
            cli,
            firmware,
            &mut runtime_smokes,
            DiskSmokeOptions {
                run_limit: cli.smoke_run_limit,
                screenshot_path: screenshot_path.as_deref(),
                screenshot_format: cli.smoke_screenshot_format,
                cycle_limit: cli.cycles,
            },
        );
        rows.push(row);
    }

    Ok(DiskSmokeMatrixReport {
        disk_count: rows.len(),
        runtime_smokes,
        rows,
    })
}

fn xroar_reference_config(cli: &Dragon) -> Result<Option<XroarReferenceConfig>, String> {
    match (&cli.xroar_bin, &cli.xroar_reference_dir) {
        (None, None) => Ok(None),
        (Some(bin), Some(output_dir)) => Ok(Some(XroarReferenceConfig {
            bin: bin.clone(),
            output_dir: output_dir.clone(),
            motoroff: cli.xroar_motoroff,
            settle_seconds: cli.xroar_settle_seconds,
            timeout_seconds: cli.xroar_timeout_seconds,
        })),
        (Some(_), None) => Err("--xroar-reference-dir is required with --xroar-bin".to_owned()),
        (None, Some(_)) => Err("--xroar-bin is required with --xroar-reference-dir".to_owned()),
    }
}

fn collect_snapshot_candidates(path: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    if path.is_file() {
        if is_snapshot_candidate_path(path) {
            out.push(path.to_owned());
        }
        return Ok(());
    }

    for entry in
        fs::read_dir(path).map_err(|err| format!("failed to read {}: {err}", path.display()))?
    {
        let entry =
            entry.map_err(|err| format!("failed to read entry under {}: {err}", path.display()))?;
        collect_snapshot_candidates(&entry.path(), out)?;
    }
    Ok(())
}

fn collect_tape_candidates(path: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    if path.is_file() {
        if is_tape_candidate_path(path) {
            out.push(path.to_owned());
        }
        return Ok(());
    }

    for entry in
        fs::read_dir(path).map_err(|err| format!("failed to read {}: {err}", path.display()))?
    {
        let entry =
            entry.map_err(|err| format!("failed to read entry under {}: {err}", path.display()))?;
        collect_tape_candidates(&entry.path(), out)?;
    }
    Ok(())
}

fn collect_bin_candidates(path: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    if path.is_file() {
        if is_bin_candidate_path(path) {
            out.push(path.to_owned());
        }
        return Ok(());
    }

    for entry in
        fs::read_dir(path).map_err(|err| format!("failed to read {}: {err}", path.display()))?
    {
        let entry =
            entry.map_err(|err| format!("failed to read entry under {}: {err}", path.display()))?;
        collect_bin_candidates(&entry.path(), out)?;
    }
    Ok(())
}

fn collect_disk_candidates(path: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    if path.is_file() {
        if is_disk_candidate_path(path) {
            out.push(path.to_owned());
        }
        return Ok(());
    }

    for entry in
        fs::read_dir(path).map_err(|err| format!("failed to read {}: {err}", path.display()))?
    {
        let entry =
            entry.map_err(|err| format!("failed to read entry under {}: {err}", path.display()))?;
        collect_disk_candidates(&entry.path(), out)?;
    }
    Ok(())
}

fn is_snapshot_candidate_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| matches_ignore_ascii_case(ext, &["pak", "zip"]))
}

fn is_tape_candidate_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| matches_ignore_ascii_case(ext, &["cas", "zip"]))
}

fn is_bin_candidate_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| matches_ignore_ascii_case(ext, &["bin", "zip"]))
}

fn is_disk_candidate_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| matches_ignore_ascii_case(ext, &["vdk", "zip"]))
}

fn scan_disk_candidate(
    path: &Path,
    cli: &Dragon,
    firmware: &LoadedDragonFirmware,
    runtime_smokes: &mut usize,
    smoke: DiskSmokeOptions<'_>,
) -> DiskSmokeRow {
    let loaded = match read_media_asset(path, MediaKind::Disk) {
        Ok(loaded) => loaded,
        Err(err) => {
            return DiskSmokeRow {
                path: path.display().to_string(),
                archive_member: None,
                parse_status: "read-error".to_owned(),
                tracks: None,
                sides: None,
                sectors_per_track: None,
                sector_size: None,
                directory_entries: None,
                directory: None,
                runtime: None,
                error: Some(err.to_string()),
            };
        }
    };

    let disk = match parse_vdk(&loaded.bytes) {
        Ok(disk) => disk,
        Err(err) => {
            return DiskSmokeRow {
                path: path.display().to_string(),
                archive_member: loaded.archive_member,
                parse_status: "parse-error".to_owned(),
                tracks: None,
                sides: None,
                sectors_per_track: None,
                sector_size: None,
                directory_entries: None,
                directory: None,
                runtime: None,
                error: Some(err.to_string()),
            };
        }
    };
    let directory = dragon_dos_directory_entries(&disk);
    let launch_command = cli
        .disk_smoke_launch
        .then(|| choose_dragon_dos_launch_command(path, &directory));

    let runtime = if *runtime_smokes < smoke.run_limit {
        *runtime_smokes += 1;
        Some(match launch_command {
            Some(Some(command)) => {
                run_disk_command_smoke(cli, firmware, &loaded.bytes, &command, true, smoke)
            }
            Some(None) => failed_disk_runtime_smoke(
                "no BASIC or BIN DragonDOS launch candidate was found".to_owned(),
                "AUTO".to_owned(),
                DiskSmokeClassification::NoLaunchCandidate,
            ),
            None => run_disk_command_smoke(cli, firmware, &loaded.bytes, "DIR", false, smoke),
        })
    } else {
        None
    };

    DiskSmokeRow {
        path: path.display().to_string(),
        archive_member: loaded.archive_member,
        parse_status: "ok".to_owned(),
        tracks: Some(disk.tracks),
        sides: Some(disk.sides),
        sectors_per_track: Some(disk.sectors_per_track),
        sector_size: Some(disk.sector_size),
        directory_entries: Some(directory.len()),
        directory: Some(directory),
        runtime,
        error: None,
    }
}

fn run_disk_command_smoke(
    cli: &Dragon,
    firmware: &LoadedDragonFirmware,
    disk_bytes: &[u8],
    command: &str,
    launch: bool,
    smoke: DiskSmokeOptions<'_>,
) -> DiskRuntimeSmoke {
    match run_disk_command_smoke_inner(cli, firmware, disk_bytes, command, launch, smoke) {
        Ok(smoke) => smoke,
        Err(error) => {
            failed_disk_runtime_smoke(error, command.to_owned(), DiskSmokeClassification::Error)
        }
    }
}

fn run_disk_command_smoke_inner(
    cli: &Dragon,
    firmware: &LoadedDragonFirmware,
    disk_bytes: &[u8],
    command: &str,
    launch: bool,
    smoke: DiskSmokeOptions<'_>,
) -> Result<DiskRuntimeSmoke, String> {
    let cart_path = cli
        .cart
        .as_deref()
        .ok_or_else(|| "--disk-smoke-root requires --cart PATH for the DragonDOS ROM".to_owned())?;
    let cart_bytes = read_media_asset(cart_path, MediaKind::Cartridge)
        .map_err(|err| {
            format!(
                "failed to load DragonDOS cartridge {}: {err}",
                cart_path.display()
            )
        })?
        .bytes;

    let mut session = runtime_session(firmware)?;
    let mut media = MediaSet::new();
    media.push(MediaImage::new(
        "cartridge-1",
        MediaKind::Cartridge,
        &cart_bytes,
    ));
    media.push(MediaImage::new("drive-1", MediaKind::Disk, disk_bytes));
    session
        .load_media(&media)
        .map_err(|err| format!("failed to load DragonDOS runtime media: {err}"))?;
    session
        .wait_for_boot(TYPED_COMMAND_BOOT_FRAME_BUDGET)
        .map_err(|err| format!("DragonDOS runtime did not report boot after media load: {err}"))?;
    session
        .run_frames(TYPED_COMMAND_POST_BOOT_SETTLE_FRAMES)
        .map_err(|err| format!("DragonDOS runtime did not idle after boot: {err}"))?;

    let mut trace_collector = RecentTraceCollector::new(64, 512);
    let mut result = None;
    let commands: Vec<_> = command
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if commands.is_empty() {
        return Err("DragonDOS smoke command is empty".to_owned());
    }
    for command in commands {
        type_basic_command_with_trace(&mut session, command, &mut trace_collector)?;
        result = Some(
            session
                .run_frames_with_trace_sink(
                    frames_for_cycles(smoke.cycle_limit),
                    &mut trace_collector,
                )
                .map_err(|err| {
                    format!("runtime failed after typing DragonDOS command {command:?}: {err}")
                })?,
        );
    }
    let result = result.ok_or_else(|| "DragonDOS smoke command did not run".to_owned())?;
    let state = runtime_smoke_state(&session)?;
    let screenshot = write_runtime_screenshot(
        smoke.screenshot_path,
        smoke.screenshot_format,
        &session,
        &state.diagnostic_png,
    )?;
    let disk_trace_count = trace_collector.disk_entries.len();
    let classification = classify_disk_smoke(
        launch,
        &state.screen_text,
        disk_trace_count,
        state.distinct_colors,
        state.non_background_pixels,
    );

    Ok(DiskRuntimeSmoke {
        classification,
        command: command.to_owned(),
        stop_reason: format_runtime_stop_reason(result.stop_reason),
        cycles: state.cycles,
        instructions: state.instructions,
        pc: state.pc,
        text_screen_base: state.text_screen_base,
        distinct_colors: state.distinct_colors,
        non_background_pixels: state.non_background_pixels,
        screen_text: state.screen_text,
        disk_trace_count,
        screenshot,
        trace_signature: runtime_trace_signature(
            state.cycles,
            state.pc,
            &state.framebuffer,
            &state.screen_text_for_hash,
        ),
        error: None,
    })
}

fn failed_disk_runtime_smoke(
    error: String,
    command: String,
    classification: DiskSmokeClassification,
) -> DiskRuntimeSmoke {
    DiskRuntimeSmoke {
        classification,
        command,
        stop_reason: "error".to_owned(),
        cycles: 0,
        instructions: 0,
        pc: 0,
        text_screen_base: 0,
        distinct_colors: 0,
        non_background_pixels: 0,
        screen_text: Vec::new(),
        disk_trace_count: 0,
        screenshot: None,
        trace_signature: runtime_trace_signature(0, 0, &[], &[]),
        error: Some(error),
    }
}

fn classify_disk_smoke(
    launch: bool,
    screen_text: &[String],
    disk_trace_count: usize,
    distinct_colors: usize,
    non_background_pixels: usize,
) -> DiskSmokeClassification {
    if launch && screen_text.iter().any(|line| line.contains("ERROR")) {
        return DiskSmokeClassification::LaunchError;
    }
    if disk_trace_count == 0 {
        return DiskSmokeClassification::NoDiskAccess;
    }
    if launch {
        let visible = distinct_colors > 1 && non_background_pixels > 0;
        return if visible {
            DiskSmokeClassification::LaunchVisible
        } else {
            DiskSmokeClassification::LaunchBlank
        };
    }
    if screen_text.iter().any(|line| line.contains("FREE BYTES")) {
        return DiskSmokeClassification::DirectoryVisible;
    }
    DiskSmokeClassification::DirectoryError
}

fn dragon_dos_directory_entries(disk: &DragonDiskImage) -> Vec<DragonDosDirectoryEntrySummary> {
    let sector_size = usize::from(disk.sector_size);
    let mut entries = Vec::new();
    for sector in disk.data().chunks_exact(sector_size) {
        for base in [0usize, 1, 11] {
            collect_directory_entries_in_sector_layout(sector, base, &mut entries);
        }
    }
    entries
}

fn collect_directory_entries_in_sector_layout(
    sector: &[u8],
    base: usize,
    entries: &mut Vec<DragonDosDirectoryEntrySummary>,
) {
    for entry in 0..10 {
        let offset = base + entry * 25;
        let Some(raw_entry) = sector.get(offset..offset + 25) else {
            continue;
        };
        let Some(entry) = dragon_dos_directory_entry(raw_entry) else {
            continue;
        };
        if !entries.contains(&entry) {
            entries.push(entry);
        }
    }
}

fn dragon_dos_directory_entry(entry: &[u8]) -> Option<DragonDosDirectoryEntrySummary> {
    let name = entry.get(0..8)?;
    let extension = entry.get(8..11)?;
    if entry.get(11).copied()? > 0x01 || !is_plausible_dragon_dos_directory_entry(name, extension) {
        return None;
    }
    Some(DragonDosDirectoryEntrySummary {
        name: dragon_dos_field_to_string(name),
        extension: dragon_dos_field_to_string(extension),
    })
}

fn choose_dragon_dos_launch_command(
    media_path: &Path,
    entries: &[DragonDosDirectoryEntrySummary],
) -> Option<String> {
    choose_dragon_dos_media_matched_binary(media_path, entries)
        .map(|entry| format!("LOAD\"{}.BIN\":EXEC", entry.name))
        .or_else(|| {
            entries
                .iter()
                .find(|entry| entry.extension == "BAS")
                .map(|entry| format!("RUN\"{}\"", entry.name))
        })
        .or_else(|| {
            entries
                .iter()
                .find(|entry| entry.extension == "BIN")
                .map(|entry| format!("LOAD\"{}.BIN\":EXEC", entry.name))
        })
}

fn choose_dragon_dos_media_matched_binary<'a>(
    media_path: &Path,
    entries: &'a [DragonDosDirectoryEntrySummary],
) -> Option<&'a DragonDosDirectoryEntrySummary> {
    let media_tokens = dragon_dos_media_title_tokens(media_path);
    if media_tokens.is_empty() {
        return None;
    }
    entries.iter().find(|entry| {
        entry.extension == "BIN" && dragon_dos_name_matches_title(&entry.name, &media_tokens)
    })
}

fn dragon_dos_media_title_tokens(media_path: &Path) -> Vec<String> {
    let title = media_path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default()
        .split_once(" (")
        .map_or_else(
            || {
                media_path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or_default()
            },
            |(title, _)| title,
        );
    title
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|token| token.len() >= 4)
        .map(|token| token.to_ascii_uppercase())
        .collect()
}

fn dragon_dos_name_matches_title(name: &str, media_tokens: &[String]) -> bool {
    let name = name.to_ascii_uppercase();
    media_tokens.iter().any(|token| {
        name == *token
            || name.contains(token)
            || token.contains(&name)
            || token.get(..4).is_some_and(|prefix| name.contains(prefix))
    })
}

fn dragon_dos_field_to_string(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .rposition(|byte| !matches!(*byte, 0x00 | b' '))
        .map_or(0, |index| index + 1);
    String::from_utf8_lossy(&bytes[..end]).to_string()
}

fn is_plausible_dragon_dos_directory_entry(name: &[u8], extension: &[u8]) -> bool {
    let Some((&first_name, rest_name)) = name.split_first() else {
        return false;
    };
    if matches!(first_name, 0x00 | 0xff) || !is_dragon_dos_name_byte(first_name) {
        return false;
    }
    rest_name.iter().all(|&byte| {
        matches!(byte, 0x00 | b' ')
            || (is_dragon_dos_name_byte(byte) && !matches!(byte, b'.' | b',' | b'/'))
    }) && extension
        .iter()
        .all(|&byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

fn is_dragon_dos_name_byte(byte: u8) -> bool {
    byte.is_ascii_uppercase()
        || byte.is_ascii_digit()
        || matches!(
            byte,
            b' ' | b'!' | b'"' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'(' | b')' | b'+' | b'-'
        )
}

fn scan_bin_candidate(
    path: &Path,
    firmware: &LoadedDragonFirmware,
    runtime_smokes: &mut usize,
    smoke: BinSmokeOptions<'_>,
) -> BinSmokeRow {
    let loaded = match read_media_asset(path, MediaKind::Program) {
        Ok(loaded) => loaded,
        Err(err) => {
            return BinSmokeRow {
                path: path.display().to_string(),
                archive_member: None,
                parse_status: "read-error".to_owned(),
                file_type: None,
                load_address: None,
                exec_address: None,
                len: None,
                runtime: None,
                error: Some(err.to_string()),
            };
        }
    };

    let program = match parse_dragon_bin(&loaded.bytes) {
        Ok(program) => program,
        Err(err) => {
            return BinSmokeRow {
                path: path.display().to_string(),
                archive_member: loaded.archive_member,
                parse_status: "parse-error".to_owned(),
                file_type: None,
                load_address: None,
                exec_address: None,
                len: None,
                runtime: None,
                error: Some(err.to_string()),
            };
        }
    };

    let runtime = if *runtime_smokes < smoke.run_limit {
        *runtime_smokes += 1;
        Some(run_bin_smoke_runtime(firmware, &loaded.bytes, smoke))
    } else {
        None
    };

    BinSmokeRow {
        path: path.display().to_string(),
        archive_member: loaded.archive_member,
        parse_status: "ok".to_owned(),
        file_type: Some(program.file_type),
        load_address: Some(program.load_address),
        exec_address: Some(program.exec_address),
        len: Some(program.payload.len()),
        runtime,
        error: None,
    }
}

fn scan_snapshot_candidate(
    path: &Path,
    firmware: &LoadedDragonFirmware,
    runtime_smokes: &mut usize,
    smoke: SnapshotSmokeOptions<'_>,
) -> SnapshotSmokeRow {
    let loaded = match read_media_asset(path, MediaKind::Snapshot) {
        Ok(loaded) => loaded,
        Err(err) => {
            return SnapshotSmokeRow {
                path: path.display().to_string(),
                archive_member: None,
                parse_status: "read-error".to_owned(),
                runtime: None,
                error: Some(err.to_string()),
            };
        }
    };

    let snapshot = match parse_pcdragon_snapshot(&loaded.bytes) {
        Ok(snapshot) => snapshot,
        Err(err) => {
            return SnapshotSmokeRow {
                path: path.display().to_string(),
                archive_member: loaded.archive_member,
                parse_status: "parse-error".to_owned(),
                runtime: None,
                error: Some(err.to_string()),
            };
        }
    };

    let runtime = if *runtime_smokes < smoke.run_limit {
        *runtime_smokes += 1;
        Some(run_snapshot_smoke_runtime(
            firmware,
            &loaded.bytes,
            &snapshot,
            smoke,
        ))
    } else {
        None
    };

    SnapshotSmokeRow {
        path: path.display().to_string(),
        archive_member: loaded.archive_member,
        parse_status: "ok".to_owned(),
        runtime,
        error: None,
    }
}

fn run_snapshot_smoke_runtime(
    firmware: &LoadedDragonFirmware,
    snapshot_bytes: &[u8],
    snapshot: &PcDragonSnapshot,
    smoke: SnapshotSmokeOptions<'_>,
) -> SnapshotRuntimeSmoke {
    match run_snapshot_smoke_runtime_inner(firmware, snapshot_bytes, snapshot, smoke) {
        Ok(smoke) => smoke,
        Err(error) => failed_snapshot_runtime_smoke(snapshot, error),
    }
}

fn run_snapshot_smoke_runtime_inner(
    firmware: &LoadedDragonFirmware,
    snapshot_bytes: &[u8],
    snapshot: &PcDragonSnapshot,
    smoke: SnapshotSmokeOptions<'_>,
) -> Result<SnapshotRuntimeSmoke, String> {
    let mut session = runtime_session(firmware)?;
    let mut media = MediaSet::new();
    media.push(MediaImage::new(
        "snapshot-1",
        MediaKind::Snapshot,
        snapshot_bytes,
    ));
    session
        .load_media(&media)
        .map_err(|err| format!("failed to load snapshot into runtime: {err}"))?;
    let target = session.time().saturating_add(smoke.cycle_limit);
    let result = session
        .run_until(target)
        .map_err(|err| format!("snapshot runtime failed: {err}"))?;
    runtime_snapshot_smoke_from_session(&session, result.stop_reason, snapshot, smoke)
}

fn failed_snapshot_runtime_smoke(
    snapshot: &PcDragonSnapshot,
    error: String,
) -> SnapshotRuntimeSmoke {
    SnapshotRuntimeSmoke {
        classification: SnapshotSmokeClassification::Error,
        stop_reason: "error".to_owned(),
        cycles: 0,
        instructions: 0,
        pc: snapshot.registers.pc,
        load_address: snapshot.load_address,
        ram_len: snapshot.ram.len(),
        text_screen_base: 0,
        distinct_colors: 0,
        non_background_pixels: 0,
        screen_text: Vec::new(),
        screenshot: None,
        screenshot_cycles: None,
        screenshot_master_ticks: None,
        screenshot_frame_phase_cycles: None,
        video_phase: runtime_video_phase_summary(),
        trace_signature: runtime_trace_signature(0, 0, &[], &[]),
        xroar_reference_screenshot: None,
        xroar_reference_settle_seconds: None,
        xroar_reference_trap_pc: None,
        xroar_reference_trap_count: None,
        xroar_reference_error: None,
        xroar_reference_comparison: None,
        xroar_reference_comparison_error: None,
        vdg_trace: None,
        error: Some(error),
    }
}

fn run_bin_smoke_runtime(
    firmware: &LoadedDragonFirmware,
    program_bytes: &[u8],
    smoke: BinSmokeOptions<'_>,
) -> BinRuntimeSmoke {
    match run_bin_smoke_runtime_inner(firmware, program_bytes, smoke) {
        Ok(smoke) => smoke,
        Err(error) => failed_bin_runtime_smoke(error),
    }
}

fn run_bin_smoke_runtime_inner(
    firmware: &LoadedDragonFirmware,
    program_bytes: &[u8],
    smoke: BinSmokeOptions<'_>,
) -> Result<BinRuntimeSmoke, String> {
    let mut session = runtime_session(firmware)?;
    let mut media = MediaSet::new();
    media.push(MediaImage::new(
        "program-1",
        MediaKind::Program,
        program_bytes,
    ));
    session
        .load_media(&media)
        .map_err(|err| format!("failed to load program into runtime: {err}"))?;
    let target = session.time().saturating_add(smoke.cycle_limit);
    let result = session
        .run_until(target)
        .map_err(|err| format!("program runtime failed: {err}"))?;
    runtime_bin_smoke_from_session(&session, result.stop_reason, smoke)
}

fn failed_bin_runtime_smoke(error: String) -> BinRuntimeSmoke {
    BinRuntimeSmoke {
        classification: SnapshotSmokeClassification::Error,
        stop_reason: "error".to_owned(),
        cycles: 0,
        instructions: 0,
        pc: 0,
        text_screen_base: 0,
        distinct_colors: 0,
        non_background_pixels: 0,
        screen_text: Vec::new(),
        screenshot: None,
        screenshot_cycles: None,
        screenshot_master_ticks: None,
        screenshot_frame_phase_cycles: None,
        video_phase: runtime_video_phase_summary(),
        trace_signature: runtime_trace_signature(0, 0, &[], &[]),
        vdg_trace: None,
        error: Some(error),
    }
}

fn runtime_snapshot_smoke_from_session(
    session: &HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    stop_reason: RuntimeStopReason,
    snapshot: &PcDragonSnapshot,
    smoke: SnapshotSmokeOptions<'_>,
) -> Result<SnapshotRuntimeSmoke, String> {
    let state = runtime_smoke_state(session)?;
    let screenshot = write_runtime_screenshot(
        smoke.screenshot_path,
        smoke.screenshot_format,
        session,
        &state.diagnostic_png,
    )?;
    let classification = classify_snapshot_smoke(
        runtime_stop_reason(stop_reason),
        state.distinct_colors,
        state.non_background_pixels,
    );

    Ok(SnapshotRuntimeSmoke {
        classification,
        stop_reason: format_runtime_stop_reason(stop_reason),
        cycles: state.cycles,
        instructions: state.instructions,
        pc: state.pc,
        load_address: snapshot.load_address,
        ram_len: snapshot.ram.len(),
        text_screen_base: state.text_screen_base,
        distinct_colors: state.distinct_colors,
        non_background_pixels: state.non_background_pixels,
        screen_text: state.screen_text,
        screenshot,
        screenshot_cycles: Some(state.cycles),
        screenshot_master_ticks: None,
        screenshot_frame_phase_cycles: None,
        video_phase: runtime_video_phase_summary(),
        trace_signature: runtime_trace_signature(
            state.cycles,
            state.pc,
            &state.framebuffer,
            &state.screen_text_for_hash,
        ),
        xroar_reference_screenshot: None,
        xroar_reference_settle_seconds: None,
        xroar_reference_trap_pc: None,
        xroar_reference_trap_count: None,
        xroar_reference_error: None,
        xroar_reference_comparison: None,
        xroar_reference_comparison_error: None,
        vdg_trace: None,
        error: None,
    })
}

fn runtime_bin_smoke_from_session(
    session: &HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    stop_reason: RuntimeStopReason,
    smoke: BinSmokeOptions<'_>,
) -> Result<BinRuntimeSmoke, String> {
    let state = runtime_smoke_state(session)?;
    let screenshot = write_runtime_screenshot(
        smoke.screenshot_path,
        smoke.screenshot_format,
        session,
        &state.diagnostic_png,
    )?;
    let classification = classify_snapshot_smoke(
        runtime_stop_reason(stop_reason),
        state.distinct_colors,
        state.non_background_pixels,
    );

    Ok(BinRuntimeSmoke {
        classification,
        stop_reason: format_runtime_stop_reason(stop_reason),
        cycles: state.cycles,
        instructions: state.instructions,
        pc: state.pc,
        text_screen_base: state.text_screen_base,
        distinct_colors: state.distinct_colors,
        non_background_pixels: state.non_background_pixels,
        screen_text: state.screen_text,
        screenshot,
        screenshot_cycles: Some(state.cycles),
        screenshot_master_ticks: None,
        screenshot_frame_phase_cycles: None,
        video_phase: runtime_video_phase_summary(),
        trace_signature: runtime_trace_signature(
            state.cycles,
            state.pc,
            &state.framebuffer,
            &state.screen_text_for_hash,
        ),
        vdg_trace: None,
        error: None,
    })
}

struct RuntimeSmokeState {
    cycles: u64,
    instructions: u64,
    pc: u16,
    text_screen_base: u16,
    distinct_colors: usize,
    non_background_pixels: usize,
    screen_text: Vec<String>,
    screen_text_for_hash: Vec<String>,
    framebuffer: Vec<u32>,
    diagnostic_png: Vec<u8>,
}

struct TypedCommandReport {
    command: String,
    boot_frames: u32,
    boot_reason: String,
    frames_after_command: u32,
    cycles: u64,
    instructions: u64,
    pc: u16,
    text_screen_base: u16,
    screen_text: Vec<String>,
    screenshot_png: Vec<u8>,
    disk_vdk: Option<Vec<u8>>,
    device_traces: Vec<String>,
    disk_traces: Vec<String>,
    interrupt_traces: Vec<String>,
}

#[derive(Default)]
struct RecentTraceCollector {
    entries: Vec<String>,
    disk_entries: Vec<String>,
    interrupt_entries: Vec<String>,
    limit: usize,
    disk_limit: usize,
}

impl RecentTraceCollector {
    fn new(limit: usize, disk_limit: usize) -> Self {
        Self {
            entries: Vec::new(),
            disk_entries: Vec::new(),
            interrupt_entries: Vec::new(),
            limit,
            disk_limit,
        }
    }
}

impl TraceSink for RecentTraceCollector {
    fn push_trace(&mut self, event: TraceEvent<'_>) -> Result<(), MachineError> {
        match event.kind.as_ref() {
            "device_access" => {
                let payload = String::from_utf8_lossy(event.payload);
                self.entries
                    .push(format!("{} {}", event.timestamp.0, payload));
                if self.entries.len() > self.limit {
                    self.entries.remove(0);
                }
                if payload.contains(r#""device":"DiskController""#) {
                    self.disk_entries
                        .push(format!("{} {}", event.timestamp.0, payload));
                    if self.disk_entries.len() > self.disk_limit {
                        self.disk_entries.remove(0);
                    }
                }
            }
            "interrupt_accept" | "interrupt_line" => {
                let payload = String::from_utf8_lossy(event.payload);
                self.interrupt_entries
                    .push(format!("{} {}", event.timestamp.0, payload));
                if self.interrupt_entries.len() > self.limit {
                    self.interrupt_entries.remove(0);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn run_typed_command(
    cli: &Dragon,
    firmware: &LoadedDragonFirmware,
    command: &str,
) -> Result<TypedCommandReport, String> {
    let mut session = runtime_session(firmware)?;
    let mut cart_bytes = None;
    let mut disk_bytes = None;
    let mut program_bytes = None;
    let mut snapshot_bytes = None;

    if let Some(path) = &cli.cart {
        cart_bytes = Some(
            read_media_asset(path, MediaKind::Cartridge)
                .map_err(|err| {
                    format!("failed to load Dragon cartridge {}: {err}", path.display())
                })?
                .bytes,
        );
    }
    if let Some(path) = &cli.disk {
        disk_bytes = Some(
            read_media_asset(path, MediaKind::Disk)
                .map_err(|err| format!("failed to load Dragon disk {}: {err}", path.display()))?
                .bytes,
        );
    }
    if let Some(path) = &cli.bin {
        program_bytes = Some(
            read_media_asset(path, MediaKind::Program)
                .map_err(|err| format!("failed to load Dragon program {}: {err}", path.display()))?
                .bytes,
        );
    }
    if let Some(path) = &cli.snapshot {
        snapshot_bytes = Some(
            read_media_asset(path, MediaKind::Snapshot)
                .map_err(|err| format!("failed to load Dragon snapshot {}: {err}", path.display()))?
                .bytes,
        );
    }

    let mut media = MediaSet::new();
    if let Some(bytes) = &cart_bytes {
        media.push(MediaImage::new("cartridge-1", MediaKind::Cartridge, bytes));
    }
    if let Some(bytes) = &disk_bytes {
        media.push(MediaImage::new("drive-1", MediaKind::Disk, bytes));
    }
    if let Some(bytes) = &program_bytes {
        media.push(MediaImage::new("program-1", MediaKind::Program, bytes));
    }
    if let Some(bytes) = &snapshot_bytes {
        media.push(MediaImage::new("snapshot-1", MediaKind::Snapshot, bytes));
    }
    if !media.is_empty() {
        session
            .load_media(&media)
            .map_err(|err| format!("failed to load runtime media: {err}"))?;
    }

    let boot = session
        .wait_for_boot(TYPED_COMMAND_BOOT_FRAME_BUDGET)
        .map_err(|err| format!("Dragon runtime did not report boot after media load: {err}"))?;
    session
        .run_frames(TYPED_COMMAND_POST_BOOT_SETTLE_FRAMES)
        .map_err(|err| format!("Dragon runtime did not idle after boot: {err}"))?;
    let frames_after_command = frames_for_cycles(cli.cycles);
    let mut trace_collector = RecentTraceCollector::new(64, 512);
    type_basic_command_with_trace(&mut session, command, &mut trace_collector)?;
    session
        .run_frames_with_trace_sink(frames_after_command, &mut trace_collector)
        .map_err(|err| format!("runtime failed after typing command {command:?}: {err}"))?;
    let screenshot_png = session
        .screenshot_png_bytes()
        .map_err(|err| format!("failed to capture typed-command screenshot: {err}"))?;
    let disk_vdk = cli
        .disk_output
        .is_some()
        .then(|| session.machine().export_drive_vdk(0))
        .flatten();

    Ok(TypedCommandReport {
        command: command.to_owned(),
        boot_frames: boot.frames,
        boot_reason: boot.reason,
        frames_after_command,
        cycles: query_u64(&session, "cpu.cycles")?,
        instructions: query_u64(&session, "cpu.instructions")?,
        pc: query_u16(&session, "cpu.pc")?,
        text_screen_base: query_u16(&session, "text.base")?,
        screen_text: screen_text_lines(&session)?,
        screenshot_png,
        disk_vdk,
        device_traces: trace_collector.entries,
        disk_traces: trace_collector.disk_entries,
        interrupt_traces: trace_collector.interrupt_entries,
    })
}

fn print_typed_command_report(report: &TypedCommandReport) {
    println!("dragon typed-command summary");
    println!("command: {}", report.command);
    println!(
        "boot: reason={} frames={}",
        report.boot_reason, report.boot_frames
    );
    println!("frames after command: {}", report.frames_after_command);
    println!("cycles: {}", report.cycles);
    println!("instructions: {}", report.instructions);
    println!("pc: ${:04X}", report.pc);
    println!("text screen base: ${:04X}", report.text_screen_base);
    println!("text screen:");
    for line in &report.screen_text {
        println!("  |{line}|");
    }
    if !report.device_traces.is_empty() {
        println!("device traces:");
        for trace in &report.device_traces {
            println!("  {trace}");
        }
    }
    if !report.disk_traces.is_empty() {
        println!("disk traces:");
        for trace in &report.disk_traces {
            println!("  {trace}");
        }
    }
    if !report.interrupt_traces.is_empty() {
        println!("interrupt traces:");
        for trace in &report.interrupt_traces {
            println!("  {trace}");
        }
    }
}

fn frames_for_cycles(cycles: u64) -> u32 {
    let frames = cycles.div_ceil(DRAGON_FRAME_CYCLES);
    u32::try_from(frames.max(1)).unwrap_or(u32::MAX)
}

fn runtime_smoke_state(
    session: &HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
) -> Result<RuntimeSmokeState, String> {
    let framebuffer = runtime_framebuffer_argb(session)?;
    let (distinct_colors, non_background_pixels) = framebuffer_stats(&framebuffer);
    let screen_text = screen_text_lines(session)?;
    let diagnostic_png = session
        .screenshot_png_bytes()
        .map_err(|err| format!("failed to capture runtime smoke screenshot: {err}"))?;

    Ok(RuntimeSmokeState {
        cycles: query_u64(session, "cpu.cycles")?,
        instructions: query_u64(session, "cpu.instructions")?,
        pc: query_u16(session, "cpu.pc")?,
        text_screen_base: query_u16(session, "text.base")?,
        distinct_colors,
        non_background_pixels,
        screen_text_for_hash: screen_text.clone(),
        screen_text,
        framebuffer,
        diagnostic_png,
    })
}

fn runtime_framebuffer_argb(
    session: &HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
) -> Result<Vec<u32>, String> {
    let frame = session
        .latest_frame()
        .ok_or_else(|| "runtime smoke did not emit a frame".to_owned())?;
    let rgba = frame
        .rgba_pixels()
        .map_err(|err| format!("failed to read runtime frame pixels: {err}"))?;
    let mut pixels = Vec::with_capacity(rgba.len() / 4);
    for chunk in rgba.as_chunks::<4>().0.iter() {
        let [r, g, b, a] = *chunk;
        pixels
            .push((u32::from(a) << 24) | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b));
    }
    Ok(pixels)
}

fn write_runtime_screenshot(
    path: Option<&Path>,
    format: SmokeScreenshotFormat,
    session: &HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    diagnostic_png: &[u8],
) -> Result<Option<String>, String> {
    let Some(path) = path else {
        return Ok(None);
    };
    let png = match format {
        SmokeScreenshotFormat::Diagnostic => diagnostic_png.to_vec(),
        SmokeScreenshotFormat::XroarZoomed => {
            xroar_zoomed_png_bytes(session.latest_frame().ok_or_else(|| {
                "cannot write xroar-zoomed runtime screenshot before a frame has been captured"
                    .to_owned()
            })?)?
        }
    };
    fs::write(path, png).map_err(|err| format!("failed to write {}: {err}", path.display()))?;
    Ok(Some(path.display().to_string()))
}

fn runtime_video_phase_summary() -> VideoPhaseSummary {
    VideoPhaseSummary {
        frame_master_tick: 0,
        physical_line: 0,
        line_master_tick: 0,
        visible_line: None,
        active_y: None,
        active_x: None,
    }
}

fn runtime_stop_reason(reason: RuntimeStopReason) -> StopReason {
    match reason {
        RuntimeStopReason::Halted => StopReason::CpuHalted,
        RuntimeStopReason::ReachedTarget
        | RuntimeStopReason::WaitingForInput
        | RuntimeStopReason::Breakpoint => StopReason::CycleLimit,
        _ => StopReason::CycleLimit,
    }
}

fn format_runtime_stop_reason(reason: RuntimeStopReason) -> String {
    match reason {
        RuntimeStopReason::ReachedTarget => "reached-target",
        RuntimeStopReason::WaitingForInput => "waiting-for-input",
        RuntimeStopReason::Breakpoint => "breakpoint",
        RuntimeStopReason::Halted => "halted",
        _ => "unknown",
    }
    .to_owned()
}

fn runtime_trace_signature(
    cycles: u64,
    pc: u16,
    framebuffer: &[u32],
    screen_text: &[String],
) -> SnapshotTraceSignature {
    let mut hasher = StableTraceHasher::new();
    hasher.write_u64(cycles);
    hasher.write_u16(pc);
    hasher.write_usize(framebuffer.len());
    for &pixel in framebuffer {
        hasher.write_u32(pixel);
    }
    for line in screen_text {
        hasher.write_str(line);
    }
    SnapshotTraceSignature {
        hash: hasher.finish_hex(),
        trace_entries: 0,
        vdg_samples: 0,
        vdg_mode_writes: 0,
        framebuffer_words: framebuffer.len(),
    }
}

fn classify_snapshot_smoke(
    stop_reason: StopReason,
    distinct_colors: usize,
    non_background_pixels: usize,
) -> SnapshotSmokeClassification {
    let visible = distinct_colors > 1 && non_background_pixels > 0;
    match (stop_reason, visible) {
        (StopReason::CycleLimit, true) => SnapshotSmokeClassification::RunningVisible,
        (StopReason::CycleLimit, false) => SnapshotSmokeClassification::RunningBlank,
        (StopReason::CpuHalted, true) => SnapshotSmokeClassification::HaltedVisible,
        (StopReason::CpuHalted, false) => SnapshotSmokeClassification::HaltedBlank,
    }
}

fn framebuffer_stats(framebuffer: &[u32]) -> (usize, usize) {
    let Some(&background) = framebuffer.first() else {
        return (0, 0);
    };
    let mut colors = Vec::new();
    let mut non_background_pixels = 0usize;
    for &pixel in framebuffer {
        if pixel != background {
            non_background_pixels += 1;
        }
        if !colors.contains(&pixel) {
            colors.push(pixel);
        }
    }
    (colors.len(), non_background_pixels)
}

fn scan_tape_candidate(
    path: &Path,
    firmware: &LoadedDragonFirmware,
    runtime_smokes: &mut usize,
    smoke: RuntimeSmokeOptions<'_>,
) -> SmokeMatrixRow {
    let loaded = match read_media_asset(path, MediaKind::Tape) {
        Ok(loaded) => loaded,
        Err(err) => {
            return SmokeMatrixRow {
                path: path.display().to_string(),
                archive_member: None,
                parse_status: "read-error".to_owned(),
                blocks: None,
                checksums_valid: None,
                ignored_segments: None,
                ignored_bytes: None,
                header: None,
                runtime: None,
                runtime_skipped: Some("tape could not be read"),
                error: Some(err.to_string()),
            };
        }
    };

    let parsed = match parse_cas_tolerant(&loaded.bytes) {
        Ok(image) => image,
        Err(err) => {
            return SmokeMatrixRow {
                path: path.display().to_string(),
                archive_member: loaded.archive_member,
                parse_status: "parse-error".to_owned(),
                blocks: None,
                checksums_valid: None,
                ignored_segments: None,
                ignored_bytes: None,
                header: None,
                runtime: None,
                runtime_skipped: Some("tape could not be parsed"),
                error: Some(err.to_string()),
            };
        }
    };

    let header = parsed.first_header().map(CasHeaderSummary::from);

    // Unrecognised bytes and failed checksums used to gate this too,
    // from when the tape was rebuilt out of the blocks the parser
    // recognised and anything unparsed really was lost. The tape is now
    // played as it stands, so neither says whether the machine can load
    // it: a custom loader's data is unframed by design, and those were
    // precisely the tapes the old gate refused to run. What decides it
    // is whether the tape names a file the ROM knows how to load.
    let skip_reason = match parsed.first_header() {
        None => Some("no namefile header"),
        Some(header)
            if !matches!(
                header.file_type,
                CasFileType::Basic | CasFileType::MachineCode
            ) =>
        {
            Some("file type is not loadable")
        }
        Some(_) if *runtime_smokes >= smoke.run_limit => Some("run limit reached"),
        Some(_) => None,
    };
    let runtime = if skip_reason.is_none() {
        *runtime_smokes += 1;
        Some(run_runtime_smoke(firmware, &loaded.bytes, &parsed, smoke))
    } else {
        None
    };

    SmokeMatrixRow {
        path: path.display().to_string(),
        archive_member: loaded.archive_member,
        parse_status: if parsed.has_ignored_bytes() {
            "ok-with-ignored-bytes".to_owned()
        } else {
            "ok".to_owned()
        },
        blocks: Some(parsed.blocks.len()),
        checksums_valid: Some(parsed.checksums_valid()),
        ignored_segments: Some(parsed.ignored_ranges.len()),
        ignored_bytes: Some(parsed.ignored_byte_count()),
        header,
        runtime,
        runtime_skipped: skip_reason,
        error: None,
    }
}

fn run_runtime_smoke(
    firmware: &LoadedDragonFirmware,
    tape_bytes: &[u8],
    tape: &CasImage,
    smoke_options: RuntimeSmokeOptions<'_>,
) -> CasRuntimeSmoke {
    let command = tape
        .first_header()
        .map(|header| match header.file_type {
            CasFileType::Basic => "CLOAD",
            CasFileType::MachineCode => "CLOADM",
            CasFileType::Data | CasFileType::Unknown(_) => "",
        })
        .unwrap_or("");
    if command.is_empty() {
        return failed_runtime_smoke("", "unsupported tape file type");
    }

    match run_runtime_smoke_inner(firmware, tape_bytes, command, smoke_options) {
        Ok(mut smoke) => {
            if let (Some(config), Some(stem)) = (smoke_options.xroar, smoke_options.xroar_stem) {
                let comparison_screenshot = smoke
                    .start_screenshot
                    .as_ref()
                    .or(smoke.load_screenshot.as_ref());
                match capture_best_xroar_reference(
                    config,
                    &firmware.rom,
                    tape_bytes,
                    command,
                    xroar_start_command(&smoke),
                    comparison_screenshot.map(Path::new),
                    stem,
                ) {
                    Ok(reference) => {
                        smoke.xroar_reference_screenshot =
                            Some(reference.path.display().to_string());
                        smoke.xroar_reference_motoroff = Some(reference.motoroff);
                        smoke.xroar_reference_comparison = reference.comparison;
                    }
                    Err(err) => smoke.xroar_reference_error = Some(err),
                }
            }
            smoke
        }
        Err(error) => failed_runtime_smoke(command, &error),
    }
}

fn run_runtime_smoke_inner(
    firmware: &LoadedDragonFirmware,
    tape_bytes: &[u8],
    command: &str,
    smoke_options: RuntimeSmokeOptions<'_>,
) -> Result<CasRuntimeSmoke, String> {
    let screenshot_stem = smoke_options.screenshot_stem;
    let screenshot_format = smoke_options.screenshot_format;
    let audio_stem = smoke_options.audio_stem;
    let joystick_steps = smoke_options.joystick;
    let joystick_axis_steps = smoke_options.joystick_axis;
    let joystick_axis_sweeps = smoke_options.joystick_axis_sweep;
    let idle_after_start_frames = smoke_options.idle_after_start_frames;
    let mut session = boot_runtime_session(firmware)?;
    let mut media = MediaSet::new();
    media.push(MediaImage::new("tape-1", MediaKind::Tape, tape_bytes));
    session
        .load_media(&media)
        .map_err(|err| format!("failed to load tape into runtime: {err}"))?;
    let tape_length_bits = query_u64(&session, "tape.length_bits")?;

    session.clear_audio_capture();
    let load_pc_before = query_u16(&session, "cpu.pc")?;
    type_basic_command(&mut session, command)?;
    let before_load = session
        .screenshot_png_bytes()
        .map_err(|err| format!("failed to capture submitted-load frame: {err}"))?;
    let moved_to = wait_for_tape_position_above(&mut session, 0, 180)?;
    if moved_to == 0 {
        return Err("ROM did not start consuming cassette bits".to_owned());
    }
    let load_wait_frames = load_wait_frame_budget(tape_length_bits);
    let load_stop = wait_for_tape_load_stop(&mut session, load_wait_frames)?;
    if load_stop == TapeLoadStop::FrameLimit {
        return Err(format!(
            "cassette load did not stop within {load_wait_frames} frames for {tape_length_bits} tape bits"
        ));
    }
    let lines_after_load = screen_text_lines(&session)?;
    let after_load = session
        .screenshot_png_bytes()
        .map_err(|err| format!("failed to capture post-load frame: {err}"))?;
    let load_visible_change = after_load != before_load;
    let load_pc_after = query_u16(&session, "cpu.pc")?;
    let load_video = video_state(&session)?;
    let load_screenshot = write_smoke_screenshot(
        screenshot_stem,
        "load",
        screenshot_format,
        &session,
        &after_load,
    )?;
    let load_audio = write_smoke_audio(audio_stem, "load", &session)?;
    let load_error = lines_after_load.iter().any(|line| line.contains("ERROR"));
    let load_result = if load_error { "basic-error" } else { "ok" }.to_owned();
    let start_command = if command == "CLOAD" { "RUN" } else { "EXEC" };
    let should_start =
        should_issue_start_command(command, load_error, load_visible_change, load_pc_after);

    let mut start_settle_visible_change = false;
    let (start_result, visible_change_after_start, screen_text, start_audio) = if should_start {
        session.clear_audio_capture();
        type_basic_command(&mut session, start_command)?;
        let changed_frame = wait_for_screenshot_change(&mut session, &after_load, 500)?;
        if let Some(changed_frame) = &changed_frame {
            session
                .run_frames(SMOKE_START_SETTLE_FRAMES)
                .map_err(|err| format!("runtime failed while settling after start: {err}"))?;
            let settled_frame = session
                .screenshot_png_bytes()
                .map_err(|err| format!("failed to capture settled start frame: {err}"))?;
            start_settle_visible_change = settled_frame != *changed_frame;
        }
        let visible_change = changed_frame.is_some();
        let screen_text = screen_text_lines(&session)?;
        let basic_error = screen_text.iter().any(|line| line.contains("ERROR"));
        let start_result = if basic_error {
            "basic-error"
        } else if visible_change {
            "visible-change"
        } else {
            "no-visible-change"
        }
        .to_owned();
        let start_audio = write_smoke_audio(audio_stem, "start", &session)?;
        (start_result, visible_change, screen_text, start_audio)
    } else {
        (
            skipped_start_result(command, load_visible_change, load_pc_after).to_owned(),
            false,
            lines_after_load.clone(),
            None,
        )
    };
    let basic_error = screen_text.iter().any(|line| line.contains("ERROR"));
    let start_pc_after = query_u16(&session, "cpu.pc")?;
    let start_video = video_state(&session)?;
    let start_screenshot_frame = session
        .screenshot_png_bytes()
        .map_err(|err| format!("failed to capture post-start frame: {err}"))?;
    let start_screenshot = write_smoke_screenshot(
        screenshot_stem,
        "start",
        screenshot_format,
        &session,
        &start_screenshot_frame,
    )?;
    let (idle_visible_change, idle_screen_text, idle_screenshot) = if idle_after_start_frames == 0 {
        (false, None, None)
    } else {
        session.run_frames(idle_after_start_frames).map_err(|err| {
            format!("runtime failed while idling after start for {idle_after_start_frames} frames: {err}")
        })?;
        let idle_frame = session
            .screenshot_png_bytes()
            .map_err(|err| format!("failed to capture post-idle frame: {err}"))?;
        let idle_screen_text = screen_text_lines(&session)?;
        let idle_screenshot = write_smoke_screenshot(
            screenshot_stem,
            "idle",
            screenshot_format,
            &session,
            &idle_frame,
        )?;
        (
            idle_frame != start_screenshot_frame,
            Some(idle_screen_text),
            idle_screenshot,
        )
    };
    let mut joystick_axis_sweep_results = Vec::new();
    let (joystick_visible_change, joystick_screen_text, joystick_screenshot) = if joystick_steps
        .is_empty()
        && joystick_axis_steps.is_empty()
        && joystick_axis_sweeps.is_empty()
    {
        (false, None, None)
    } else {
        apply_smoke_joystick_steps(&mut session, joystick_steps)?;
        apply_smoke_joystick_axis_steps(&mut session, joystick_axis_steps)?;
        joystick_axis_sweep_results = apply_smoke_joystick_axis_sweeps(
            &mut session,
            joystick_axis_sweeps,
            &start_screenshot_frame,
            screenshot_stem,
            screenshot_format,
        )?;
        let joystick_frame = session
            .screenshot_png_bytes()
            .map_err(|err| format!("failed to capture post-joystick frame: {err}"))?;
        let joystick_screen_text = screen_text_lines(&session)?;
        let joystick_screenshot = write_smoke_screenshot(
            screenshot_stem,
            "joystick",
            screenshot_format,
            &session,
            &joystick_frame,
        )?;
        (
            joystick_frame != start_screenshot_frame,
            Some(joystick_screen_text),
            joystick_screenshot,
        )
    };
    let start_video_changed = load_video != start_video;
    let classification = classify_runtime_smoke(RuntimeSmokeClassificationInput {
        command,
        load_result: &load_result,
        start_result: &start_result,
        load_visible_change,
        visible_change_after_start,
        start_video_changed,
        start_settle_visible_change,
        basic_error,
        load_video,
        start_video,
    });

    Ok(CasRuntimeSmoke {
        command: command.to_owned(),
        classification,
        load_result,
        start_command: if should_start {
            start_command.to_owned()
        } else {
            String::new()
        },
        start_result,
        load_visible_change,
        load_basic_error: load_error,
        load_pc_before,
        load_pc_after,
        start_pc_after,
        load_video,
        start_video,
        tape_position_bits: query_u64(&session, "tape.position_bits")?,
        tape_length_bits,
        tape_finished: query_bool(&session, "tape.finished")?,
        visible_change_after_start,
        start_video_changed,
        start_settle_visible_change,
        basic_error,
        load_screen_text: lines_after_load,
        screen_text,
        error: None,
        load_screenshot,
        load_audio,
        start_screenshot,
        start_audio,
        idle_after_start_frames,
        idle_visible_change,
        idle_screen_text,
        idle_screenshot,
        joystick_steps: joystick_steps.to_vec(),
        joystick_axis_steps: joystick_axis_steps.to_vec(),
        joystick_axis_sweeps: joystick_axis_sweeps.to_vec(),
        joystick_axis_sweep_results,
        joystick_visible_change,
        joystick_screen_text,
        joystick_screenshot,
        xroar_reference_screenshot: None,
        xroar_reference_motoroff: None,
        xroar_reference_error: None,
        xroar_reference_comparison: None,
        xroar_reference_comparison_error: None,
    })
}

fn should_issue_start_command(
    command: &str,
    load_error: bool,
    load_visible_change: bool,
    _load_pc_after: u16,
) -> bool {
    !load_error && (matches!(command, "CLOAD" | "CLOADM") || !load_visible_change)
}

fn skipped_start_result(
    command: &str,
    load_visible_change: bool,
    load_pc_after: u16,
) -> &'static str {
    if command == "CLOADM" && load_visible_change && load_pc_after < 0x8000 {
        "already-running-after-load"
    } else if command == "CLOADM" && load_visible_change {
        "start-skipped-load-screen-changed"
    } else {
        "start-skipped"
    }
}

#[derive(Debug, Clone, Copy)]
struct RuntimeSmokeClassificationInput<'a> {
    command: &'a str,
    load_result: &'a str,
    start_result: &'a str,
    load_visible_change: bool,
    visible_change_after_start: bool,
    start_video_changed: bool,
    start_settle_visible_change: bool,
    basic_error: bool,
    load_video: DragonVideoState,
    start_video: DragonVideoState,
}

fn classify_runtime_smoke(
    input: RuntimeSmokeClassificationInput<'_>,
) -> RuntimeSmokeClassification {
    if input.load_result == "error" {
        return RuntimeSmokeClassification::Error;
    }
    if input.load_result == "basic-error" {
        return RuntimeSmokeClassification::LoadBasicError;
    }
    if input.basic_error || input.start_result == "basic-error" {
        return RuntimeSmokeClassification::StartedBasicError;
    }

    let start_uses_graphics = video_state_uses_graphics(input.start_video);
    if input.visible_change_after_start && start_uses_graphics {
        return if input.start_settle_visible_change {
            RuntimeSmokeClassification::StartedGraphicsDrawing
        } else {
            RuntimeSmokeClassification::StartedGraphicsBlank
        };
    }
    if input.start_video_changed {
        return RuntimeSmokeClassification::StartedVideoControlChanged;
    }
    if input.visible_change_after_start {
        return RuntimeSmokeClassification::StartedTextDrawing;
    }
    if input.start_result == "no-visible-change" {
        return RuntimeSmokeClassification::StartedNoVisibleChange;
    }
    if input.command == "CLOADM"
        && input.start_result == "already-running-after-load"
        && input.load_visible_change
    {
        return RuntimeSmokeClassification::MachineCodeRunningAfterLoad;
    }
    if video_state_uses_graphics(input.load_video) {
        return RuntimeSmokeClassification::StartedGraphicsBlank;
    }
    if input.load_visible_change {
        RuntimeSmokeClassification::LoadedVisibleChange
    } else {
        RuntimeSmokeClassification::LoadedNoVisibleChange
    }
}

fn video_state_uses_graphics(video: DragonVideoState) -> bool {
    video.sam_video_mode != 0 || video.pia1_output_b & 0x80 != 0
}

fn video_state(
    session: &HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
) -> Result<DragonVideoState, String> {
    Ok(DragonVideoState {
        sam_video_mode: query_u8(session, "sam.video_mode")?,
        sam_display_offset: query_u8(session, "sam.display_offset")?,
        display_base: query_u16(session, "video.display_base")?,
        pia1_output_b: query_u8(session, "pia1.output_b")?,
        pia1_ddr_b: query_u8(session, "pia1.ddr_b")?,
        pia1_control_b: query_u8(session, "pia1.control_b")?,
        pia1_cb2: query_bool(session, "pia1.cb2")?,
    })
}

fn write_smoke_screenshot(
    stem: Option<&Path>,
    suffix: &str,
    format: SmokeScreenshotFormat,
    session: &HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    diagnostic_png: &[u8],
) -> Result<Option<String>, String> {
    let Some(stem) = stem else {
        return Ok(None);
    };
    let path = stem.with_extension(format!("{suffix}.png"));
    let png = match format {
        SmokeScreenshotFormat::Diagnostic => diagnostic_png.to_vec(),
        SmokeScreenshotFormat::XroarZoomed => {
            xroar_zoomed_png_bytes(session.latest_frame().ok_or_else(|| {
                "cannot write xroar-zoomed smoke screenshot before a frame has been captured"
                    .to_owned()
            })?)?
        }
    };
    fs::write(&path, png).map_err(|err| format!("failed to write {}: {err}", path.display()))?;
    Ok(Some(path.display().to_string()))
}

fn write_smoke_audio(
    stem: Option<&Path>,
    suffix: &str,
    session: &HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
) -> Result<Option<String>, String> {
    let Some(stem) = stem else {
        return Ok(None);
    };
    let path = stem.with_extension(format!("{suffix}.wav"));
    session
        .save_audio_capture(&path)
        .map_err(|err| format!("failed to write {}: {err}", path.display()))?;
    Ok(Some(path.display().to_string()))
}

fn xroar_zoomed_png_bytes(frame: &CapturedFrame) -> Result<Vec<u8>, String> {
    if frame.format != PixelFormat::Rgba8888 {
        return Err(format!(
            "xroar-zoomed smoke screenshots require RGBA frames; got {:?}",
            frame.format
        ));
    }
    let source = XroarZoomSource::from_frame(frame)?;

    let mut rgba = Vec::with_capacity((XROAR_ZOOMED_WIDTH * XROAR_ZOOMED_HEIGHT * 4) as usize);
    for y in 0..emu198x_motorola_vdg_6847::TEXT_FRAMEBUFFER_HEIGHT {
        for _ in 0..2 {
            for x in 0..source.active_width {
                let offset = source.pixel_offset(x, y);
                let pixel = &frame.pixels[offset..offset + 4];
                rgba.extend_from_slice(pixel);
                if source.duplicate_x {
                    rgba.extend_from_slice(pixel);
                }
            }
        }
    }

    encode_rgba_png(XROAR_ZOOMED_WIDTH, XROAR_ZOOMED_HEIGHT, &rgba)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct XroarZoomSource {
    frame_width: usize,
    active_x: usize,
    active_y: usize,
    active_width: usize,
    duplicate_x: bool,
}

impl XroarZoomSource {
    fn from_frame(frame: &CapturedFrame) -> Result<Self, String> {
        match (frame.width as usize, frame.height as usize) {
            (TEXT_VISIBLE_FRAMEBUFFER_WIDTH, TEXT_VISIBLE_FRAMEBUFFER_HEIGHT) => Ok(Self {
                frame_width: TEXT_VISIBLE_FRAMEBUFFER_WIDTH,
                active_x: emu198x_motorola_vdg_6847::TEXT_LEFT_BORDER_PIXELS,
                active_y: emu198x_motorola_vdg_6847::TEXT_TOP_BORDER_LINES,
                active_width: emu198x_motorola_vdg_6847::TEXT_FRAMEBUFFER_WIDTH,
                duplicate_x: true,
            }),
            (VDG_PAL_OVERSCAN_FRAMEBUFFER_WIDTH, VDG_PAL_OVERSCAN_FRAMEBUFFER_HEIGHT) => Ok(Self {
                frame_width: VDG_PAL_OVERSCAN_FRAMEBUFFER_WIDTH,
                active_x: VDG_PAL_OVERSCAN_VISIBLE_X
                    + emu198x_motorola_vdg_6847::TEXT_LEFT_BORDER_PIXELS * 2,
                active_y: VDG_PAL_OVERSCAN_VISIBLE_Y
                    + emu198x_motorola_vdg_6847::TEXT_TOP_BORDER_LINES,
                active_width: emu198x_motorola_vdg_6847::TEXT_FRAMEBUFFER_WIDTH * 2,
                duplicate_x: false,
            }),
            (width, height) => Err(format!(
                "xroar-zoomed smoke screenshots require RGBA frames of {}x{} or {}x{}; got {:?} {}x{}",
                TEXT_VISIBLE_FRAMEBUFFER_WIDTH,
                TEXT_VISIBLE_FRAMEBUFFER_HEIGHT,
                VDG_PAL_OVERSCAN_FRAMEBUFFER_WIDTH,
                VDG_PAL_OVERSCAN_FRAMEBUFFER_HEIGHT,
                frame.format,
                width,
                height
            )),
        }
    }

    fn pixel_offset(self, x: usize, y: usize) -> usize {
        ((self.active_y + y) * self.frame_width + self.active_x + x) * 4
    }
}

fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let expected = (width as usize) * (height as usize) * 4;
    if rgba.len() != expected {
        return Err(format!(
            "RGBA buffer has {} bytes; expected {expected} for {width}x{height}",
            rgba.len()
        ));
    }

    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|err| format!("failed to write PNG header: {err}"))?;
        writer
            .write_image_data(rgba)
            .map_err(|err| format!("failed to write PNG data: {err}"))?;
        writer
            .finish()
            .map_err(|err| format!("failed to finish PNG: {err}"))?;
    }
    Ok(png)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DecodedImage {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

fn compare_png_files(emu_path: &Path, reference_path: &Path) -> Result<ImageComparison, String> {
    let emu_bytes = fs::read(emu_path)
        .map_err(|err| format!("failed to read {}: {err}", emu_path.display()))?;
    let reference_bytes = fs::read(reference_path)
        .map_err(|err| format!("failed to read {}: {err}", reference_path.display()))?;
    let emu = decode_png_rgba(&emu_bytes)?;
    let reference = decode_png_rgba(&reference_bytes)?;
    Ok(compare_images(&emu, &reference))
}

fn decode_png_rgba(bytes: &[u8]) -> Result<DecodedImage, String> {
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder
        .read_info()
        .map_err(|err| format!("failed to read PNG header: {err}"))?;
    let buffer_size = reader
        .output_buffer_size()
        .ok_or_else(|| "PNG output buffer size overflows usize".to_owned())?;
    let mut buffer = vec![0; buffer_size];
    let info = reader
        .next_frame(&mut buffer)
        .map_err(|err| format!("failed to read PNG frame: {err}"))?;
    let data = &buffer[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for chunk in data.as_chunks::<3>().0.iter() {
                out.extend_from_slice(chunk);
                out.push(0xFF);
            }
            out
        }
        png::ColorType::Rgba => data.to_vec(),
        other => {
            return Err(format!(
                "unsupported PNG colour type {other:?}; expected RGB or RGBA"
            ));
        }
    };
    Ok(DecodedImage {
        width: info.width,
        height: info.height,
        rgba,
    })
}

fn compare_images(emu: &DecodedImage, reference: &DecodedImage) -> ImageComparison {
    let dimensions_match = emu.width == reference.width && emu.height == reference.height;
    let compared_pixels = if dimensions_match {
        u64::from(emu.width) * u64::from(emu.height)
    } else {
        0
    };
    if !dimensions_match {
        return ImageComparison {
            emu_width: emu.width,
            emu_height: emu.height,
            reference_width: reference.width,
            reference_height: reference.height,
            dimensions_match,
            compared_pixels,
            differing_pixels: 0,
            differing_pixel_percent: 0.0,
            max_channel_delta: 0,
            mean_abs_channel_delta: 0.0,
        };
    }

    let mut differing_pixels = 0u64;
    let mut max_channel_delta = 0u8;
    let mut total_abs_channel_delta = 0u64;
    for (emu_pixel, reference_pixel) in emu
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(reference.rgba.as_chunks::<4>().0.iter())
    {
        let mut pixel_differs = false;
        for channel in 0..3 {
            let delta = emu_pixel[channel].abs_diff(reference_pixel[channel]);
            pixel_differs |= delta != 0;
            max_channel_delta = max_channel_delta.max(delta);
            total_abs_channel_delta += u64::from(delta);
        }
        if pixel_differs {
            differing_pixels += 1;
        }
    }

    let compared_channels = compared_pixels * 3;
    ImageComparison {
        emu_width: emu.width,
        emu_height: emu.height,
        reference_width: reference.width,
        reference_height: reference.height,
        dimensions_match,
        compared_pixels,
        differing_pixels,
        differing_pixel_percent: (differing_pixels as f64 / compared_pixels as f64) * 100.0,
        max_channel_delta,
        mean_abs_channel_delta: total_abs_channel_delta as f64 / compared_channels as f64,
    }
}

/// The two ROM files XRoar's CoCo machines read.
#[derive(Debug, Clone, Copy)]
struct XroarRomPaths<'a> {
    extbas: &'a Path,
    bas: &'a Path,
}

#[derive(Debug)]
struct XroarReferenceCapture {
    path: PathBuf,
    motoroff: usize,
    comparison: Option<ImageComparison>,
}

fn capture_best_xroar_reference(
    config: &XroarReferenceConfig,
    rom: &[u8; ROM_SIZE],
    tape_bytes: &[u8],
    command: &str,
    start_command: Option<&str>,
    comparison_screenshot: Option<&Path>,
    stem: &Path,
) -> Result<XroarReferenceCapture, String> {
    // The 16 KiB image is Extended Color BASIC followed by Color BASIC;
    // XRoar takes each half as its own ROM.
    let (extbas, bas) = rom.split_at(ROM_SIZE / 2);
    let extbas_path = write_temp_bytes("extbas", "rom", extbas)?;
    let bas_path = write_temp_bytes("bas", "rom", bas)?;
    let tape_path = write_temp_bytes("tape", "cas", tape_bytes)?;
    let result = capture_best_xroar_reference_inner(
        config,
        command,
        start_command,
        comparison_screenshot,
        stem,
        &XroarRomPaths {
            extbas: &extbas_path,
            bas: &bas_path,
        },
        &tape_path,
    );
    let _ = fs::remove_file(&extbas_path);
    let _ = fs::remove_file(&bas_path);
    let _ = fs::remove_file(&tape_path);
    result
}

fn capture_best_xroar_reference_inner(
    config: &XroarReferenceConfig,
    command: &str,
    start_command: Option<&str>,
    comparison_screenshot: Option<&Path>,
    stem: &Path,
    roms: &XroarRomPaths<'_>,
    tape_path: &Path,
) -> Result<XroarReferenceCapture, String> {
    let candidates = xroar_motoroff_candidates(config.motoroff, command, start_command);
    let mut best: Option<XroarReferenceCapture> = None;
    let mut errors = Vec::new();

    for motoroff in candidates {
        let output_path = if config.motoroff.is_some() {
            stem.with_extension("xroar.png")
        } else {
            stem.with_extension(format!("xroar-{motoroff}.png"))
        };
        match run_xroar_reference_command(
            config,
            command,
            start_command,
            motoroff,
            roms,
            tape_path,
            &output_path,
        ) {
            Ok(path) => {
                let comparison = comparison_screenshot
                    .map(|screenshot| compare_png_files(screenshot, &path))
                    .transpose()?;
                let candidate = XroarReferenceCapture {
                    path,
                    motoroff,
                    comparison,
                };
                if best
                    .as_ref()
                    .is_none_or(|current| xroar_capture_is_better(&candidate, current))
                {
                    best = Some(candidate);
                }
            }
            Err(err) => errors.push(format!("motoroff {motoroff}: {err}")),
        }
    }

    best.ok_or_else(|| {
        if errors.is_empty() {
            "XRoar reference capture had no motor-off candidates".to_owned()
        } else {
            errors.join("; ")
        }
    })
}

fn run_xroar_reference_command(
    config: &XroarReferenceConfig,
    command: &str,
    start_command: Option<&str>,
    motoroff: usize,
    roms: &XroarRomPaths<'_>,
    tape_path: &Path,
    output_path: &Path,
) -> Result<PathBuf, String> {
    if motoroff == 0 {
        return Err("--xroar-motoroff must be greater than zero".to_owned());
    }
    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create {}: {err}", parent.display()))?;
    }
    let _ = fs::remove_file(output_path);

    let trap_range = format!("{motoroff}-{motoroff}");
    let type_text = xroar_type_text(command, start_command)?;
    let output = Command::new(&config.bin)
        .arg("-ui")
        .arg("null")
        .arg("-ao")
        .arg("null")
        .arg("-no-ratelimit")
        .arg("-vo-picture")
        .arg("zoomed")
        .arg("-machine")
        .arg("cocous")
        .arg("-extbas")
        .arg(roms.extbas)
        .arg("-bas")
        .arg(roms.bas)
        .arg("-load-tape")
        .arg(tape_path)
        .arg("-type")
        .arg(type_text)
        .arg("-trap")
        .arg("tape-motor-off")
        .arg("-trap-range")
        .arg(trap_range)
        .arg("-trap-timeout")
        .arg(format_seconds(config.settle_seconds))
        .arg("-trap-timeout-screenshot")
        .arg(output_path)
        .arg("-timeout")
        .arg(format_seconds(config.timeout_seconds))
        .arg("-q")
        .output()
        .map_err(|err| format!("failed to run {}: {err}", config.bin.display()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "XRoar exited with status {}: {}",
            output.status,
            stderr.trim()
        ));
    }
    if !output_path.is_file() {
        return Err(format!(
            "XRoar did not write reference screenshot {}",
            output_path.display()
        ));
    }
    Ok(output_path.to_owned())
}

fn write_temp_bytes(kind: &str, extension: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let path = write_temp_path(kind, extension)?;
    fs::write(&path, bytes).map_err(|err| format!("failed to write {}: {err}", path.display()))?;
    Ok(path)
}

fn write_temp_path(kind: &str, extension: &str) -> Result<PathBuf, String> {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|err| format!("system clock was before UNIX epoch: {err}"))?
        .as_nanos();
    let path = env::temp_dir().join(format!(
        "emu198x-xroar-{}-{unique}-{kind}.{extension}",
        process::id()
    ));
    Ok(path)
}

fn xroar_start_command(smoke: &CasRuntimeSmoke) -> Option<&str> {
    if smoke.start_command.is_empty() {
        None
    } else {
        Some(smoke.start_command.as_str())
    }
}

fn xroar_type_text(command: &str, start_command: Option<&str>) -> Result<String, String> {
    match (command, start_command) {
        ("CLOAD", Some("RUN")) => Ok("CLOAD\rRUN\r".to_owned()),
        ("CLOAD", None) => Ok("CLOAD\r".to_owned()),
        ("CLOADM", Some("EXEC")) => Ok("CLOADM\rEXEC\r".to_owned()),
        ("CLOADM", None) => Ok("CLOADM\r".to_owned()),
        _ => Err(format!(
            "unsupported XRoar reference command {command:?} with start {start_command:?}"
        )),
    }
}

fn default_xroar_motoroff(command: &str, start_command: Option<&str>) -> usize {
    match (command, start_command) {
        ("CLOAD", None) => 3,
        _ => 2,
    }
}

fn xroar_motoroff_candidates(
    configured: Option<usize>,
    command: &str,
    start_command: Option<&str>,
) -> Vec<usize> {
    if let Some(motoroff) = configured {
        return vec![motoroff];
    }

    let mut candidates = vec![default_xroar_motoroff(command, start_command), 2, 3];
    candidates.sort_unstable();
    candidates.dedup();
    candidates
}

fn xroar_capture_is_better(
    candidate: &XroarReferenceCapture,
    current: &XroarReferenceCapture,
) -> bool {
    match (&candidate.comparison, &current.comparison) {
        (Some(candidate), Some(current)) => {
            (
                candidate.differing_pixels,
                candidate.max_channel_delta,
                candidate.mean_abs_channel_delta.to_bits(),
            ) < (
                current.differing_pixels,
                current.max_channel_delta,
                current.mean_abs_channel_delta.to_bits(),
            )
        }
        (Some(_), None) => true,
        (None, Some(_)) => false,
        (None, None) => false,
    }
}

fn format_seconds(seconds: f32) -> String {
    if seconds.fract() == 0.0 {
        format!("{seconds:.0}")
    } else {
        seconds.to_string()
    }
}

fn failed_runtime_smoke(command: &str, error: &str) -> CasRuntimeSmoke {
    let start_command = if command == "CLOAD" {
        "RUN"
    } else if command == "CLOADM" {
        "EXEC"
    } else {
        ""
    };
    CasRuntimeSmoke {
        command: command.to_owned(),
        classification: RuntimeSmokeClassification::Error,
        load_result: "error".to_owned(),
        start_command: start_command.to_owned(),
        start_result: "not-run".to_owned(),
        load_visible_change: false,
        load_basic_error: false,
        load_pc_before: 0,
        load_pc_after: 0,
        start_pc_after: 0,
        load_video: DragonVideoState::default(),
        start_video: DragonVideoState::default(),
        tape_position_bits: 0,
        tape_length_bits: 0,
        tape_finished: false,
        visible_change_after_start: false,
        start_video_changed: false,
        start_settle_visible_change: false,
        basic_error: false,
        load_screen_text: Vec::new(),
        screen_text: Vec::new(),
        error: Some(error.to_owned()),
        load_screenshot: None,
        load_audio: None,
        start_screenshot: None,
        start_audio: None,
        idle_after_start_frames: 0,
        idle_visible_change: false,
        idle_screen_text: None,
        idle_screenshot: None,
        joystick_steps: Vec::new(),
        joystick_axis_steps: Vec::new(),
        joystick_axis_sweeps: Vec::new(),
        joystick_axis_sweep_results: Vec::new(),
        joystick_visible_change: false,
        joystick_screen_text: None,
        joystick_screenshot: None,
        xroar_reference_screenshot: None,
        xroar_reference_motoroff: None,
        xroar_reference_error: None,
        xroar_reference_comparison: None,
        xroar_reference_comparison_error: None,
    }
}

fn load_wait_frame_budget(tape_length_bits: u64) -> u32 {
    let scaled = tape_length_bits / 16;
    u32::try_from(scaled.clamp(4_500, 20_000)).unwrap_or(20_000)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TapeLoadStop {
    MotorOff,
    TapeFinished,
    FrameLimit,
}

fn wait_for_tape_load_stop(
    session: &mut HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    max_frames: u32,
) -> Result<TapeLoadStop, String> {
    for _ in 0..=max_frames {
        if !query_bool(session, "tape.motor_on")? {
            return Ok(TapeLoadStop::MotorOff);
        }
        if query_bool(session, "tape.finished")? {
            return Ok(TapeLoadStop::TapeFinished);
        }
        session
            .run_frames(1)
            .map_err(|err| format!("runtime failed while waiting for tape load stop: {err}"))?;
    }
    Ok(TapeLoadStop::FrameLimit)
}

/// A [`DragonRuntime`] booted from loaded firmware.
///
/// # Errors
///
/// Returns a message when the runtime cannot be built.
pub(crate) fn runtime_from_firmware(
    firmware: &LoadedDragonFirmware,
) -> Result<DragonRuntime, String> {
    let mut firmware_set = FirmwareSet::new();
    // A CoCo's --rom is Color BASIC alone (8 KiB) or Extended Color
    // BASIC followed by Color BASIC (16 KiB), the image at $8000.
    let half = firmware.rom.len() / 2;
    if firmware.rom.len() == 0x4000 {
        firmware_set.push(FirmwareImage::new(
            emu198x_runtime_tandy_coco::COCO_EXTENDED_BASIC_ROM_ID,
            &firmware.rom[..half],
        ));
        firmware_set.push(FirmwareImage::new(
            emu198x_runtime_tandy_coco::COCO_COLOR_BASIC_ROM_ID,
            &firmware.rom[half..],
        ));
    } else {
        firmware_set.push(FirmwareImage::new(
            emu198x_runtime_tandy_coco::COCO_COLOR_BASIC_ROM_ID,
            &firmware.rom,
        ));
    }
    DragonRuntime::from_firmware(firmware.model, &firmware_set)
        .map_err(|err| format!("failed to build CoCo runtime: {err}"))
}

fn runtime_session(
    firmware: &LoadedDragonFirmware,
) -> Result<HeadlessSession<DragonRuntime, DragonSessionQueryProvider>, String> {
    Ok(HeadlessSession::new_with_query_provider(
        runtime_from_firmware(firmware)?,
        firmware.model.frame_ticks(),
        DragonSessionQueryProvider,
    ))
}

fn boot_runtime_session(
    firmware: &LoadedDragonFirmware,
) -> Result<HeadlessSession<DragonRuntime, DragonSessionQueryProvider>, String> {
    let mut session = runtime_session(firmware)?;
    let boot = session
        .wait_for_boot(BOOT_FRAME_BUDGET)
        .map_err(|err| format!("Dragon BASIC boot did not complete: {err}"))?;
    if boot.reason != "basic-ok-prompt" {
        return Err(format!("unexpected boot reason {}", boot.reason));
    }
    session
        .run_frames(30)
        .map_err(|err| format!("Dragon runtime did not idle after boot: {err}"))?;
    Ok(session)
}

fn type_basic_command(
    session: &mut HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    command: &str,
) -> Result<(), String> {
    for ch in command.chars() {
        tap_basic_char(session, ch)?;
    }
    tap_key(session, "enter")
}

fn type_basic_command_with_trace(
    session: &mut HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    command: &str,
    trace_sink: &mut impl TraceSink,
) -> Result<(), String> {
    for ch in command.chars() {
        tap_basic_char_with_trace(session, ch, trace_sink)?;
    }
    tap_key_with_trace(session, "enter", trace_sink)
}

fn basic_key_chord(
    session: &HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    ch: char,
) -> Result<Vec<String>, String> {
    session
        .machine()
        .keyboard_target()
        .and_then(|keyboard| keyboard.keys_for_char(ch))
        .ok_or_else(|| format!("the selected machine cannot type {ch:?}"))
}

fn tap_basic_char(
    session: &mut HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    ch: char,
) -> Result<(), String> {
    let chord = basic_key_chord(session, ch)?;
    let names: Vec<&str> = chord.iter().map(String::as_str).collect();
    tap_key_combo(session, &names)
}

fn tap_basic_char_with_trace(
    session: &mut HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    ch: char,
    trace_sink: &mut impl TraceSink,
) -> Result<(), String> {
    let chord = basic_key_chord(session, ch)?;
    let names: Vec<&str> = chord.iter().map(String::as_str).collect();
    tap_key_combo_with_trace(session, &names, trace_sink)
}

fn tap_key(
    session: &mut HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    name: &str,
) -> Result<(), String> {
    session.queue_input(InputEvent::Key {
        name: name.to_owned().into(),
        pressed: true,
    });
    session
        .run_frames(KEY_EDGE_FRAMES)
        .map_err(|err| format!("key press {name} failed: {err}"))?;
    session.queue_input(InputEvent::Key {
        name: name.to_owned().into(),
        pressed: false,
    });
    session
        .run_frames(KEY_EDGE_FRAMES)
        .map_err(|err| format!("key release {name} failed: {err}"))?;
    Ok(())
}

fn tap_key_with_trace(
    session: &mut HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    name: &str,
    trace_sink: &mut impl TraceSink,
) -> Result<(), String> {
    session.queue_input(InputEvent::Key {
        name: name.to_owned().into(),
        pressed: true,
    });
    session
        .run_frames_with_trace_sink(KEY_EDGE_FRAMES, trace_sink)
        .map_err(|err| format!("key press {name} failed: {err}"))?;
    session.queue_input(InputEvent::Key {
        name: name.to_owned().into(),
        pressed: false,
    });
    session
        .run_frames_with_trace_sink(KEY_EDGE_FRAMES, trace_sink)
        .map_err(|err| format!("key release {name} failed: {err}"))?;
    Ok(())
}

fn tap_key_combo(
    session: &mut HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    names: &[&str],
) -> Result<(), String> {
    for name in names {
        session.queue_input(InputEvent::Key {
            name: (*name).to_owned().into(),
            pressed: true,
        });
    }
    session
        .run_frames(KEY_EDGE_FRAMES)
        .map_err(|err| format!("key combo press {names:?} failed: {err}"))?;
    for name in names.iter().rev() {
        session.queue_input(InputEvent::Key {
            name: (*name).to_owned().into(),
            pressed: false,
        });
    }
    session
        .run_frames(KEY_EDGE_FRAMES)
        .map_err(|err| format!("key combo release {names:?} failed: {err}"))?;
    Ok(())
}

fn tap_key_combo_with_trace(
    session: &mut HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    names: &[&str],
    trace_sink: &mut impl TraceSink,
) -> Result<(), String> {
    for name in names {
        session.queue_input(InputEvent::Key {
            name: (*name).to_owned().into(),
            pressed: true,
        });
    }
    session
        .run_frames_with_trace_sink(KEY_EDGE_FRAMES, trace_sink)
        .map_err(|err| format!("key combo press {names:?} failed: {err}"))?;
    for name in names.iter().rev() {
        session.queue_input(InputEvent::Key {
            name: (*name).to_owned().into(),
            pressed: false,
        });
    }
    session
        .run_frames_with_trace_sink(KEY_EDGE_FRAMES, trace_sink)
        .map_err(|err| format!("key combo release {names:?} failed: {err}"))?;
    Ok(())
}

fn apply_smoke_joystick_steps(
    session: &mut HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    steps: &[SmokeJoystickStep],
) -> Result<(), String> {
    for step in steps {
        let name = step.control.name();
        if step.control == SmokeJoystickControl::Idle {
            session
                .run_frames(step.frames)
                .map_err(|err| format!("joystick idle for {} frames failed: {err}", step.frames))?;
            continue;
        }
        session.queue_input(InputEvent::Button {
            port: step.port,
            name: name.into(),
            pressed: true,
        });
        session.run_frames(step.frames).map_err(|err| {
            format!(
                "joystick press port {} {name} for {} frames failed: {err}",
                step.port, step.frames
            )
        })?;
        session.queue_input(InputEvent::Button {
            port: step.port,
            name: name.into(),
            pressed: false,
        });
        session
            .run_frames(KEY_EDGE_FRAMES)
            .map_err(|err| format!("joystick release port {} {name} failed: {err}", step.port))?;
    }
    Ok(())
}

fn apply_smoke_joystick_axis_steps(
    session: &mut HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    steps: &[SmokeJoystickAxisStep],
) -> Result<(), String> {
    for step in steps {
        let name = step.axis.name();
        session.queue_input(InputEvent::Axis {
            port: step.port,
            name: name.into(),
            value: step.value,
        });
        session.run_frames(step.frames).map_err(|err| {
            format!(
                "joystick axis port {} {name}={} for {} frames failed: {err}",
                step.port, step.value, step.frames
            )
        })?;
        session.queue_input(InputEvent::Axis {
            port: step.port,
            name: name.into(),
            value: 0,
        });
        session.run_frames(KEY_EDGE_FRAMES).map_err(|err| {
            format!(
                "joystick axis reset port {} {name} failed: {err}",
                step.port
            )
        })?;
    }
    Ok(())
}

fn apply_smoke_joystick_axis_sweeps(
    session: &mut HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    sweeps: &[SmokeJoystickAxisSweep],
    baseline_frame: &[u8],
    screenshot_stem: Option<&Path>,
    screenshot_format: SmokeScreenshotFormat,
) -> Result<Vec<SmokeJoystickAxisSweepResult>, String> {
    let mut results = Vec::new();
    for sweep in sweeps {
        let name = sweep.axis.name();
        for step in 0..sweep.steps {
            let value = axis_sweep_value(*sweep, step);
            session.queue_input(InputEvent::Axis {
                port: sweep.port,
                name: name.into(),
                value,
            });
            session.run_frames(sweep.frames).map_err(|err| {
                format!(
                    "joystick axis sweep port {} {name}={} for {} frames failed: {err}",
                    sweep.port, value, sweep.frames
                )
            })?;
            let frame = session.screenshot_png_bytes().map_err(|err| {
                format!(
                    "failed to capture joystick axis sweep port {} {name} step {}: {err}",
                    sweep.port, step
                )
            })?;
            let screenshot = write_smoke_screenshot(
                screenshot_stem,
                &format!("joystick-axis-{}-{}-{step:02}", sweep.port, name),
                screenshot_format,
                session,
                &frame,
            )?;
            results.push(SmokeJoystickAxisSweepResult {
                port: sweep.port,
                axis: sweep.axis,
                step,
                value,
                frames: sweep.frames,
                visible_change: frame != baseline_frame,
                screenshot,
            });
        }
        session.queue_input(InputEvent::Axis {
            port: sweep.port,
            name: name.into(),
            value: 0,
        });
        session.run_frames(KEY_EDGE_FRAMES).map_err(|err| {
            format!(
                "joystick axis sweep reset port {} {name} failed: {err}",
                sweep.port
            )
        })?;
    }
    Ok(results)
}

fn wait_for_tape_position_above(
    session: &mut HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    threshold: u64,
    max_frames: u32,
) -> Result<u64, String> {
    for _ in 0..=max_frames {
        let position = query_u64(session, "tape.position_bits")?;
        if position > threshold {
            return Ok(position);
        }
        session
            .run_frames(1)
            .map_err(|err| format!("runtime failed while waiting for tape movement: {err}"))?;
    }
    query_u64(session, "tape.position_bits")
}

fn wait_for_screenshot_change(
    session: &mut HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    before: &[u8],
    max_frames: u32,
) -> Result<Option<Vec<u8>>, String> {
    for _ in 0..=max_frames {
        let current = session
            .screenshot_png_bytes()
            .map_err(|err| format!("failed to capture frame: {err}"))?;
        if current != before {
            return Ok(Some(current));
        }
        session
            .run_frames(1)
            .map_err(|err| format!("runtime failed while waiting for frame change: {err}"))?;
    }
    Ok(None)
}

fn screen_text_lines(
    session: &HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
) -> Result<Vec<String>, String> {
    let result = session
        .query("screen.text.lines")
        .map_err(|err| format!("screen.text.lines query failed: {err}"))?;
    result
        .value
        .as_array()
        .ok_or_else(|| "screen.text.lines was not an array".to_owned())?
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| "screen.text.lines entry was not a string".to_owned())
        })
        .collect()
}

fn query_u64(
    session: &HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    path: &str,
) -> Result<u64, String> {
    session
        .query(path)
        .map_err(|err| format!("{path} query failed: {err}"))?
        .value
        .as_u64()
        .ok_or_else(|| format!("{path} query was not an unsigned integer"))
}

fn query_u16(
    session: &HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    path: &str,
) -> Result<u16, String> {
    let value = query_u64(session, path)?;
    u16::try_from(value).map_err(|err| format!("{path} query value {value} is not u16: {err}"))
}

fn query_u8(
    session: &HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    path: &str,
) -> Result<u8, String> {
    let value = query_u64(session, path)?;
    u8::try_from(value).map_err(|err| format!("{path} query value {value} is not u8: {err}"))
}

fn query_bool(
    session: &HeadlessSession<DragonRuntime, DragonSessionQueryProvider>,
    path: &str,
) -> Result<bool, String> {
    session
        .query(path)
        .map_err(|err| format!("{path} query failed: {err}"))?
        .value
        .as_bool()
        .ok_or_else(|| format!("{path} query was not a boolean"))
}

fn safe_stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("tape")
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

fn matches_ignore_ascii_case(value: &str, expected: &[&str]) -> bool {
    expected
        .iter()
        .any(|candidate| value.eq_ignore_ascii_case(candidate))
}

impl From<&CasHeader> for CasHeaderSummary {
    fn from(header: &CasHeader) -> Self {
        Self {
            name: header.name.clone(),
            file_type: cas_file_type_label(header.file_type).to_owned(),
            ascii_flag: header.ascii_flag,
            gap_flag: header.gap_flag,
            first_address: header.first_address,
            second_address: header.second_address,
        }
    }
}

fn cas_file_type_label(file_type: CasFileType) -> &'static str {
    match file_type {
        CasFileType::Basic => "basic",
        CasFileType::Data => "data",
        CasFileType::MachineCode => "machine-code",
        CasFileType::Unknown(_) => "unknown",
    }
}

fn load_rom(path: &Path) -> Result<[u8; ROM_SIZE], String> {
    if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        return load_rom_from_zip(path);
    }

    let bytes =
        fs::read(path).map_err(|err| format!("failed to read {}: {err}", path.display()))?;
    exact_rom_from_bytes(path, bytes)
}

pub(crate) fn load_dragon_firmware(cli: &Dragon) -> Result<LoadedDragonFirmware, String> {
    let paths = cli.firmware_paths()?;
    let rom_path = paths
        .iter()
        .find(|(id, _)| *id == cli.model.firmware_id())
        .map(|(_, path)| path)
        .ok_or_else(|| "missing BASIC ROM".to_owned())?;
    let rom = if !rom_path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        let basic = fs::read(rom_path)
            .map_err(|err| format!("failed to read {}: {err}", rom_path.display()))?;
        if basic.len() == ROM_SIZE {
            exact_rom_from_bytes(rom_path, basic)? // Existing combined --rom image.
        } else {
            let extended = paths
                .iter()
                .find(|(id, _)| *id == emu198x_runtime_tandy_coco::COCO_EXTENDED_BASIC_ROM_ID)
                .map(|(_, path)| {
                    fs::read(path)
                        .map_err(|err| format!("failed to read {}: {err}", path.display()))
                })
                .transpose()?;
            emu198x_runtime_tandy_coco::coco_rom_image(&basic, extended.as_deref())?
        }
    } else {
        load_rom(rom_path)?
    };
    Ok(LoadedDragonFirmware {
        model: cli.model,
        rom,
    })
}

fn load_rom_from_zip(path: &Path) -> Result<[u8; ROM_SIZE], String> {
    let file =
        fs::File::open(path).map_err(|err| format!("failed to open {}: {err}", path.display()))?;
    let mut archive =
        ZipArchive::new(file).map_err(|err| format!("failed to read {}: {err}", path.display()))?;
    let mut candidate = None;

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|err| {
            format!(
                "failed to read zip entry {index} in {}: {err}",
                path.display()
            )
        })?;
        if entry.is_dir() {
            continue;
        }

        let entry_name = entry
            .name()
            .map_err(|err| {
                format!(
                    "failed to read zip entry {index} name in {}: {err}",
                    path.display()
                )
            })?
            .into_owned();
        let mut bytes = Vec::new();
        entry
            .read_to_end(&mut bytes)
            .map_err(|err| format!("failed to read {entry_name} from {}: {err}", path.display()))?;

        if bytes.len() == ROM_SIZE {
            if candidate.is_some() {
                return Err(format!(
                    "{} contains multiple {ROM_SIZE}-byte ROM candidates",
                    path.display()
                ));
            }
            candidate = Some(
                bytes
                    .try_into()
                    .map_err(|_| format!("{entry_name} was not exactly {ROM_SIZE} bytes"))?,
            );
        }
    }

    candidate.ok_or_else(|| {
        format!(
            "{} did not contain a {ROM_SIZE}-byte Dragon ROM",
            path.display()
        )
    })
}

fn exact_rom_from_bytes(path: &Path, bytes: Vec<u8>) -> Result<[u8; ROM_SIZE], String> {
    let actual_len = bytes.len();
    bytes.try_into().map_err(|_| {
        format!(
            "{} must be exactly {ROM_SIZE} bytes; got {actual_len}",
            path.display()
        )
    })
}

fn write_exported_disk(path: &Path, bytes: Option<&[u8]>) -> Result<(), String> {
    let bytes = bytes.ok_or_else(|| {
        format!(
            "cannot write {}; no DragonDOS disk is mounted in drive 1",
            path.display()
        )
    })?;
    fs::write(path, bytes).map_err(|err| format!("failed to write {}: {err}", path.display()))
}

#[derive(Debug, Clone, Copy)]
struct StableTraceHasher {
    hash: u64,
}

impl StableTraceHasher {
    const OFFSET: u64 = 0xCBF2_9CE4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01B3;

    const fn new() -> Self {
        Self { hash: Self::OFFSET }
    }

    fn write_u8(&mut self, value: u8) {
        self.hash ^= u64::from(value);
        self.hash = self.hash.wrapping_mul(Self::PRIME);
    }

    fn write_u16(&mut self, value: u16) {
        for byte in value.to_le_bytes() {
            self.write_u8(byte);
        }
    }

    fn write_u32(&mut self, value: u32) {
        for byte in value.to_le_bytes() {
            self.write_u8(byte);
        }
    }

    fn write_u64(&mut self, value: u64) {
        for byte in value.to_le_bytes() {
            self.write_u8(byte);
        }
    }

    fn write_usize(&mut self, value: usize) {
        self.write_u64(value as u64);
    }

    fn write_str(&mut self, value: &str) {
        self.write_usize(value.len());
        for &byte in value.as_bytes() {
            self.write_u8(byte);
        }
    }

    fn finish_hex(self) -> String {
        format!("{:016x}", self.hash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu198x_shell::launch::{Parsed, parse};
    use std::io::Write;

    /// The harness's flags through the shared launcher, checked the way
    /// the harness's own parser used to check them.
    fn parse_cli<I>(args: I) -> Result<Dragon, String>
    where
        I: IntoIterator<Item = String>,
    {
        let args: Vec<String> = args.into_iter().collect();
        let (mut app, common) = match parse::<Dragon>(&args).map_err(|err| err.to_string())? {
            Parsed::Run { app, common, .. } => (app, common),
            Parsed::Help => return Err("--help".to_owned()),
        };
        validate(&app)?;
        app.screenshot = common.screenshot;
        Ok(app)
    }

    fn rom_with_reset_vector(pc: u16) -> [u8; ROM_SIZE] {
        let mut rom = [0; ROM_SIZE];
        let [hi, lo] = pc.to_be_bytes();
        rom[0x3FFE] = hi;
        rom[0x3FFF] = lo;
        rom
    }

    #[test]
    fn cli_allows_conventional_firmware() {
        let cli =
            parse_cli(Vec::<String>::new()).expect("default firmware resolves at construction");
        assert!(cli.rom.is_none());
        assert_eq!(cli.model, Model::CoCo2Ntsc);
    }

    #[test]
    fn cli_parses_hex_cycles_and_trace_limit() {
        let cli = parse_cli([
            "--rom".to_owned(),
            "coco2.rom".to_owned(),
            "--cycles".to_owned(),
            "0x20".to_owned(),
        ])
        .expect("valid CLI should parse");

        assert_eq!(cli.rom, Some(PathBuf::from("coco2.rom")));
        assert_eq!(cli.model, Model::CoCo2Ntsc);
        assert_eq!(cli.cycles, 32);
    }

    #[test]
    fn cli_parses_direct_screenshot_options() {
        let cli = parse_cli([
            "--rom".to_owned(),
            "coco2.rom".to_owned(),
            "--screenshot".to_owned(),
            "screen.png".to_owned(),
        ])
        .expect("valid CLI should parse");

        assert_eq!(cli.screenshot, Some(PathBuf::from("screen.png")));
    }

    #[test]
    fn cli_parses_typed_command() {
        let cli = parse_cli([
            "--rom".to_owned(),
            "dragon32.rom".to_owned(),
            "--type-command".to_owned(),
            "DIR".to_owned(),
        ])
        .expect("valid CLI should parse");

        assert_eq!(cli.type_command, Some("DIR".to_owned()));
    }

    #[test]
    fn typed_command_uses_the_runtime_keyboard_legends() {
        for model in [Model::CoCo1Ntsc, Model::CoCo2Ntsc] {
            let session = HeadlessSession::new_with_query_provider(
                DragonRuntime::blank(model),
                DRAGON_FRAME_CYCLES,
                DragonSessionQueryProvider,
            );
            for ch in "PRINT 6*7+2=44\" <>?!".chars() {
                let expected = session
                    .machine()
                    .keyboard_target()
                    .expect("keyboard")
                    .keys_for_char(ch)
                    .expect("representable");
                assert_eq!(
                    basic_key_chord(&session, ch).expect("harness chord"),
                    expected
                );
            }
            assert_eq!(
                basic_key_chord(&session, '*').expect("multiply"),
                ["shift", ":"]
            );
            assert_eq!(basic_key_chord(&session, '+').expect("add"), ["shift", ";"]);
            assert!(basic_key_chord(&session, 'é').is_err());
        }
    }

    #[test]
    fn typed_command_cycle_budget_rounds_up_to_frames() {
        assert_eq!(frames_for_cycles(1), 1);
        assert_eq!(frames_for_cycles(DRAGON_FRAME_CYCLES), 1);
        assert_eq!(frames_for_cycles(DRAGON_FRAME_CYCLES + 1), 2);
    }

    #[test]
    fn coco_catalogue_chips_are_composed_for_the_typed_command_harness() {
        for model in ["coco1", "coco2"] {
            let dir = temp_test_dir("emu198x-coco-chips");
            fs::create_dir_all(&dir).expect("firmware directory");
            fs::write(dir.join("bas13.rom"), vec![0x13; 8192]).expect("Color BASIC");
            fs::write(dir.join("extbas11.rom"), vec![0x11; 8192]).expect("Extended BASIC");
            let cli = parse_cli(
                ["--model", model, "--rom-dir", dir.to_str().expect("path")].map(str::to_owned),
            )
            .expect("CoCo flags");
            let result = load_dragon_firmware(&cli);
            fs::remove_dir_all(&dir).expect("remove fixture");
            let firmware = result.expect("catalogue chip dumps must load");
            assert_eq!(&firmware.rom[..8192], &[0x11; 8192]);
            assert_eq!(&firmware.rom[8192..], &[0x13; 8192]);
        }
    }

    #[test]
    fn coco_keeps_color_basic_only_and_combined_image_inputs() {
        let dir = temp_test_dir("emu198x-coco-rom-shapes");
        fs::create_dir_all(&dir).expect("firmware directory");
        let path = dir.join("basic.rom");
        let mut cli = Dragon {
            model: Model::CoCo2Ntsc,
            rom: Some(path.clone()),
            ..Dragon::default()
        };
        // Pin a directory so optional firmware cannot leak in from HOME.
        cli.firmware.dir = Some(dir.clone());
        fs::write(&path, vec![0x13; 8192]).expect("Color BASIC");
        let only = load_dragon_firmware(&cli).expect("Color BASIC alone");
        assert_eq!(&only.rom[..8192], &[0xff; 8192]);
        assert_eq!(&only.rom[8192..], &[0x13; 8192]);
        fs::write(&path, vec![0x42; 16384]).expect("combined image");
        let combined = load_dragon_firmware(&cli).expect("combined image");
        fs::write(&path, [0; 17]).expect("invalid image");
        let invalid = load_dragon_firmware(&cli);
        fs::remove_dir_all(dir).expect("remove fixture");
        assert_eq!(combined.rom, [0x42; 16384]);
        assert!(invalid.is_err());
    }

    #[test]
    fn cli_parses_cartridge_path() {
        let cli = parse_cli([
            "--rom".to_owned(),
            "dragon32.rom".to_owned(),
            "--cart".to_owned(),
            "game.dgn".to_owned(),
        ])
        .expect("valid CLI should parse");

        assert_eq!(cli.cart, Some(PathBuf::from("game.dgn")));
    }

    #[test]
    fn cli_parses_disk_path() {
        let cli = parse_cli([
            "--rom".to_owned(),
            "dragon32.rom".to_owned(),
            "--disk".to_owned(),
            "game.vdk".to_owned(),
        ])
        .expect("valid CLI should parse");

        assert_eq!(cli.disk, Some(PathBuf::from("game.vdk")));
    }

    #[test]
    fn cli_parses_disk_output_path() {
        let cli = parse_cli([
            "--rom".to_owned(),
            "dragon32.rom".to_owned(),
            "--disk-output".to_owned(),
            "saved.vdk".to_owned(),
        ])
        .expect("valid CLI should parse");

        assert_eq!(cli.disk_output, Some(PathBuf::from("saved.vdk")));
    }

    #[test]
    fn cli_parses_binary_program_path() {
        let cli = parse_cli([
            "--rom".to_owned(),
            "dragon32.rom".to_owned(),
            "--bin".to_owned(),
            "game.bin".to_owned(),
        ])
        .expect("valid CLI should parse");

        assert_eq!(cli.bin, Some(PathBuf::from("game.bin")));
    }

    #[test]
    fn cli_parses_snapshot_path() {
        let cli = parse_cli([
            "--rom".to_owned(),
            "dragon32.rom".to_owned(),
            "--snapshot".to_owned(),
            "game.pak".to_owned(),
        ])
        .expect("valid CLI should parse");

        assert_eq!(cli.snapshot, Some(PathBuf::from("game.pak")));
    }

    #[test]
    fn cli_parses_smoke_matrix_options() {
        let cli = parse_cli([
            "--rom".to_owned(),
            "dragon32.rom".to_owned(),
            "--smoke-root".to_owned(),
            "tapes".to_owned(),
            "--smoke-run-limit".to_owned(),
            "3".to_owned(),
            "--smoke-report".to_owned(),
            "report.json".to_owned(),
            "--smoke-screenshot-dir".to_owned(),
            "screens".to_owned(),
            "--smoke-screenshot-format".to_owned(),
            "xroar-zoomed".to_owned(),
            "--smoke-audio-dir".to_owned(),
            "audio".to_owned(),
            "--smoke-joystick".to_owned(),
            "1,fire,20".to_owned(),
            "--smoke-joystick".to_owned(),
            "1,right,30".to_owned(),
            "--smoke-joystick-axis".to_owned(),
            "1,x,-0.5,40".to_owned(),
            "--smoke-joystick-axis-sweep".to_owned(),
            "2,y,-1.0,1.0,3,12".to_owned(),
            "--smoke-idle-after-start".to_owned(),
            "492".to_owned(),
        ])
        .expect("valid CLI should parse");

        assert_eq!(cli.smoke_root, Some(PathBuf::from("tapes")));
        assert_eq!(cli.smoke_run_limit, 3);
        assert_eq!(cli.smoke_report, Some(PathBuf::from("report.json")));
        assert_eq!(cli.smoke_screenshot_dir, Some(PathBuf::from("screens")));
        assert_eq!(cli.smoke_audio_dir, Some(PathBuf::from("audio")));
        assert_eq!(cli.smoke_idle_after_start, 492);
        assert_eq!(
            cli.smoke_joystick,
            vec![
                SmokeJoystickStep {
                    port: 1,
                    control: SmokeJoystickControl::Fire,
                    frames: 20,
                },
                SmokeJoystickStep {
                    port: 1,
                    control: SmokeJoystickControl::Right,
                    frames: 30,
                },
            ]
        );
        assert_eq!(
            cli.smoke_joystick_axis,
            vec![SmokeJoystickAxisStep {
                port: 1,
                axis: SmokeJoystickAxis::X,
                value: -16_383,
                frames: 40,
            }]
        );
        assert_eq!(
            cli.smoke_joystick_axis_sweep,
            vec![SmokeJoystickAxisSweep {
                port: 2,
                axis: SmokeJoystickAxis::Y,
                start: i16::MIN,
                end: i16::MAX,
                steps: 3,
                frames: 12,
            }]
        );
        assert_eq!(
            cli.smoke_screenshot_format,
            SmokeScreenshotFormat::XroarZoomed
        );
    }

    #[test]
    fn cli_parses_snapshot_smoke_root() {
        let cli = parse_cli([
            "--rom".to_owned(),
            "dragon32.rom".to_owned(),
            "--snapshot-smoke-root".to_owned(),
            "paks".to_owned(),
            "--smoke-run-limit".to_owned(),
            "5".to_owned(),
            "--smoke-screenshot-dir".to_owned(),
            "screens".to_owned(),
            "--smoke-screenshot-format".to_owned(),
            "xroar-zoomed".to_owned(),
        ])
        .expect("valid CLI should parse");

        assert_eq!(cli.snapshot_smoke_root, Some(PathBuf::from("paks")));
        assert_eq!(cli.smoke_run_limit, 5);
        assert_eq!(cli.smoke_screenshot_dir, Some(PathBuf::from("screens")));
        assert_eq!(
            cli.smoke_screenshot_format,
            SmokeScreenshotFormat::XroarZoomed
        );
    }

    #[test]
    fn cli_parses_bin_smoke_root() {
        let cli = parse_cli([
            "--rom".to_owned(),
            "dragon32.rom".to_owned(),
            "--bin-smoke-root".to_owned(),
            "bins".to_owned(),
            "--smoke-run-limit".to_owned(),
            "4".to_owned(),
            "--smoke-screenshot-dir".to_owned(),
            "screens".to_owned(),
        ])
        .expect("valid CLI should parse");

        assert_eq!(cli.bin_smoke_root, Some(PathBuf::from("bins")));
        assert_eq!(cli.smoke_run_limit, 4);
        assert_eq!(cli.smoke_screenshot_dir, Some(PathBuf::from("screens")));
    }

    #[test]
    fn cli_parses_disk_smoke_root() {
        let cli = parse_cli([
            "--rom".to_owned(),
            "dragon32.rom".to_owned(),
            "--cart".to_owned(),
            "dragondos.rom".to_owned(),
            "--disk-smoke-root".to_owned(),
            "disks".to_owned(),
            "--disk-smoke-launch".to_owned(),
            "--smoke-run-limit".to_owned(),
            "2".to_owned(),
            "--smoke-screenshot-dir".to_owned(),
            "screens".to_owned(),
            "--smoke-screenshot-format".to_owned(),
            "xroar-zoomed".to_owned(),
        ])
        .expect("valid disk smoke CLI should parse");

        assert_eq!(cli.cart, Some(PathBuf::from("dragondos.rom")));
        assert_eq!(cli.disk_smoke_root, Some(PathBuf::from("disks")));
        assert!(cli.disk_smoke_launch);
        assert_eq!(cli.smoke_run_limit, 2);
        assert_eq!(cli.smoke_screenshot_dir, Some(PathBuf::from("screens")));
        assert_eq!(
            cli.smoke_screenshot_format,
            SmokeScreenshotFormat::XroarZoomed
        );
    }

    #[test]
    fn disk_directory_counter_detects_known_entry_layouts() {
        let mut disk_bytes = vec![0; 12 + 40 * 18 * 256];
        disk_bytes[0] = b'd';
        disk_bytes[1] = b'k';
        disk_bytes[2] = 12;
        disk_bytes[8] = 40;
        disk_bytes[9] = 1;
        disk_bytes[12..20].copy_from_slice(b"ZERO    ");
        disk_bytes[20..23].copy_from_slice(b"BAS");
        disk_bytes[23] = 0x01;
        disk_bytes[12 + 1 + 25..12 + 1 + 25 + 8].copy_from_slice(b"ONE     ");
        disk_bytes[12 + 1 + 25 + 8..12 + 1 + 25 + 11].copy_from_slice(b"BIN");
        disk_bytes[12 + 1 + 25 + 11] = 0x01;
        let disk = parse_vdk(&disk_bytes).expect("test VDK should parse");
        let entries = dragon_dos_directory_entries(&disk);

        assert_eq!(entries.len(), 2);
        assert_eq!(
            choose_dragon_dos_launch_command(Path::new("Zero Program.vdk"), &entries),
            Some("RUN\"ZERO\"".to_owned())
        );
        assert_eq!(
            choose_dragon_dos_launch_command(Path::new("One Program.vdk"), &entries[1..]),
            Some("LOAD\"ONE.BIN\":EXEC".to_owned())
        );
    }

    #[test]
    fn disk_launch_prefers_title_matched_binary_over_utility_basic() {
        let entries = vec![
            DragonDosDirectoryEntrySummary {
                name: "ICONDRAW".to_owned(),
                extension: "BAS".to_owned(),
            },
            DragonDosDirectoryEntrySummary {
                name: "CWALKER".to_owned(),
                extension: "BIN".to_owned(),
            },
            DragonDosDirectoryEntrySummary {
                name: "DUNGEON".to_owned(),
                extension: "BIN".to_owned(),
            },
        ];

        assert_eq!(
            choose_dragon_dos_launch_command(
                Path::new("Cuthbert Goes Walkabout (1984)(Microdeal).zip"),
                &entries
            ),
            Some("LOAD\"CWALKER.BIN\":EXEC".to_owned())
        );
        assert_eq!(
            choose_dragon_dos_launch_command(
                Path::new("Dungeon Raid (1984)(Microdeal).zip"),
                &entries
            ),
            Some("LOAD\"DUNGEON.BIN\":EXEC".to_owned())
        );
    }

    #[test]
    fn bin_smoke_matrix_runs_synthetic_program_when_dragon_rom_available() {
        let Some(rom_path) = existing_env_path("EMU198X_COCO_EXTBASIC_ROM") else {
            emu198x_test_skip::skip!("CoCo BIN smoke regression: set EMU198X_COCO_EXTBASIC_ROM");
        };
        let rom = load_rom(&rom_path)
            .unwrap_or_else(|err| panic!("read CoCo ROM at {}: {err}", rom_path.display()));
        let root = temp_test_dir("emu198x-tandy-coco-bin-smoke");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)
            .unwrap_or_else(|err| panic!("create test dir {}: {err}", root.display()));
        let bin_path = root.join("visible.bin");
        fs::write(&bin_path, synthetic_visible_bin())
            .unwrap_or_else(|err| panic!("write synthetic BIN {}: {err}", bin_path.display()));

        let cli = parse_cli([
            "--rom".to_owned(),
            rom_path.display().to_string(),
            "--bin-smoke-root".to_owned(),
            root.display().to_string(),
            "--smoke-run-limit".to_owned(),
            "1".to_owned(),
            "--cycles".to_owned(),
            "20000".to_owned(),
        ])
        .expect("valid BIN smoke CLI should parse");

        let firmware = LoadedDragonFirmware {
            model: Model::CoCo2Ntsc,
            rom,
        };
        let report =
            run_bin_smoke_matrix(&cli, &firmware).expect("synthetic BIN smoke matrix should run");
        let _ = fs::remove_dir_all(&root);

        assert_eq!(report.program_count, 1);
        assert_eq!(report.runtime_smokes, 1);
        let row = report.rows.first().expect("one BIN row should be present");
        assert_eq!(row.parse_status, "ok");
        assert_eq!(row.load_address, Some(0x2800));
        assert_eq!(row.exec_address, Some(0x2800));
        assert_eq!(row.len, Some(100));
        let runtime = row.runtime.as_ref().expect("runtime smoke should run");
        assert_eq!(
            runtime.classification,
            SnapshotSmokeClassification::RunningVisible
        );
        assert_eq!(runtime.stop_reason, "cycle-limit");
        assert!(
            runtime.non_background_pixels > 0,
            "synthetic program should write visible text pixels"
        );
        assert!(runtime.error.is_none());
    }

    #[test]
    fn cli_rejects_mixed_smoke_roots() {
        let err = parse_cli([
            "--rom".to_owned(),
            "dragon32.rom".to_owned(),
            "--smoke-root".to_owned(),
            "tapes".to_owned(),
            "--bin-smoke-root".to_owned(),
            "bins".to_owned(),
            "--snapshot-smoke-root".to_owned(),
            "paks".to_owned(),
            "--disk-smoke-root".to_owned(),
            "disks".to_owned(),
        ])
        .expect_err("mixed smoke roots should fail");

        assert!(err.contains("cannot be combined"));
    }

    #[test]
    fn snapshot_smoke_classification_uses_stop_and_visible_pixels() {
        assert_eq!(
            classify_snapshot_smoke(StopReason::CycleLimit, 2, 1),
            SnapshotSmokeClassification::RunningVisible
        );
        assert_eq!(
            classify_snapshot_smoke(StopReason::CycleLimit, 1, 0),
            SnapshotSmokeClassification::RunningBlank
        );
        assert_eq!(
            classify_snapshot_smoke(StopReason::CpuHalted, 2, 1),
            SnapshotSmokeClassification::HaltedVisible
        );
        assert_eq!(
            framebuffer_stats(&[0xff00_0000, 0xff00_0000, 0xffff_ffff]),
            (2, 1)
        );
    }

    #[test]
    fn cli_rejects_invalid_smoke_joystick_options() {
        let bad_port = parse_cli([
            "--rom".to_owned(),
            "dragon32.rom".to_owned(),
            "--smoke-joystick".to_owned(),
            "3,fire,20".to_owned(),
        ])
        .expect_err("invalid joystick port should fail");
        assert!(bad_port.contains("expected 1 or 2"));

        let bad_control = parse_cli([
            "--rom".to_owned(),
            "dragon32.rom".to_owned(),
            "--smoke-joystick".to_owned(),
            "1,button,20".to_owned(),
        ])
        .expect_err("invalid joystick control should fail");
        assert!(bad_control.contains("expected up, down, left, right, fire, or idle"));

        let bad_axis = parse_cli([
            "--rom".to_owned(),
            "dragon32.rom".to_owned(),
            "--smoke-joystick-axis".to_owned(),
            "1,z,0.5,20".to_owned(),
        ])
        .expect_err("invalid joystick axis should fail");
        assert!(bad_axis.contains("expected x or y"));

        let bad_value = parse_cli([
            "--rom".to_owned(),
            "dragon32.rom".to_owned(),
            "--smoke-joystick-axis".to_owned(),
            "1,x,1.5,20".to_owned(),
        ])
        .expect_err("invalid joystick axis value should fail");
        assert!(bad_value.contains("must be a finite number from -1.0 to 1.0"));

        let bad_sweep_steps = parse_cli([
            "--rom".to_owned(),
            "dragon32.rom".to_owned(),
            "--smoke-joystick-axis-sweep".to_owned(),
            "1,x,-1.0,1.0,0,20".to_owned(),
        ])
        .expect_err("invalid joystick axis sweep steps should fail");
        assert!(bad_sweep_steps.contains("steps must be greater than zero"));
    }

    #[test]
    fn smoke_axis_values_match_shared_normalized_range() {
        assert_eq!(parse_smoke_axis_value("-1.0"), Ok(i16::MIN));
        assert_eq!(parse_smoke_axis_value("0.0"), Ok(0));
        assert_eq!(parse_smoke_axis_value("1.0"), Ok(i16::MAX));
    }

    #[test]
    fn smoke_axis_sweep_values_include_endpoints() {
        let sweep = SmokeJoystickAxisSweep {
            port: 1,
            axis: SmokeJoystickAxis::X,
            start: i16::MIN,
            end: i16::MAX,
            steps: 3,
            frames: 12,
        };

        assert_eq!(axis_sweep_value(sweep, 0), i16::MIN);
        assert_eq!(axis_sweep_value(sweep, 1), 0);
        assert_eq!(axis_sweep_value(sweep, 2), i16::MAX);
    }

    #[test]
    fn cli_parses_xroar_reference_options() {
        let cli = parse_cli([
            "--rom".to_owned(),
            "dragon32.rom".to_owned(),
            "--smoke-root".to_owned(),
            "tapes".to_owned(),
            "--xroar-bin".to_owned(),
            "xroar/src/xroar".to_owned(),
            "--xroar-reference-dir".to_owned(),
            "refs".to_owned(),
            "--xroar-motoroff".to_owned(),
            "2".to_owned(),
            "--xroar-settle-seconds".to_owned(),
            "2.5".to_owned(),
            "--xroar-timeout-seconds".to_owned(),
            "30".to_owned(),
        ])
        .expect("valid CLI should parse");

        assert_eq!(cli.xroar_bin, Some(PathBuf::from("xroar/src/xroar")));
        assert_eq!(cli.xroar_reference_dir, Some(PathBuf::from("refs")));
        assert_eq!(cli.xroar_motoroff, Some(2));
        assert_eq!(cli.xroar_settle_seconds, 2.5);
        assert_eq!(cli.xroar_timeout_seconds, 30.0);
    }

    #[test]
    fn xroar_reference_config_requires_bin_and_output_dir() {
        let missing_dir = parse_cli([
            "--rom".to_owned(),
            "dragon32.rom".to_owned(),
            "--xroar-bin".to_owned(),
            "xroar".to_owned(),
        ])
        .expect("CLI parsing should allow validation later");

        assert_eq!(
            xroar_reference_config(&missing_dir),
            Err("--xroar-reference-dir is required with --xroar-bin".to_owned())
        );
    }

    #[test]
    fn xroar_type_text_matches_dragon_load_command() {
        assert_eq!(
            xroar_type_text("CLOAD", Some("RUN")),
            Ok("CLOAD\rRUN\r".to_owned())
        );
        assert_eq!(xroar_type_text("CLOAD", None), Ok("CLOAD\r".to_owned()));
        assert_eq!(
            xroar_type_text("CLOADM", Some("EXEC")),
            Ok("CLOADM\rEXEC\r".to_owned())
        );
        assert_eq!(xroar_type_text("CLOADM", None), Ok("CLOADM\r".to_owned()));
        assert_eq!(default_xroar_motoroff("CLOAD", Some("RUN")), 2);
        assert_eq!(default_xroar_motoroff("CLOAD", None), 3);
        assert_eq!(default_xroar_motoroff("CLOADM", Some("EXEC")), 2);
        assert_eq!(default_xroar_motoroff("CLOADM", None), 2);
    }

    #[test]
    fn xroar_zoomed_screenshot_scales_active_area_without_downscaling() {
        let mut pixels =
            vec![0; TEXT_VISIBLE_FRAMEBUFFER_WIDTH * TEXT_VISIBLE_FRAMEBUFFER_HEIGHT * 4];
        let active_offset = (emu198x_motorola_vdg_6847::TEXT_TOP_BORDER_LINES
            * TEXT_VISIBLE_FRAMEBUFFER_WIDTH
            + emu198x_motorola_vdg_6847::TEXT_LEFT_BORDER_PIXELS)
            * 4;
        pixels[active_offset..active_offset + 4].copy_from_slice(&[0x12, 0x34, 0x56, 0xFF]);
        let frame = CapturedFrame {
            signal: None,
            timestamp: emu198x_shell::MachineTime(0),
            format: PixelFormat::Rgba8888,
            width: TEXT_VISIBLE_FRAMEBUFFER_WIDTH as u32,
            height: TEXT_VISIBLE_FRAMEBUFFER_HEIGHT as u32,
            palette: None,
            pixels,
        };

        let png = xroar_zoomed_png_bytes(&frame).expect("zoomed PNG should encode");
        let decoder = png::Decoder::new(std::io::Cursor::new(png));
        let mut reader = decoder
            .read_info()
            .expect("zoomed screenshot should decode");
        assert_eq!(reader.info().width, XROAR_ZOOMED_WIDTH);
        assert_eq!(reader.info().height, XROAR_ZOOMED_HEIGHT);
        let mut output = vec![
            0;
            reader
                .output_buffer_size()
                .expect("png buffer size fits in usize")
        ];
        let info = reader
            .next_frame(&mut output)
            .expect("zoomed screenshot should contain one frame");
        assert_eq!(&output[..4], &[0x12, 0x34, 0x56, 0xFF]);
        assert_eq!(&output[4..8], &[0x12, 0x34, 0x56, 0xFF]);
        assert_eq!(info.color_type, png::ColorType::Rgba);
    }

    #[test]
    fn xroar_zoomed_screenshot_accepts_pal_overscan_frames() {
        let mut pixels =
            vec![0; VDG_PAL_OVERSCAN_FRAMEBUFFER_WIDTH * VDG_PAL_OVERSCAN_FRAMEBUFFER_HEIGHT * 4];
        let active_offset = ((VDG_PAL_OVERSCAN_VISIBLE_Y
            + emu198x_motorola_vdg_6847::TEXT_TOP_BORDER_LINES)
            * VDG_PAL_OVERSCAN_FRAMEBUFFER_WIDTH
            + VDG_PAL_OVERSCAN_VISIBLE_X
            + emu198x_motorola_vdg_6847::TEXT_LEFT_BORDER_PIXELS * 2)
            * 4;
        pixels[active_offset..active_offset + 4].copy_from_slice(&[0xAB, 0xCD, 0xEF, 0xFF]);
        let frame = CapturedFrame {
            signal: None,
            timestamp: emu198x_shell::MachineTime(0),
            format: PixelFormat::Rgba8888,
            width: VDG_PAL_OVERSCAN_FRAMEBUFFER_WIDTH as u32,
            height: VDG_PAL_OVERSCAN_FRAMEBUFFER_HEIGHT as u32,
            palette: None,
            pixels,
        };

        let png = xroar_zoomed_png_bytes(&frame).expect("zoomed PNG should encode");
        let decoded = decode_png_rgba(&png).expect("zoomed screenshot should decode");
        assert_eq!(decoded.width, XROAR_ZOOMED_WIDTH);
        assert_eq!(decoded.height, XROAR_ZOOMED_HEIGHT);
        assert_eq!(&decoded.rgba[..4], &[0xAB, 0xCD, 0xEF, 0xFF]);
    }

    #[test]
    fn image_comparison_reports_dimension_and_pixel_differences() {
        let emu = DecodedImage {
            width: 2,
            height: 1,
            rgba: vec![0, 0, 0, 0xFF, 10, 20, 30, 0xFF],
        };
        let reference = DecodedImage {
            width: 2,
            height: 1,
            rgba: vec![0, 0, 0, 0xFF, 20, 10, 30, 0xFF],
        };

        let comparison = compare_images(&emu, &reference);

        assert!(comparison.dimensions_match);
        assert_eq!(comparison.compared_pixels, 2);
        assert_eq!(comparison.differing_pixels, 1);
        assert_eq!(comparison.differing_pixel_percent, 50.0);
        assert_eq!(comparison.max_channel_delta, 10);
        assert!((comparison.mean_abs_channel_delta - (20.0 / 6.0)).abs() < f64::EPSILON);
    }

    #[test]
    fn classifies_started_graphics_that_draws_after_settle() {
        let text_video = DragonVideoState {
            sam_video_mode: 0,
            sam_display_offset: 2,
            display_base: 0x0400,
            pia1_output_b: 0x07,
            pia1_ddr_b: 0xF8,
            pia1_control_b: 0x37,
            pia1_cb2: false,
        };
        let graphics_video = DragonVideoState {
            sam_video_mode: 6,
            sam_display_offset: 3,
            display_base: 0x0600,
            pia1_output_b: 0xE7,
            pia1_ddr_b: 0xF8,
            pia1_control_b: 0x37,
            pia1_cb2: false,
        };

        let classification = classify_runtime_smoke(RuntimeSmokeClassificationInput {
            command: "CLOAD",
            load_result: "ok",
            start_result: "visible-change",
            load_visible_change: true,
            visible_change_after_start: true,
            start_video_changed: true,
            start_settle_visible_change: true,
            basic_error: false,
            load_video: text_video,
            start_video: graphics_video,
        });

        assert_eq!(
            classification,
            RuntimeSmokeClassification::StartedGraphicsDrawing
        );
    }

    #[test]
    fn classifies_machine_code_autorun_after_load() {
        let video = DragonVideoState {
            sam_video_mode: 0,
            sam_display_offset: 2,
            display_base: 0x0400,
            pia1_output_b: 0x07,
            pia1_ddr_b: 0xF8,
            pia1_control_b: 0x37,
            pia1_cb2: false,
        };

        let classification = classify_runtime_smoke(RuntimeSmokeClassificationInput {
            command: "CLOADM",
            load_result: "ok",
            start_result: "already-running-after-load",
            load_visible_change: true,
            visible_change_after_start: false,
            start_video_changed: false,
            start_settle_visible_change: false,
            basic_error: false,
            load_video: video,
            start_video: video,
        });

        assert_eq!(
            classification,
            RuntimeSmokeClassification::MachineCodeRunningAfterLoad
        );
    }

    #[test]
    fn load_rom_accepts_zip_archives() {
        let rom = rom_with_reset_vector(0x8000);
        let path = env::temp_dir().join(format!(
            "emu198x-dragon-rom-test-{}.zip",
            std::process::id()
        ));

        let file = fs::File::create(&path).expect("test zip should be creatable");
        let mut zip = zip::ZipWriter::new(file);
        zip.start_file("dragon32.rom", zip::write::SimpleFileOptions::default())
            .expect("zip entry should start");
        zip.write_all(&rom).expect("zip entry should be writable");
        zip.finish().expect("zip should finish");

        let loaded = load_rom(&path).expect("zip ROM should load");
        fs::remove_file(&path).expect("test zip should be removable");

        assert_eq!(loaded, rom);
    }

    fn synthetic_visible_bin() -> Vec<u8> {
        let load_address = 0x2800_u16;
        let mut payload = vec![0x86, 0xBF]; // LDA #$BF: solid semigraphics block.
        for addr in 0x0400_u16..0x0420 {
            let [hi, lo] = addr.to_be_bytes();
            payload.extend_from_slice(&[0xB7, hi, lo]); // STA addr
        }
        payload.extend_from_slice(&[0x20, 0xFE]); // BRA *: remain visibly running.

        let len = u16::try_from(payload.len()).expect("test payload should fit in BIN header");
        let [load_hi, load_lo] = load_address.to_be_bytes();
        let [len_hi, len_lo] = len.to_be_bytes();
        let mut bytes = vec![
            0x55, 0x02, load_hi, load_lo, len_hi, len_lo, load_hi, load_lo, 0xAA,
        ];
        bytes.extend_from_slice(&payload);
        bytes
    }

    fn temp_test_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after Unix epoch")
            .as_nanos();
        env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()))
    }

    fn existing_env_path(var: &str) -> Option<PathBuf> {
        let path = PathBuf::from(env::var_os(var)?);
        if path.exists() { Some(path) } else { None }
    }
}
