//! Interactive UI mode — the Spectrum on the shared `emu198x-ui` harness.
//!
//! This replaces the former bespoke `ui/` module (winit + wgpu + muda by hand)
//! with a thin [`UiSystem`] descriptor over the family-enum runtime
//! ([`SpectrumRuntimeKind`]). The harness owns the window, video filters, framed
//! audio, gamepad/keyboard plumbing, the native menu, save-states, tape
//! transport, and live variant switching; this file supplies only the
//! Spectrum-specific knobs:
//!
//! - **Keyboard**: [`map_spectrum_keys`] maps host keys to the 8×5 matrix,
//!   including the membrane-wired cursor combos (Caps + 5/6/7/8).
//! - **Gamepad**: per-variant routing — Kempston (port 0) on the Kempston-
//!   bearing machines, Sinclair Interface 2 (port 1) on +2A/+2B/+3, which can't
//!   host a Kempston. Both [`button_map`](UiSystem::button_map) and
//!   [`axis_map`](UiSystem::axis_map) switch with the active variant.
//! - **Variants**: all 13 [`Model`]s as the Machine-menu radio;
//!   [`switch_variant`](UiSystem::switch_variant) rebuilds the runtime via
//!   `from_firmware`, the same recipe as the MCP `set_machine` tool.
//! - **Tape**: F9/F10 transport + F11 turbo come free from the harness, gated on
//!   the `tape-1` slot; [`tape_playing`](UiSystem::tape_playing) drives turbo.
//! - **Snapshots**: File → Open State… loads `.sna`/`.z80` (parsed + applied) or
//!   the internal `.emu198x-state` (restored), via [`load_state_file`].
//!
//! Compiled only with the `ui` Cargo feature; the shared launcher opens the
//! window when no automation flag is given, booting the variant `--machine`
//! names (48K by default) through [`crate::app::Spectrum::build_runtime`].

use std::borrow::Cow;
use std::path::Path;
use std::time::Duration;

use emu198x_common_sinclair_zx_spectrum::timing::{SCREEN_HEIGHT, SCREEN_WIDTH};
use emu198x_runtime_sinclair_zx_spectrum::{Model, SpectrumLiveAccess, SpectrumRuntimeKind};
use emu198x_shell::{
    FirmwareOverrides, MachineCore, MachineError, MediaKind, build_variant, read_media_asset,
};
use emu198x_ui::launch::UiApp;
use emu198x_ui::{
    AxisInputMap, AxisTarget, ButtonInputMap, ButtonTarget, HostAxis, HostControl, KeyCode,
    MediaEvent, UiSystem, VariantInfo,
};

use crate::app::{DEFAULT_DISK_SLOT, Spectrum, has_beta_disk};
use crate::printer;

const DEFAULT_SCALE: u32 = 2;

// ---- Gamepad maps (lifted from the bespoke runner, unchanged) --------------

/// Host gamepad → Kempston joystick (port 0). The runtime's
/// `kempston_button_from_name` aliases "fire"/"button1"/"a" to the fire bit.
const KEMPSTON_BUTTONS: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::Up, ButtonTarget::new(0, "up")),
    (HostControl::Down, ButtonTarget::new(0, "down")),
    (HostControl::Left, ButtonTarget::new(0, "left")),
    (HostControl::Right, ButtonTarget::new(0, "right")),
    (HostControl::South, ButtonTarget::new(0, "fire")),
    (HostControl::East, ButtonTarget::new(0, "fire")),
]);
const KEMPSTON_AXES: AxisInputMap = AxisInputMap::new(&[
    (HostAxis::LeftStickX, AxisTarget::new(0, "horizontal")),
    (HostAxis::LeftStickY, AxisTarget::new(0, "vertical")),
]);

/// Host gamepad → Sinclair Interface 2 port 1 (keys 6/7/8/9/0). The +2A/+2B/+3
/// broke the rear-connector pinout in 1987 and can't host a Kempston; their
/// built-in side joystick ports are wired to the keyboard matrix.
const IF2_BUTTONS: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::Up, ButtonTarget::new(1, "up")),
    (HostControl::Down, ButtonTarget::new(1, "down")),
    (HostControl::Left, ButtonTarget::new(1, "left")),
    (HostControl::Right, ButtonTarget::new(1, "right")),
    (HostControl::South, ButtonTarget::new(1, "fire")),
    (HostControl::East, ButtonTarget::new(1, "fire")),
]);
const IF2_AXES: AxisInputMap = AxisInputMap::new(&[
    (HostAxis::LeftStickX, AxisTarget::new(1, "horizontal")),
    (HostAxis::LeftStickY, AxisTarget::new(1, "vertical")),
]);

