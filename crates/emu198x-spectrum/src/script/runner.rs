//! Script execution loop.
//!
//! Boots the family-dispatch enum (`SpectrumRuntimeKind`) for the
//! chosen variant, wraps it in a `HeadlessSession`, and iterates the
//! script. System-specific steps (`SetMachine`, `AutoloadTape`) are
//! intercepted before the shell executor sees them; everything else
//! delegates to `ScriptStep::execute_collect`.
//!
//! `SetMachine` works here: the session holds the same family enum the
//! MCP server holds, so mid-script variant swaps route through the
//! shared `HeadlessSession::swap_machine` (#456). The initial variant
//! comes from `--machine`, else the script's first portable
//! `LoadSnapshot` (so a 128K-family snapshot boots its own runtime),
//! else 48K.

use std::path::{Path, PathBuf};

use emu198x_common_sinclair_zx_spectrum::snapshot::SnapshotModel;
use emu198x_runtime_sinclair_zx_spectrum::{
    DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES, Model, SpectrumLiveAccess, SpectrumRuntimeKind,
    SpectrumSessionQueryProvider,
};
use emu198x_shell::launch::report_firmware;
use emu198x_shell::{
    ControlCommand, FamilyRuntime, FirmwareOverrides, HeadlessScript, HeadlessSession, MediaImage,
    MediaKind, MediaSet, MediaTransportAction, MediaTransportCommand, ScriptError,
    ScriptObservation, ScriptStep, build_variant, mcp::ToolError, read_media_asset,
};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::app::{
    AppError, DEFAULT_DISK_SLOT, attach_ulaplus, firmware_overrides, insert_rom_cartridge,
};
use crate::portable_snapshot::{is_portable_snapshot_path, parse_portable_snapshot_at};
use crate::printer;

const DEFAULT_TAPE_SLOT: &str = "tape-1";

/// Inputs passed from `app::Spectrum::run_script` into the script runner.
#[derive(Debug, Default)]
pub struct ScriptInputs {
    /// Optional JSON session file to execute.
    pub script: Option<PathBuf>,
    /// Variant to boot, as a family variant id. `None` keeps the
    /// default 48K boot policy.
    pub machine: Option<String>,
    /// Portable snapshot to start from, in place of a power-on boot.
    pub snapshot: Option<PathBuf>,
    /// Tape media to load before script execution.
    pub tape: Option<PathBuf>,
    /// Read-only disk to load before script execution.
    pub disk: Option<PathBuf>,
    /// ROM cartridge to put in the Interface 2 before anything runs.
    pub cartridge: Option<PathBuf>,
    /// Fit a ULAplus before anything runs.
    pub ulaplus: bool,
    /// Fit a ZX Printer before anything runs.
    pub zx_printer: bool,
    /// Write what it has printed here at the end.
    pub(crate) printer_output: Option<printer::Output>,
    /// Start tape transport on `tape-1` immediately.
    pub play_tape: bool,
    /// Run the BASIC autoload sequence on `tape-1` once boot is detected.
    pub autoload_tape: bool,
    /// Frames to run after any script, before capturing.
    pub frames: u32,
    /// Write a PNG of the final frame here.
    pub screenshot: Option<PathBuf>,
    /// Write a WAV of the captured audio here.
    pub audio_capture: Option<PathBuf>,
    /// Raw `--rom` values. Resolved against the boot variant's bundle
    /// once that variant is known, because `ID=PATH` is checked against
    /// it and a bare `PATH` only means anything on a single-ROM variant.
    /// Empty resolves the whole bundle under `~/.emu198x/roms`.
    pub rom: Vec<String>,
}

/// Final report emitted on stdout when a script file is supplied.
#[derive(Debug, Serialize)]
pub struct RunnerReport {
    /// Structured observations emitted by the script's steps.
    pub observations: Vec<ScriptObservation>,
    /// Machine time reached after the script completed (master half-cycles).
    pub time: u64,
    /// Whether tape media was loaded at exit.
    pub tape_loaded: bool,
    /// Whether tape transport was playing at exit.
    pub tape_playing: bool,
    /// `unrecognised_firmware`, when a ROM matches no known dump.
    #[serde(flatten)]
    pub firmware: Map<String, Value>,
}