/// `true` for the Amstrad-class machines that route the gamepad through IF2.
/// Whether a model's machine hosts the Kempston mouse: the 48K- and
/// 128K-class machines.
fn hosts_kempston_mouse(model: Model) -> bool {
    model.physical_board().is_some()
        || matches!(model, Model::Spectrum128KPal | Model::SpectrumPlus2)
}

fn uses_if2(model: Model) -> bool {
    matches!(
        model,
        Model::SpectrumPlus2A | Model::SpectrumPlus2B | Model::SpectrumPlus3
    )
}

/// Maps one physical host key to one or more Spectrum-matrix key names.
/// Multiple names produce hardware-correct combos: the cursor keys close
/// Caps Shift + 5/6/7/8 exactly as a Spectrum+ membrane does.
fn map_spectrum_keys(code: KeyCode) -> Option<&'static [&'static str]> {
    Some(match code {
        KeyCode::KeyA => &["a"],
        KeyCode::KeyB => &["b"],
        KeyCode::KeyC => &["c"],
        KeyCode::KeyD => &["d"],
        KeyCode::KeyE => &["e"],
        KeyCode::KeyF => &["f"],
        KeyCode::KeyG => &["g"],
        KeyCode::KeyH => &["h"],
        KeyCode::KeyI => &["i"],
        KeyCode::KeyJ => &["j"],
        KeyCode::KeyK => &["k"],
        KeyCode::KeyL => &["l"],
        KeyCode::KeyM => &["m"],
        KeyCode::KeyN => &["n"],
        KeyCode::KeyO => &["o"],
        KeyCode::KeyP => &["p"],
        KeyCode::KeyQ => &["q"],
        KeyCode::KeyR => &["r"],
        KeyCode::KeyS => &["s"],
        KeyCode::KeyT => &["t"],
        KeyCode::KeyU => &["u"],
        KeyCode::KeyV => &["v"],
        KeyCode::KeyW => &["w"],
        KeyCode::KeyX => &["x"],
        KeyCode::KeyY => &["y"],
        KeyCode::KeyZ => &["z"],
        KeyCode::Digit0 => &["0"],
        KeyCode::Digit1 => &["1"],
        KeyCode::Digit2 => &["2"],
        KeyCode::Digit3 => &["3"],
        KeyCode::Digit4 => &["4"],
        KeyCode::Digit5 => &["5"],
        KeyCode::Digit6 => &["6"],
        KeyCode::Digit7 => &["7"],
        KeyCode::Digit8 => &["8"],
        KeyCode::Digit9 => &["9"],
        KeyCode::Enter | KeyCode::NumpadEnter => &["enter"],
        KeyCode::Space => &["space"],
        // Not a Spectrum key: the red button of a plugged-in Multiface.
        KeyCode::F5 => &[emu198x_runtime_sinclair_zx_spectrum::NMI_KEY],
        KeyCode::ShiftLeft | KeyCode::ShiftRight => &["caps"],
        KeyCode::AltLeft | KeyCode::AltRight => &["symbol"],
        // Membrane-wired cursor keys: Caps Shift + 5/6/7/8 — the exact contacts
        // the Spectrum+ and 128K family close; the ROM never sees a cursor code.
        KeyCode::ArrowLeft => &["caps", "5"],
        KeyCode::ArrowDown => &["caps", "6"],
        KeyCode::ArrowUp => &["caps", "7"],
        KeyCode::ArrowRight => &["caps", "8"],
        KeyCode::Backspace => &["caps", "0"],
        KeyCode::Quote => &["symbol", "p"],
        _ => return None,
    })
}

// ---- The UiSystem ----------------------------------------------------------

/// The Spectrum as a [`UiSystem`]. Tracks the active variant so the gamepad
/// routing, title, and Machine-menu radio follow live switches.
pub struct SpectrumSystem {
    current: Model,
    /// `--kempston-mouse`: capture the host mouse for machines that host a
    /// Kempston mouse.
    kempston_mouse: bool,
    /// `--turbo-tape`: start with the tape fast-forwarding.
    turbo_tape: bool,
    /// `--printer-output`: where the ZX Printer's printouts go.
    printer_output: Option<printer::Output>,
}