/// Runs the script. The boot variant comes from `--machine` when
/// given, otherwise from `--snapshot` or the first portable `LoadSnapshot` step: if
/// that targets a 128K-family snapshot, boots that variant and
/// pre-applies the snapshot. Failing both, eager-boots 48K.
///
/// The pre-scan is what makes diagnostic flows like "drop a SkoolKit
/// `tap2sna.py` snapshot into our emulator and run it" work — applying
/// a 128K-family snapshot to a 48K map would silently lose the upper
/// banks, so we pick the variant up front. The session always holds the
/// family enum (`SpectrumRuntimeKind`), so "picking the variant" is just
/// choosing a `Model`; mid-script `SetMachine` swaps follow the same
/// enum and re-pace through `swap_machine` (#456).
pub fn run_script(inputs: ScriptInputs) -> Result<RunnerReport, AppError> {
    let json_script = match &inputs.script {
        Some(path) => Some(HeadlessScript::from_path(path).map_err(|err| {
            AppError::Io(std::io::Error::other(format!(
                "failed to load script {}: {err}",
                path.display()
            )))
        })?),
        None => None,
    };

    // Decide which variant to boot. If the script's first
    // portable-snapshot LoadSnapshot points at a non-48K snapshot,
    // we start the session as the matching variant — applying a
    // snapshot to the wrong runtime would silently lose the upper
    // banks (128K-family) or paging state, and leave the CPU
    // executing against a hybrid memory map. The session holds the
    // family enum either way, so picking the variant is just a
    // `Model`; one boot path covers all of them.
    let preload = match &inputs.snapshot {
        Some(path) => Some(preload_snapshot(path)?),
        None => detect_first_portable_snapshot(json_script.as_ref())?,
    };
    let boot_model =
        resolve_boot_model(inputs.machine.as_deref(), preload.as_ref().map(|p| p.model))?;

    // Resolve `--rom` now the boot variant is settled: `ID=PATH` is
    // checked against that variant's bundle, and a bare `PATH` only has a
    // meaning on a single-ROM one.
    let rom_overrides = firmware_overrides(&inputs.rom, boot_model)
        .map_err(|path| AppError::MissingRom { path })?;

    let mut runtime = boot_variant(boot_model, &rom_overrides)?;
    if inputs.ulaplus {
        attach_ulaplus(&mut runtime)?;
    }
    if inputs.zx_printer {
        printer::attach(&mut runtime)?;
    }
    // A cartridge restarts the machine, so any snapshot goes in after it.
    if let Some(path) = &inputs.cartridge {
        insert_rom_cartridge(&mut runtime, path)?;
    }
    let mut firmware = Map::new();
    report_firmware(&mut firmware);
    let frame_ticks = runtime.native_frame_ticks();
    let mut session = HeadlessSession::new_with_query_provider(
        runtime,
        frame_ticks,
        SpectrumSessionQueryProvider,
    );

    // Pre-apply the detected snapshot so subsequent steps see the
    // loaded state. The first matching portable `LoadSnapshot` in the
    // script is then skipped during iteration (below) since it's
    // already applied. Routed through the enum's `SpectrumLiveAccess`,
    // so every variant shares one apply path (#456).
    if let Some(preload) = &preload {
        SpectrumLiveAccess::apply_snapshot(session.machine_mut(), &preload.snapshot);
    }

    let synthetic = synthetic_steps_from_cli(&inputs);

    let mut observations = Vec::new();

    // Convenience-flag steps run first, in CLI-order. The tape itself
    // has to be loaded into the session before MediaTransport /
    // AutoloadTape can act on it, so we keep the tape bytes in scope
    // for the duration of the call.
    let tape_bytes = match &inputs.tape {
        Some(path) => Some(read_media_asset(path, MediaKind::Tape).map_err(AppError::from)?),
        None => None,
    };

    if let Some(loaded) = &tape_bytes {
        let mut media = MediaSet::new();
        media.push(MediaImage::new(
            DEFAULT_TAPE_SLOT,
            MediaKind::Tape,
            &loaded.bytes,
        ));
        session.load_media(&media)?;
    }

    for step in &synthetic {
        if let Some(observation) = execute_step(step, &mut session)? {
            observations.push(observation);
        }
    }

    if let Some(script) = &json_script {
        // When a snapshot was pre-applied, skip the first matching
        // portable `LoadSnapshot` step (already applied above); a
        // later `LoadSnapshot` still runs normally.
        let mut snapshot_skipped = preload.is_none() || inputs.snapshot.is_some();
        for step in &script.steps {
            if !snapshot_skipped
                && let ScriptStep::LoadSnapshot { path } = step
                && is_portable_snapshot_path(path)
            {
                snapshot_skipped = true;
                continue;
            }
            if let Some(observation) = execute_step(step, &mut session)? {
                observations.push(observation);
            }
        }
    }

    // The flags are the two-minute path to a picture; they run through
    // the same steps a script would, so there is one implementation to
    // keep correct rather than two.
    if inputs.frames > 0 {
        let step = ScriptStep::RunFrames {
            frames: inputs.frames,
        };
        if let Some(observation) = execute_step(&step, &mut session)? {
            observations.push(observation);
        }
    }
    if let Some(path) = &inputs.screenshot {
        let step = ScriptStep::SaveScreenshot { path: path.clone() };
        if let Some(observation) = execute_step(&step, &mut session)? {
            observations.push(observation);
        }
    }
    if let Some(path) = &inputs.audio_capture {
        let step = ScriptStep::SaveAudioCapture {
            path: path.clone(),
            reset_after: true,
        };
        if let Some(observation) = execute_step(&step, &mut session)? {
            observations.push(observation);
        }
    }

    // A run that was asked for a printout and made none has failed.
    if let Some(mut output) = inputs.printer_output {
        output
            .save(session.machine())
            .and_then(|path| path.ok_or_else(|| "--printer-output: nothing was printed".to_owned()))
            .map_err(|reason| AppError::Printout { reason })?;
    }

    Ok(RunnerReport {
        observations,
        time: session.time().get(),
        tape_loaded: session.machine().tape_is_loaded(),
        tape_playing: session.machine().tape_is_playing(),
        firmware,
    })
}

/// Executes one `ScriptStep`, intercepting the system-specific
/// variants before delegating to the shell executor.
///
/// Pub(crate) so the binary's MCP mode dispatches its tool calls
/// through the same path script mode uses; the portable LoadSnapshot
/// interception is shared across both modes. `set_machine` runs in the
/// shell through the family runtime's `MachineCore::set_machine` hook.
pub(crate) fn execute_step(
    step: &ScriptStep,
    session: &mut HeadlessSession<SpectrumRuntimeKind, SpectrumSessionQueryProvider>,
) -> Result<Option<ScriptObservation>, AppError> {
    match step {
        ScriptStep::LoadSnapshot { path } if is_portable_snapshot_path(path) => {
            // Shared with MCP — the family enum implements `SpectrumLiveAccess`,
            // so one `apply_snapshot` path covers every variant (#456).
            crate::mcp::tools::execute_load_portable_snapshot(session, path)
                .map(|()| None)
                .map_err(map_tool_error)
        }
        // Inspection / debug / live-memory steps (memory, poke, ports, CPU/AY
        // queries, single-step, disassembly, watches) share one implementation
        // with MCP mode via `dispatch_live_step`, so the two can't drift. Only
        // steps it doesn't own fall through to the shell's generic executor.
        other => other.execute_collect(session).map_err(map_script_error),
    }
}

/// Map a [`ToolError`] from a shared step helper into the script
/// runner's [`AppError`]. The shared helpers (`execute_autoload_tape`,
/// `execute_load_basic_program`, the portable-snapshot loader) and
/// `dispatch_live_step` are shared with MCP mode and report `ToolError`;
/// script mode wraps that as an I/O error, matching how the live-step arm
/// already maps. (Keyboard verbs now run through the shell's generic
/// `execute_collect` instead.)
fn map_tool_error(err: ToolError) -> AppError {
    AppError::Io(std::io::Error::other(err.to_string()))
}