impl SpectrumSystem {
    /// Keeps the printout before the paper goes, and says where it is.
    fn save_printout(&mut self, runtime: &SpectrumRuntimeKind) -> Result<(), String> {
        if let Some(output) = &mut self.printer_output
            && let Some(path) = output.save(runtime)?
        {
            println!("ZX Printer: saved {}", path.display());
        }
        Ok(())
    }
}

impl UiApp for Spectrum {
    type System = SpectrumSystem;

    /// Starts on the variant that [`Spectrum::build_runtime`] boots; it
    /// fails wherever [`Spectrum::boot`] does, so 48K here is only ever the
    /// default.
    fn ui_system(&self) -> SpectrumSystem {
        SpectrumSystem {
            current: self
                .boot()
                .map_or(Model::SpectrumIssue3Ram48kPal, |(model, _)| model),
            kempston_mouse: self.kempston_mouse,
            turbo_tape: self.turbo_tape,
            // `build_runtime` has already reported a path that won't do.
            printer_output: self.printer_output().ok().flatten(),
        }
    }
}

impl UiSystem for SpectrumSystem {
    type Runtime = SpectrumRuntimeKind;

    fn window_title(&self) -> String {
        format!("Emu198x | {}", self.current.menu_label())
    }

    fn default_scale(&self) -> u32 {
        DEFAULT_SCALE
    }

    fn framebuffer_size(&self, _runtime: &Self::Runtime) -> (u32, u32) {
        (SCREEN_WIDTH as u32, SCREEN_HEIGHT as u32)
    }

    fn frame_ticks(&self, runtime: &Self::Runtime) -> u64 {
        u64::from(runtime.frame_halfcycles())
    }

    fn frame_duration(&self, runtime: &Self::Runtime) -> Duration {
        // halfcycles / master-clock Hz, as the bespoke LiveSpectrumRuntime did.
        let halfcycles = f64::from(runtime.frame_halfcycles());
        let rate = &runtime.profile().clock.rate;
        let master_hz = rate.numerator_hz as f64 / rate.denominator_hz as f64;
        Duration::from_secs_f64(halfcycles / master_hz)
    }