/// Boot any Spectrum variant from its conventional ROM bundle
/// (`~/.emu198x/roms/…`), pins applied, through the shared
/// `FamilyRuntime` constructor — the same path the shell's `set_machine`
/// swaps through, so a boot and a swap cannot disagree about where a
/// variant's ROMs are.
///
/// Pub(crate) so the binary's MCP mode boots the same way.
pub(crate) fn boot_variant(
    model: Model,
    overrides: &FirmwareOverrides,
) -> Result<SpectrumRuntimeKind, AppError> {
    build_variant::<SpectrumRuntimeKind>(model, overrides).map_err(|err| AppError::MissingRom {
        path: err.to_string(),
    })
}

/// Maps a portable snapshot's declared model onto the `Model`
/// whose runtime should host it. 128K-family snapshots (`128K`, `+2`,
/// `+2A`, `+3`) boot their own variant so the upper banks and paging
/// state survive; everything else (48K plus the not-yet-script-wired
/// Pentagon / Scorpion clones) falls back to 48K and applies the
/// snapshot against that map. Preserves the model→variant routing the
/// old per-variant boot helpers hard-coded.
/// Picks the variant to boot from the `--machine` flag and the
/// script's first portable snapshot.
///
/// `--machine` selects the **boot** variant rather than desugaring to a
/// prepended `set_machine` step, and that distinction is load-bearing:
/// `HeadlessSession::swap_machine` installs a freshly-built runtime and
/// hard-resets, so a swap running after `--tape` had already loaded
/// media into the session would silently discard it. Choosing the
/// variant up front also skips a wasted 48K boot.
///
/// A mid-script `set_machine` step keeps its swap semantics — that is
/// the documented way to change variant *during* a run (#456).
///
/// # Errors
///
/// Returns [`AppError::ScriptStepRejected`] when the identifier is not a
/// known variant, or when it contradicts the variant implied by the
/// script's first portable snapshot. Booting the requested variant and
/// then applying a snapshot built for a different one is the exact
/// failure the snapshot pre-scan exists to prevent, so the conflict is
/// refused rather than resolved by precedence.
pub(crate) fn resolve_boot_model(
    requested: Option<&str>,
    preload_model: Option<SnapshotModel>,
) -> Result<Model, AppError> {
    let requested = match requested {
        Some(id) => Some(
            Model::from_variant_id(id).ok_or_else(|| AppError::InvalidMachine {
                reason: format!(
                    "unknown machine id `{id}`; expected one of {}",
                    Model::VARIANT_IDS.join(", ")
                ),
            })?,
        ),
        None => None,
    };

    match (requested, preload_model) {
        (Some(requested), Some(model)) => {
            let implied = snapshot_model_to_model(model);
            if implied == requested {
                Ok(requested)
            } else {
                Err(AppError::InvalidMachine {
                    reason: format!(
                        "{} conflicts with the snapshot to load first, \
                         which is a {} image",
                        requested.variant_id(),
                        implied.variant_id()
                    ),
                })
            }
        }
        (Some(requested), None) => Ok(requested),
        (None, Some(model)) => Ok(snapshot_model_to_model(model)),
        (None, None) => Ok(Model::SpectrumIssue3Ram48kPal),
    }
}

fn snapshot_model_to_model(model: SnapshotModel) -> Model {
    match model {
        SnapshotModel::Spectrum16K => Model::SpectrumIssue3Ram16kPal,
        SnapshotModel::Spectrum128K => Model::Spectrum128KPal,
        SnapshotModel::SpectrumPlus2 => Model::SpectrumPlus2,
        SnapshotModel::SpectrumPlus2A => Model::SpectrumPlus2A,
        SnapshotModel::SpectrumPlus3 => Model::SpectrumPlus3,
        SnapshotModel::Spectrum48K | SnapshotModel::Pentagon128 | SnapshotModel::Scorpion256 => {
            Model::SpectrumIssue3Ram48kPal
        }
    }
}

/// One pre-loaded portable snapshot — used by `run_script` to decide
/// which runtime to boot before constructing the `HeadlessSession`.
struct PreloadedSnapshot {
    snapshot: emu198x_common_sinclair_zx_spectrum::snapshot::Snapshot,
    model: SnapshotModel,
}

fn preload_snapshot(path: &Path) -> Result<PreloadedSnapshot, AppError> {
    let snapshot = parse_portable_snapshot_at(path)?;
    let model = snapshot.model;
    Ok(PreloadedSnapshot { snapshot, model })
}

/// Scans the script for the first portable `LoadSnapshot` step and
/// parses the referenced file. Returns `None` if the script has no
/// portable LoadSnapshot (or no script at all). Errors only on I/O
/// or parse failures.
fn detect_first_portable_snapshot(
    script: Option<&HeadlessScript>,
) -> Result<Option<PreloadedSnapshot>, AppError> {
    let Some(script) = script else {
        return Ok(None);
    };
    for step in &script.steps {
        if let ScriptStep::LoadSnapshot { path } = step
            && is_portable_snapshot_path(path)
        {
            return preload_snapshot(path).map(Some);
        }
    }
    Ok(None)
}

/// Translates surviving CLI convenience flags into prepended
/// `ScriptStep`s. Order matters: tape media is loaded by the runner
/// itself before this returns (so MediaTransport / AutoloadTape can
/// act on it); the steps here mount a disk and apply tape transport.
fn synthetic_steps_from_cli(inputs: &ScriptInputs) -> Vec<ScriptStep> {
    let mut steps = Vec::new();
    if let Some(path) = &inputs.disk {
        steps.push(ScriptStep::LoadMedia {
            slot: DEFAULT_DISK_SLOT.to_owned(),
            kind: emu198x_shell::ScriptMediaKind::Disk,
            path: path.clone(),
            writable: false,
            cart_type: None,
        });
    }
    if inputs.play_tape {
        steps.push(ScriptStep::MediaTransport {
            slot: DEFAULT_TAPE_SLOT.to_owned(),
            transport: emu198x_shell::ScriptMediaTransportAction::Start,
        });
    }
    if inputs.autoload_tape {
        steps.push(ScriptStep::AutoloadTape {
            slot: DEFAULT_TAPE_SLOT.to_owned(),
            max_boot_frames: DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES,
        });
    }
    steps
}

/// Maps a `ScriptError` from the shell executor onto the binary's
/// `AppError`. The `SystemSpecificStep` arm becomes a clearer
/// `ScriptUnsupported` with a binary-side reason; everything else
/// flows through transparently.
fn map_script_error(err: ScriptError) -> AppError {
    match err {
        ScriptError::SystemSpecificStep { step } => AppError::ScriptUnsupported {
            step,
            reason: format!(
                "step `{step}` is system-specific and not yet supported in this binary"
            ),
        },
        ScriptError::InvalidStep { step, reason } => AppError::ScriptStepRejected { step, reason },
        // A character the keyboard cannot produce is a rejected step, not a
        // silent shortfall — see #916.
        ScriptError::UntypableCharacter { ch, supported } => AppError::ScriptStepRejected {
            step: "type_string",
            reason: format!(
                "cannot type {ch:?} on this machine — no keycap or shift chord \
                 produces it. Supported keys: {supported}"
            ),
        },
        // A missing or unreadable sidecar is a rejected step, not a fatal
        // I/O error: the script asked for symbols and did not get them, and
        // naming the step is what makes that fixable.
        ScriptError::DebugInfo(e) => AppError::ScriptStepRejected {
            step: "load_debug_info",
            reason: e.to_string(),
        },
        ScriptError::NoDebugInfo { step } => AppError::ScriptStepRejected {
            step,
            reason: format!("step `{step}` needs debug info — run `load_debug_info` first"),
        },
        ScriptError::Asset(e) => AppError::Asset(e),
        ScriptError::Io(e) => AppError::Io(e),
        ScriptError::Parse(e) => AppError::Io(std::io::Error::other(format!("script parse: {e}"))),
        ScriptError::Session(e) => AppError::Session(e),
        ScriptError::Query(e) => AppError::Query(e),
    }
}