    fn mouse_device(&self) -> Option<&'static str> {
        (self.kempston_mouse && hosts_kempston_mouse(self.current)).then_some("mouse-1")
    }

    // A count is one step of the Kempston interface's counters, and a
    // framebuffer pixel is one Spectrum pixel. Each program decides how far
    // a count moves its own pointer, so there is no better figure than one,
    // and with no system pointer to find, the counts replay the cursor's
    // movement at this rate.
    fn pointer_counts_per_pixel(&self, _runtime: &Self::Runtime) -> (f64, f64) {
        (1.0, 1.0)
    }

    fn button_map(&self) -> &'static ButtonInputMap {
        if uses_if2(self.current) {
            &IF2_BUTTONS
        } else {
            &KEMPSTON_BUTTONS
        }
    }

    fn axis_map(&self) -> &'static AxisInputMap {
        if uses_if2(self.current) {
            &IF2_AXES
        } else {
            &KEMPSTON_AXES
        }
    }

    fn supports_host_keyboard(&self) -> bool {
        true
    }

    fn host_character_keys(&self, runtime: &Self::Runtime, ch: char) -> Option<Vec<String>> {
        use emu198x_shell::KeyboardTarget;
        // Reuse the runtime/MCP character table, normalising to the aliases
        // used by the physical mapping so overlapping chords share ownership.
        runtime.keys_for_char(ch).map(|keys| {
            keys.into_iter()
                .map(|name| match name.as_str() {
                    "CapsShift" => "caps".to_owned(),
                    "SymbolShift" => "symbol".to_owned(),
                    _ => name.to_ascii_lowercase(),
                })
                .collect()
        })
    }

    fn host_keyword_modifier(&self) -> Option<emu198x_ui::KeywordModifier> {
        Some(emu198x_ui::KeywordModifier {
            key: KeyCode::AltLeft,
            keys: &["symbol"],
            shifted_keys: &["caps", "symbol"],
        })
    }

    fn host_control_keys(&self, code: KeyCode) -> Option<&'static [&'static str]> {
        match code {
            KeyCode::Home => Some(&["caps", "1"]), // EDIT
            KeyCode::Delete => Some(&["caps", "0"]),
            KeyCode::Pause => Some(&["caps", "space"]), // BREAK
            _ => map_spectrum_keys(code),
        }
    }

    fn map_keys(&self, code: KeyCode) -> Option<&'static [&'static str]> {
        map_spectrum_keys(code)
    }

    fn tape_export_filter(&self) -> Option<(&'static str, &'static str)> {
        Some(("Spectrum tape recording", "tap"))
    }

    fn export_tape(&self, runtime: &Self::Runtime) -> Result<Vec<u8>, String> {
        runtime.flush_tape_image()?.ok_or_else(|| {
            "No decodable tape recording is available. Run BASIC SAVE, press a key at the tape prompt, and wait for SAVE to finish before exporting.".to_owned()
        })
    }

    /// The recording is kept apart from the tape in the deck, and a disk stays
    /// in its drive through a reset.
    fn keeps_media(&self, slot: &str, event: MediaEvent) -> bool {
        slot == "tape-1" || event == MediaEvent::Reset
    }

    fn exports_disk(&self, slot: &str) -> bool {
        slot == DEFAULT_DISK_SLOT && has_beta_disk(self.current)
    }

    fn export_disk(
        &self,
        runtime: &Self::Runtime,
        slot: &str,
    ) -> Result<(Vec<u8>, &'static str), String> {
        let disk = runtime
            .export_media(slot, "trd")
            .map_err(|err| err.to_string())?;
        Ok((disk, "trd"))
    }

    fn starts_fast_forwarding_tape(&self) -> bool {
        self.turbo_tape
    }

    fn tape_playing(&self, runtime: &Self::Runtime) -> bool {
        runtime.tape_is_playing()
    }

    fn variants(&self) -> Vec<VariantInfo> {
        Model::ALL
            .iter()
            .map(|model| VariantInfo::new(model.variant_id(), model.menu_label()))
            .collect()
    }

    fn current_variant(&self) -> Option<Cow<'static, str>> {
        Some(Cow::Borrowed(self.current.variant_id()))
    }

    fn switch_variant(
        &mut self,
        runtime: &mut Self::Runtime,
        variant: &str,
    ) -> Result<(), MachineError> {
        let model = Model::from_variant_id(variant).ok_or(MachineError::UnsupportedOperation {
            operation: "unknown Spectrum variant",
        })?;
        // Same recipe as the shell's `set_machine`: the variant's ROM bundle
        // from its conventional location, then the family-enum runtime
        // rebuilt in place. The harness re-paces and refreshes; state/media
        // are not preserved (a hardware swap).
        let next = build_variant::<SpectrumRuntimeKind>(model, &FirmwareOverrides::none())
            .map_err(|err| MachineError::Host {
                reason: format!("switching to {}: {err}", model.menu_label()),
            })?;
        self.save_printout(runtime)
            .map_err(|reason| MachineError::Host { reason })?;
        *runtime = next;
        self.current = model;
        Ok(())
    }

    /// A state brings its own paper, or none.
    fn state_loading(&mut self, runtime: &mut Self::Runtime) -> Result<(), String> {
        self.save_printout(runtime)
    }

    fn on_exit(&mut self, runtime: &mut Self::Runtime) -> Result<(), String> {
        self.save_printout(runtime)
    }

    fn state_open_filter(&self) -> Option<(&'static str, &'static [&'static str])> {
        Some((
            "Snapshots & states",
            &["sna", "z80", "szx", "zip", "emu198x-state"],
        ))
    }

    fn load_state_file(&mut self, runtime: &mut Self::Runtime, path: &Path) -> Result<(), String> {
        load_any_snapshot(runtime, path)
    }
}

/// Loads any of the portable state formats by extension:
/// `.sna`/`.z80`/`.szx`/`.zip` are parsed and applied, anything else is the
/// internal postcard save-state (restored). Mirrors the bespoke
/// `load_any_snapshot`.
fn load_any_snapshot(runtime: &mut SpectrumRuntimeKind, path: &Path) -> Result<(), String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("sna") | Some("z80") | Some("szx") | Some("zip") => {
            let loaded = read_media_asset(path, MediaKind::Snapshot).map_err(|e| e.to_string())?;
            let inner = loaded
                .archive_member
                .as_deref()
                .unwrap_or_else(|| path.file_name().and_then(|n| n.to_str()).unwrap_or(""))
                .to_ascii_lowercase();
            let snapshot = if inner.ends_with(".sna") {
                emu198x_common_sinclair_zx_spectrum::sna::parse_sna(&loaded.bytes)
                    .map_err(|e| e.to_string())?
            } else if inner.ends_with(".z80") {
                emu198x_common_sinclair_zx_spectrum::z80::parse_z80(&loaded.bytes)
                    .map_err(|e| e.to_string())?
            } else if inner.ends_with(".szx") {
                emu198x_common_sinclair_zx_spectrum::szx::parse_szx(&loaded.bytes)
                    .map_err(|e| e.to_string())?
            } else {
                return Err(format!(
                    "unrecognised snapshot (expected .sna/.z80/.szx): {inner}"
                ));
            };
            runtime.apply_snapshot(&snapshot);
            Ok(())
        }
        _ => {
            let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
            runtime.restore(&bytes).map_err(|e| e.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu198x_runtime_sinclair_zx_spectrum::{
        DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES, DEFAULT_TAPE_AUTOLOAD_SLOT,
        SpectrumSessionQueryProvider, autoload_basic_tape,
    };
    use emu198x_shell::launch::MachineApp;
    use emu198x_shell::{HeadlessSession, MediaImage, MediaSet};

    const DEFAULT_TAPE_SLOT: &str = "tape-1";

    #[test]
    #[ignore = "FIXTURE: requires configured local Spectrum 48K ROM"]
    fn host_characters_enter_basic_through_the_rom() {
        std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(check_host_characters)
            .expect("test thread")
            .join()
            .expect("host character entry");
    }

    #[test]
    fn the_mouse_is_captured_only_when_asked_and_hosted() {
        let mut system = SpectrumSystem {
            current: Model::SpectrumIssue3Ram48kPal,
            kempston_mouse: false,
            turbo_tape: false,
            printer_output: None,
        };
        assert_eq!(system.mouse_device(), None);
        system.kempston_mouse = true;
        assert_eq!(system.mouse_device(), Some("mouse-1"));
        system.current = Model::SpectrumPlus3;
        assert_eq!(system.mouse_device(), None, "the +3 hosts no Kempston");
    }

    #[test]
    fn a_beta_disk_is_exported_with_what_was_written() {
        use emu198x_runtime_sinclair_zx_spectrum::ScorpionZS256Runtime;
        use emu198x_shell::{MachineCore, MediaImage, MediaKind, MediaSet};

        let system = |current| SpectrumSystem {
            current,
            kempston_mouse: false,
            turbo_tape: false,
            printer_output: None,
        };
        for model in Model::ALL {
            let clone = matches!(model, Model::Pentagon128 | Model::ScorpionZS256);
            assert_eq!(system(model).exports_disk("disk-a"), clone, "{model:?}");
        }
        let scorpion = system(Model::ScorpionZS256);
        assert!(scorpion.keeps_media("disk-a", MediaEvent::Reset));
        assert!(!scorpion.keeps_media("disk-a", MediaEvent::Eject));

        let mut runtime =
            SpectrumRuntimeKind::ScorpionZS256(Box::new(ScorpionZS256Runtime::blank()));
        assert!(scorpion.export_disk(&runtime, "disk-a").is_err(), "empty");
        let mut disk = vec![0; 655_360];
        disk[0x8e3] = 0x16;
        disk[0x8e7] = 0x10;
        let mut media = MediaSet::new();
        media.push(MediaImage::new("disk-a", MediaKind::Disk, &disk).writable(true));
        runtime.load_media(&media).expect("a disk in drive A");
        let exported = scorpion.export_disk(&runtime, "disk-a").expect("export");
        assert!(exported == (disk, "trd"));
    }

    #[test]
    fn turbo_tape_starts_the_window_fast_forwarding() {
        for turbo_tape in [false, true] {
            let app = Spectrum {
                turbo_tape,
                ..Spectrum::default()
            };
            assert_eq!(app.ui_system().starts_fast_forwarding_tape(), turbo_tape);
        }
    }

    #[test]
    fn a_kempston_count_is_one_framebuffer_pixel() {
        let system = SpectrumSystem {
            current: Model::SpectrumIssue3Ram48kPal,
            kempston_mouse: true,
            turbo_tape: false,
            printer_output: None,
        };
        let runtime = SpectrumRuntimeKind::Issue3Ram48k(Box::new(
            emu198x_runtime_sinclair_zx_spectrum::SpectrumIssue3Ram48kRuntime::blank(),
        ));
        assert_eq!(system.guest_pointer(&runtime), None, "no system pointer");
        assert_eq!(system.pointer_counts_per_pixel(&runtime), (1.0, 1.0));
    }

    fn check_host_characters() {
        use emu198x_shell::InputEvent;
        let system = SpectrumSystem {
            current: Model::SpectrumIssue3Ram48kPal,
            kempston_mouse: false,
            turbo_tape: false,
            printer_output: None,
        };
        let runtime = Spectrum::default().build_runtime().expect("configured ROM");
        assert!(system.host_character_keys(&runtime, '€').is_none());
        assert!(system.host_character_keys(&runtime, '`').is_none());
        assert_eq!(
            system.host_control_keys(KeyCode::Home),
            Some(&["caps", "1"][..])
        );
        let ticks = u64::from(runtime.frame_halfcycles());
        let mut session =
            HeadlessSession::new_with_query_provider(runtime, ticks, SpectrumSessionQueryProvider);
        session
            .wait_for_boot(DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES)
            .expect("boot");
        // P/L/R remain keyword keys in K mode. Everything after each keyword
        // is passed through the desktop host-character adapter, including quotes.
        for text in [
            "10p\"Hello, \";12.5+3.5\n",
            "20p\"!@#$%&'()_+-*/=<>?:;\"\n",
            "30ln$=\"Sam\"\n",
            "40pn$\n",
            "50p\"£\"\n",
            "r\n",
        ] {
            for ch in text.chars() {
                let names = system
                    .host_character_keys(session.machine(), ch)
                    .expect("representable character");
                for name in &names {
                    session.queue_input(InputEvent::Key {
                        name: name.clone().into(),
                        pressed: true,
                    });
                }
                session.run_frames(3).expect("press");
                for name in names {
                    session.queue_input(InputEvent::Key {
                        name: name.into(),
                        pressed: false,
                    });
                }
                session
                    .run_frames(if ch == '\n' { 30 } else { 8 })
                    .expect("release");
            }
        }
        // The text-query decoder currently labels glyph 96 with ASCII's `;
        // the Spectrum ROM renders it as a pound sign.
        for expected in ["Hello, 16", "!@#$%&'()_+-*/=<>?:;", "Sam", "`", "0 OK"] {
            session
                .wait_for_query_text_contains("screen.text.lines", expected, 120)
                .expect(expected);
        }
    }

    #[test]
    #[ignore = "FIXTURE: requires configured local Spectrum 48K ROM"]
    fn a_recording_outlives_a_reset_and_a_new_tape() {
        std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(check_recording_is_kept)
            .expect("test thread")
            .join()
            .expect("recording kept");
    }

    fn check_recording_is_kept() {
        use emu198x_shell::{InputEvent, MachineCore, ResetKind};
        let system = SpectrumSystem {
            current: Model::SpectrumIssue3Ram48kPal,
            kempston_mouse: false,
            turbo_tape: false,
            printer_output: None,
        };
        let runtime = Spectrum::default().build_runtime().expect("configured ROM");
        let ticks = u64::from(runtime.frame_halfcycles());
        let mut session =
            HeadlessSession::new_with_query_provider(runtime, ticks, SpectrumSessionQueryProvider);
        session
            .wait_for_boot(DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES)
            .expect("boot");
        // 10 PRINT, then SAVE "a", then a key at the tape prompt.
        for ch in "10p\ns\"a\"\n ".chars() {
            let names = system
                .host_character_keys(session.machine(), ch)
                .expect("representable character");
            for pressed in [true, false] {
                for name in &names {
                    session.queue_input(InputEvent::Key {
                        name: name.clone().into(),
                        pressed,
                    });
                }
                session
                    .run_frames(if pressed { 3 } else { 30 })
                    .expect("types");
            }
        }
        session.run_frames(700).expect("saves");
        let saved = system.export_tape(session.machine()).expect("recording");
        for event in [MediaEvent::Eject, MediaEvent::Replace, MediaEvent::Reset] {
            match event {
                MediaEvent::Reset => session.machine_mut().reset(ResetKind::Hard),
                MediaEvent::Eject => drop(session.machine_mut().eject_media("tape-1")),
                _ => {
                    let mut media = MediaSet::new();
                    media.push(MediaImage::new("tape-1", MediaKind::Tape, &saved));
                    session.load_media(&media).expect("inserts");
                }
            }
            let kept = system.export_tape(session.machine()).ok() == Some(saved.clone());
            assert_eq!(system.keeps_media("tape-1", event), kept, "{event:?}");
        }
    }

    #[test]
    fn host_keyword_modifier_is_left_alt_and_shift_left_alt() {
        let system = SpectrumSystem {
            current: Model::SpectrumIssue3Ram48kPal,
            kempston_mouse: false,
            turbo_tape: false,
            printer_output: None,
        };
        let keyword = system
            .host_keyword_modifier()
            .expect("Spectrum keyword modifier");
        assert_eq!(keyword.key, KeyCode::AltLeft);
        assert_eq!(keyword.keys, &["symbol"]);
        assert_eq!(keyword.shifted_keys, &["caps", "symbol"]);
        // Original Keyboard retains its physical mappings.
        assert_eq!(system.map_keys(KeyCode::Tab), None);
        assert_eq!(system.map_keys(KeyCode::AltLeft), Some(&["symbol"][..]));
    }

    #[test]
    #[ignore = "FIXTURE: requires configured local Spectrum 48K ROM"]
    fn host_keyword_chords_enter_then_not_equal_int_and_stop() {
        std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(check_host_keyword_chords)
            .expect("test thread")
            .join()
            .expect("host keyword entry");
    }

    fn check_host_keyword_chords() {
        use emu198x_shell::InputEvent;
        type Session = HeadlessSession<SpectrumRuntimeKind, SpectrumSessionQueryProvider>;
        fn tap(session: &mut Session, keys: &[String]) {
            for name in keys {
                session.queue_input(InputEvent::Key {
                    name: name.clone().into(),
                    pressed: true,
                });
            }
            session.run_frames(3).expect("press");
            for name in keys {
                session.queue_input(InputEvent::Key {
                    name: name.clone().into(),
                    pressed: false,
                });
            }
            session.run_frames(8).expect("release");
        }
        fn text(system: &SpectrumSystem, session: &mut Session, text: &str) {
            for ch in text.chars() {
                let keys = system
                    .host_character_keys(session.machine(), ch)
                    .expect("host character");
                tap(session, &keys);
                if ch == '\n' {
                    session.run_frames(30).expect("enter");
                }
            }
        }
        fn keyword(system: &SpectrumSystem, session: &mut Session, code: KeyCode) {
            let modifier = system.host_keyword_modifier().expect("keyword modifier");
            let keys: Vec<String> = modifier
                .keys
                .iter()
                .copied()
                .chain(system.map_keys(code).expect("physical key").iter().copied())
                .map(str::to_owned)
                .collect();
            tap(session, &keys);
        }
        let system = SpectrumSystem {
            current: Model::SpectrumIssue3Ram48kPal,
            kempston_mouse: false,
            turbo_tape: false,
            printer_output: None,
        };
        let runtime = Spectrum::default().build_runtime().expect("configured ROM");
        let ticks = u64::from(runtime.frame_halfcycles());
        let mut session =
            HeadlessSession::new_with_query_provider(runtime, ticks, SpectrumSessionQueryProvider);
        session
            .wait_for_boot(DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES)
            .expect("boot");
        text(&system, &mut session, "10lg=7\n20ug=7");
        keyword(&system, &mut session, KeyCode::KeyG); // Left Alt+G: THEN
        text(&system, &mut session, "p\"Correct!\"\n30ug");
        keyword(&system, &mut session, KeyCode::KeyW); // Left Alt+W: <>
        text(&system, &mut session, "8");
        keyword(&system, &mut session, KeyCode::KeyG);
        text(&system, &mut session, "p\"Different\"\n40p");
        let modifier = system.host_keyword_modifier().expect("keyword modifier");
        let keys: Vec<String> = modifier
            .shifted_keys
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        tap(&mut session, &keys); // Shift+Left Alt, released before R: extended mode
        text(&system, &mut session, "r6.5\n50");
        keyword(&system, &mut session, KeyCode::KeyA); // Left Alt+A: STOP
        text(&system, &mut session, "\nr\n");
        for expected in ["Correct!", "Different", "6", "9 STOP statement"] {
            session
                .wait_for_query_text_contains("screen.text.lines", expected, 120)
                .expect(expected);
        }
        // Ordinary punctuation still works immediately after the keyword chord.
        text(&system, &mut session, "p\"@#$\"\n");
        session
            .wait_for_query_text_contains("screen.text.lines", "@#$", 120)
            .expect("normal host punctuation");
    }

    #[test]
    #[ignore = "FIXTURE: requires configured local Spectrum 48K ROM"]
    fn desktop_tape_export_is_repeatable_and_reloads() {
        // The family enum includes large machine variants, as in the runtime's
        // variant tests; the test harness's default stack is too small.
        std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(check_desktop_tape_roundtrip)
            .expect("test thread")
            .join()
            .expect("desktop export round trip");
    }

    fn check_desktop_tape_roundtrip() {
        use emu198x_runtime_sinclair_zx_spectrum::{tap_key, tap_symbol_combo};
        let system = SpectrumSystem {
            current: Model::SpectrumIssue3Ram48kPal,
            kempston_mouse: false,
            turbo_tape: false,
            printer_output: None,
        };
        let app = Spectrum::default();
        let runtime = app.build_runtime().expect("configured 48K ROM");
        assert!(system.export_tape(&runtime).is_err());
        let ticks = u64::from(runtime.frame_halfcycles());
        let mut session =
            HeadlessSession::new_with_query_provider(runtime, ticks, SpectrumSessionQueryProvider);
        session
            .wait_for_boot(DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES)
            .expect("boot");
        for key in ["1", "0", "e", "enter"] {
            tap_key(&mut session, key).expect("enter 10 REM");
        }
        session
            .wait_for_query_text_contains("screen.text.lines", "10>REM", 120)
            .expect("stored line");
        tap_key(&mut session, "s").expect("SAVE");
        tap_symbol_combo(&mut session, "p").expect("quote");
        tap_key(&mut session, "a").expect("filename");
        tap_symbol_combo(&mut session, "p").expect("quote");
        tap_key(&mut session, "enter").expect("SAVE prompt");
        session.run_frames(20).expect("settle");
        tap_key(&mut session, "enter").expect("start recording");
        session.run_frames(800).expect("finish SAVE");
        let bytes = system
            .export_tape(session.machine())
            .expect("desktop export bytes");
        assert_eq!(
            bytes,
            system.export_tape(session.machine()).expect("export again")
        );
        let runtime = app.build_runtime().expect("fresh runtime");
        let mut loaded =
            HeadlessSession::new_with_query_provider(runtime, ticks, SpectrumSessionQueryProvider);
        let mut media = MediaSet::new();
        media.push(MediaImage::new(DEFAULT_TAPE_SLOT, MediaKind::Tape, &bytes));
        loaded
            .machine_mut()
            .load_media(&media)
            .expect("mount exported tape");
        autoload_basic_tape(
            &mut loaded,
            DEFAULT_TAPE_AUTOLOAD_SLOT,
            DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES,
        )
        .expect("autoload");
        loaded.run_frames(1200).expect("finish loading");
        tap_key(&mut loaded, "k").expect("LIST");
        tap_key(&mut loaded, "enter").expect("run LIST");
        loaded
            .wait_for_query_text_contains("screen.text.lines", "REM", 120)
            .expect("recovered program");
    }

    #[test]
    fn the_window_opens_on_the_variant_machine_names() {
        let app = Spectrum {
            machine: Some("spectrum_plus3".to_owned()),
            ..Spectrum::default()
        };
        assert_eq!(app.ui_system().current, Model::SpectrumPlus3);
        assert_eq!(
            Spectrum::default().ui_system().current,
            Model::SpectrumIssue3Ram48kPal
        );
    }

    #[test]
    fn cursor_keys_map_to_caps_shift_combos() {
        assert_eq!(
            map_spectrum_keys(KeyCode::ArrowLeft),
            Some(&["caps", "5"][..])
        );
        assert_eq!(
            map_spectrum_keys(KeyCode::ArrowRight),
            Some(&["caps", "8"][..])
        );
        assert_eq!(map_spectrum_keys(KeyCode::AltLeft), Some(&["symbol"][..]));
        assert_eq!(map_spectrum_keys(KeyCode::F5), Some(&["nmi"][..]));
    }

    #[test]
    fn amstrad_class_uses_if2_others_kempston() {
        assert!(uses_if2(Model::SpectrumPlus2A));
        assert!(uses_if2(Model::SpectrumPlus3));
        assert!(!uses_if2(Model::SpectrumIssue3Ram48kPal));
        assert!(!uses_if2(Model::Spectrum128KPal));
    }

    /// The window has no other way to keep a printout, so it must not lose
    /// one.
    #[test]
    fn a_printout_is_kept_before_its_paper_goes() {
        use crate::printer::tests::{Folder, machine, print};
        let folder = Folder::new("window");
        let path = folder.0.join("page.png");
        let app = Spectrum {
            printer_output: Some(path.clone()),
            ..Spectrum::default()
        };
        let mut system = app.ui_system();
        let mut runtime = machine();
        system.on_exit(&mut runtime).expect("exit");
        assert!(!path.exists(), "a blank roll");

        print(&mut runtime);
        system.state_loading(&mut runtime).expect("load a state");
        let first = std::fs::read(&path).expect("the printout");
        print(&mut runtime);
        system.on_exit(&mut runtime).expect("exit");
        let second = std::fs::read(folder.0.join("page-2.png")).expect("the printout");
        assert_ne!(first, second);
        assert_eq!(std::fs::read(&path).expect("still there"), first);
    }
}