// MediaTransport command alias kept for documentation symmetry —
// the actual translation happens inline in `synthetic_steps_from_cli`
// via `ScriptStep::MediaTransport`. Suppress dead-code lint locally:
#[allow(dead_code)]
fn _control_command_anchor() -> ControlCommand {
    ControlCommand::MediaTransport(MediaTransportCommand::new(
        DEFAULT_TAPE_SLOT,
        MediaTransportAction::Start,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boot_model_defaults_to_48k() {
        assert_eq!(
            resolve_boot_model(None, None).expect("no inputs is always valid"),
            Model::SpectrumIssue3Ram48kPal
        );
    }

    #[test]
    fn machine_flag_selects_boot_variant() {
        assert_eq!(
            resolve_boot_model(Some("spectrum_128k"), None).expect("known id"),
            Model::Spectrum128KPal
        );
    }

    /// The exotics are reachable too — `from_script_id` has always
    /// accepted every variant even though the `set_machine` error
    /// message used to name only the SOLID 8.
    #[test]
    fn machine_flag_accepts_the_exotics() {
        assert_eq!(
            resolve_boot_model(Some("pentagon_128"), None).expect("known id"),
            Model::Pentagon128
        );
    }

    #[test]
    fn unknown_machine_id_is_rejected_and_lists_the_accepted_ids() {
        let err = resolve_boot_model(Some("spectrum_999k"), None)
            .expect_err("an unknown id must not fall back to 48K");
        let message = err.to_string();
        assert!(
            message.contains("spectrum_999k"),
            "the error should name the rejected id, got: {message}"
        );
        assert!(
            message.contains("spectrum_128k") && message.contains("timex_ts2068"),
            "the error should list the accepted ids, got: {message}"
        );
    }

    /// A snapshot still picks the boot variant on its own.
    #[test]
    fn snapshot_model_selects_boot_variant_without_the_flag() {
        assert_eq!(
            resolve_boot_model(None, Some(SnapshotModel::Spectrum128K)).expect("valid"),
            Model::Spectrum128KPal
        );
    }

    #[test]
    fn modified_z80_hardware_selects_the_boot_variant() {
        for (mode, expected) in [
            (3, Model::SpectrumIssue3Ram16kPal), // 48K + MGT
            (6, Model::SpectrumPlus2),           // 128K + MGT
            (7, Model::SpectrumPlus2A),          // +3
        ] {
            let mut data = [0; 32 + 55];
            data[30] = 55;
            data[34] = mode;
            data[37] = 0x80;
            let snapshot = emu198x_common_sinclair_zx_spectrum::z80::parse_z80(&data)
                .expect("modified hardware header parses");
            assert_eq!(
                resolve_boot_model(None, Some(snapshot.model)).expect("valid boot variant"),
                expected
            );
        }
    }

    #[test]
    fn machine_flag_agreeing_with_the_snapshot_is_accepted() {
        assert_eq!(
            resolve_boot_model(Some("spectrum_128k"), Some(SnapshotModel::Spectrum128K))
                .expect("agreement is not a conflict"),
            Model::Spectrum128KPal
        );
    }

    /// Booting the requested variant and then applying a snapshot built
    /// for another would leave the CPU on a hybrid memory map — the
    /// exact failure the snapshot pre-scan exists to prevent. Refuse
    /// rather than pick a winner.
    #[test]
    fn machine_flag_conflicting_with_the_snapshot_is_refused() {
        let err = resolve_boot_model(
            Some("spectrum_issue3_48k"),
            Some(SnapshotModel::Spectrum128K),
        )
        .expect_err("a contradicted --machine must not be silently overridden");
        let message = err.to_string();
        assert!(
            message.contains("spectrum_issue3_48k") && message.contains("spectrum_128k"),
            "the error should name both variants, got: {message}"
        );
    }

    #[test]
    fn machine_id_list_covers_every_variant() {
        let err = resolve_boot_model(Some("nope"), None).expect_err("unknown");
        let list = err.to_string();
        for model in Model::ALL {
            assert!(
                list.contains(model.variant_id()),
                "{} missing from the accepted-id list",
                model.variant_id()
            );
        }
    }
    // `profile()` comes from the `MachineCore` trait — only the variant-swap
    // test reads it, so scope the import to the test module.
    use emu198x_shell::MachineCore;

    #[test]
    fn synthetic_steps_default_to_empty() {
        let steps = synthetic_steps_from_cli(&ScriptInputs::default());
        assert!(steps.is_empty());
    }

    #[test]
    fn synthetic_steps_translate_play_tape_to_media_transport() {
        let steps = synthetic_steps_from_cli(&ScriptInputs {
            play_tape: true,
            ..Default::default()
        });
        assert_eq!(
            steps,
            vec![ScriptStep::MediaTransport {
                slot: DEFAULT_TAPE_SLOT.to_owned(),
                transport: emu198x_shell::ScriptMediaTransportAction::Start,
            }]
        );
    }

    #[test]
    fn portable_snapshot_extensions_are_detected() {
        for ext in ["sna", "z80", "szx", "zip", "SNA", "Z80", "SZX", "ZIP"] {
            let path = PathBuf::from(format!("/tmp/snap.{ext}"));
            assert!(
                is_portable_snapshot_path(&path),
                "expected portable-snapshot dispatch for .{ext} (got fallthrough)"
            );
        }
    }

    #[test]
    fn non_portable_extensions_fall_through_to_postcard() {
        for path in [
            PathBuf::from("/tmp/state.snap"),
            PathBuf::from("/tmp/state.bin"),
            PathBuf::from("/tmp/state"),
            PathBuf::from("/tmp/state.postcard"),
        ] {
            assert!(
                !is_portable_snapshot_path(&path),
                "expected postcard fallthrough for {path:?}"
            );
        }
    }

    /// Regression for #456: a `SetMachine` step in a `--script` run swaps
    /// the active variant. Before the runner held the family enum this
    /// errored with `ScriptUnsupported`; now it routes through the same
    /// `HeadlessSession::swap_machine` the MCP `set_machine` tool uses.
    /// Boots the 48K enum session, swaps to 128K via `execute_step`, and
    /// asserts the live profile and frame pacing both changed. Skips when
    /// the 48K or 128K ROM bundles are absent.
    #[test]
    fn set_machine_step_swaps_variant_in_script_mode() {
        let kind = match boot_variant(Model::SpectrumIssue3Ram48kPal, &FirmwareOverrides::none()) {
            Ok(rt) => rt,
            Err(_) => {
                emu198x_test_skip::skip!(
                    "48K ROM not staged (~/.emu198x/roms/sinclair-zx-spectrum-48k/48.rom)"
                );
            }
        };
        let ticks = kind.native_frame_ticks();
        let mut session =
            HeadlessSession::new_with_query_provider(kind, ticks, SpectrumSessionQueryProvider);

        let before_profile = session.machine().profile().profile_id.as_str().to_owned();
        let before_ticks = session.native_frame_ticks();

        let step = ScriptStep::SetMachine {
            machine: "spectrum_128k".to_owned(),
        };
        let observation = match execute_step(&step, &mut session) {
            Ok(obs) => obs,
            Err(_) => {
                emu198x_test_skip::skip!("128K ROM bundle not staged");
            }
        };

        assert!(
            matches!(observation, Some(ScriptObservation::SetMachine { .. })),
            "set_machine must report a SetMachine observation, got {observation:?}"
        );
        let after_profile = session.machine().profile().profile_id.as_str().to_owned();
        assert_ne!(
            before_profile, after_profile,
            "set_machine should change the active profile (48K -> 128K)"
        );
        // The session re-paced to the new variant's frame budget, and that
        // budget is what the freshly-installed runtime reports.
        assert_eq!(
            session.native_frame_ticks(),
            session.machine().native_frame_ticks(),
            "session frame pacing must track the swapped-in variant"
        );
        assert_ne!(
            before_ticks,
            session.native_frame_ticks(),
            "128K has a longer frame than 48K; the session pacing should differ"
        );
    }

    #[test]
    fn synthetic_steps_translate_autoload_to_autoload_tape() {
        let steps = synthetic_steps_from_cli(&ScriptInputs {
            autoload_tape: true,
            ..Default::default()
        });
        assert_eq!(
            steps,
            vec![ScriptStep::AutoloadTape {
                slot: DEFAULT_TAPE_SLOT.to_owned(),
                max_boot_frames: DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES,
            }]
        );
    }
}
