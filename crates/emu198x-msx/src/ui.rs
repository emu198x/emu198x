//! Interactive UI mode — the default when no automation flag is present.
//!
//! The MSX1's first native window, on the shared `emu198x-ui` harness: wgpu
//! video with `raw`/`lcd`/`crt` filters, framed PSG audio, and keyboard/gamepad
//! input. The MSX is keyboard-led; its cursor keys are genuine matrix cells, so
//! they type rather than driving the stick, and the joystick is reached by a
//! real gamepad through [`UiSystem::button_map`]. Compiled only with the `ui`
//! Cargo feature; the shared launcher opens the window when no automation
//! flag is given.

use emu198x_shell::{
    FamilyRuntime, FirmwareOverrides, MachineCore, MachineError, build_replacement,
};
use std::borrow::Cow;
use std::time::Duration;

use emu198x_runtime_msx::{Model, MsxRuntime};
use emu198x_shell::launch::{LaunchError, MachineApp};
use emu198x_ui::launch::UiApp;
use emu198x_ui::{
    ButtonInputMap, ButtonTarget, HostControl, KeyCode, MediaEvent, PlayerInputMap, UiSystem,
    VariantInfo,
};

use crate::app::Msx;

const DEFAULT_SCALE: u32 = 3;

/// Player-1 joystick: four directions plus the trigger-A button, named as
/// `emu198x-runtime-msx`'s controller mirror expects. The cursor keys are keyboard
/// cells, so a real gamepad reaches the stick through this map.
const MSX_BUTTON_MAP: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::Up, ButtonTarget::new(1, "up")),
    (HostControl::Down, ButtonTarget::new(1, "down")),
    (HostControl::Left, ButtonTarget::new(1, "left")),
    (HostControl::Right, ButtonTarget::new(1, "right")),
    (HostControl::South, ButtonTarget::new(1, "fire")),
    (HostControl::East, ButtonTarget::new(1, "fire")),
]);

/// The second player.
const SECOND_PLAYER_MAP: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::Up, ButtonTarget::new(2, "up")),
    (HostControl::Down, ButtonTarget::new(2, "down")),
    (HostControl::Left, ButtonTarget::new(2, "left")),
    (HostControl::Right, ButtonTarget::new(2, "right")),
    (HostControl::South, ButtonTarget::new(2, "fire")),
    (HostControl::East, ButtonTarget::new(2, "fire")),
]);

/// Native adapter for the runtime's regional catalogue.
pub struct MsxSystem {
    model: Model,
}

impl UiApp for Msx {
    type System = MsxSystem;

    fn ui_system(&self) -> MsxSystem {
        MsxSystem { model: self.model }
    }

    /// The runtime for the window, whose `--disk` takes writes in memory so
    /// that File → Export can keep them.
    fn build_ui_runtime(&self) -> Result<Self::Runtime, LaunchError> {
        let app = Self {
            disk_writable: true,
            ..self.clone()
        };
        let mut runtime = app.build_runtime()?;
        let loaded = app.startup_media()?;
        if !loaded.is_empty() {
            runtime
                .load_media(&emu198x_shell::startup_media::media_set(&loaded))
                .map_err(|err| LaunchError::Run(format!("failed to load startup media: {err}")))?;
        }
        Ok(runtime)
    }
}

impl UiSystem for MsxSystem {
    type Runtime = MsxRuntime;

    fn window_title(&self) -> String {
        "Emu198x | MSX".to_owned()
    }

    fn default_scale(&self) -> u32 {
        DEFAULT_SCALE
    }

    // The MSX's TMS9918 drove a 4:3 TV; its 288×240 framebuffer stretches to
    // fill it.

    // The display is CPU-generated; advance whole frames so a slice never
    // captures a half-drawn picture.
    fn input_slices_per_frame(&self) -> u32 {
        1
    }

    fn framebuffer_size(&self, runtime: &Self::Runtime) -> (u32, u32) {
        runtime
            .machine()
            .map(|machine| (machine.framebuffer_width(), machine.framebuffer_height()))
            // Before a machine exists, the NTSC window: 5.369318 MHz over
            // 52.148 µs by 240 lines. Was 288 x 240, a fixed border.
            .unwrap_or((280, 240))
    }

    fn frame_ticks(&self, runtime: &Self::Runtime) -> u64 {
        runtime.native_frame_ticks()
    }

    fn frame_duration(&self, runtime: &Self::Runtime) -> Duration {
        Duration::from_secs_f64(match runtime.profile().region {
            emu198x_shell::Region::Pal => 1.0 / 50.0,
            _ => 1.0 / 60.0,
        })
    }

    fn variants(&self) -> Vec<VariantInfo> {
        Model::ALL
            .iter()
            .map(|model| VariantInfo::new(model.variant_id(), model.display_name()))
            .collect()
    }

    fn current_variant(&self) -> Option<Cow<'static, str>> {
        Some(Cow::Borrowed(self.model.variant_id()))
    }

    fn switch_variant(
        &mut self,
        runtime: &mut Self::Runtime,
        id: &str,
    ) -> Result<(), MachineError> {
        let model = Model::from_variant_id(id).ok_or(MachineError::UnsupportedOperation {
            operation: "unknown MSX variant",
        })?;
        *runtime =
            build_replacement(runtime, model, &FirmwareOverrides::none()).map_err(|err| {
                MachineError::Host {
                    reason: err.to_string(),
                }
            })?;
        self.model = model;
        Ok(())
    }

    fn tape_export_filter(&self) -> Option<(&'static str, &'static str)> {
        Some(("MSX tape recording", "cas"))
    }

    fn export_tape(&self, runtime: &Self::Runtime) -> Result<Vec<u8>, String> {
        runtime.flush_tape_image()?.ok_or_else(|| {
            "There is no tape recording to export. Insert a blank tape, then use CSAVE, \
             SAVE\"CAS:\" or BSAVE\"CAS:\" and wait for Ok."
                .to_owned()
        })
    }

    fn blank_media(&self, slot: &str) -> Option<Vec<u8>> {
        // The runtime turns an empty disk image into a formatted one that suits
        // the drive.
        let blank = slot == "tape-1" || (slot == "disk-1" && self.model.built_in_drive().is_some());
        blank.then(Vec::new)
    }

    /// A reset leaves the tape in the recorder and the disk in the drive, as
    /// on a real MSX.
    fn keeps_media(&self, slot: &str, event: MediaEvent) -> bool {
        matches!(slot, "tape-1" | "disk-1") && event == MediaEvent::Reset
    }

    fn exports_disk(&self, slot: &str) -> bool {
        slot == "disk-1"
    }

    fn export_disk(
        &self,
        runtime: &Self::Runtime,
        _slot: &str,
    ) -> Result<(Vec<u8>, &'static str), String> {
        let disk = runtime
            .disk()
            .ok_or_else(|| "There is no disk in the drive to export.".to_owned())?;
        Ok((disk.data().to_vec(), "dsk"))
    }

    fn button_map(&self) -> &'static ButtonInputMap {
        &MSX_BUTTON_MAP
    }

    fn other_players(&self) -> &'static [PlayerInputMap<'static>] {
        const { &[PlayerInputMap::digital(&SECOND_PLAYER_MAP)] }
    }

    fn map_keys(&self, code: KeyCode) -> Option<&'static [&'static str]> {
        map_msx_keys(code)
    }
}

/// Map a physical host key to its MSX key name (matched by `emu198x-runtime-msx`'s
/// `key_to_matrix`). The cursor keys are genuine matrix cells, so they map here
/// rather than to the joystick. Shifted symbols are reached by holding SHIFT;
/// host Alt is the GRAPH key. Host Escape reaches the machine Escape key.
fn map_msx_keys(code: KeyCode) -> Option<&'static [&'static str]> {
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
        KeyCode::Minus => &["-"],
        KeyCode::Equal => &["="],
        KeyCode::Backslash => &["\\"],
        KeyCode::BracketLeft => &["["],
        KeyCode::BracketRight => &["]"],
        KeyCode::Semicolon => &[";"],
        KeyCode::Quote => &["'"],
        KeyCode::Backquote => &["`"],
        KeyCode::Comma => &[","],
        KeyCode::Period => &["."],
        KeyCode::Slash => &["/"],
        KeyCode::Space => &["space"],
        KeyCode::Escape => &["escape"],
        KeyCode::Enter | KeyCode::NumpadEnter => &["enter"],
        KeyCode::Tab => &["tab"],
        KeyCode::Backspace => &["bs"],
        KeyCode::Delete => &["delete"],
        KeyCode::Insert => &["insert"],
        KeyCode::Home => &["home"],
        KeyCode::ShiftLeft | KeyCode::ShiftRight => &["shift"],
        KeyCode::ControlLeft | KeyCode::ControlRight => &["ctrl"],
        KeyCode::AltLeft | KeyCode::AltRight => &["graph"],
        KeyCode::CapsLock => &["caps"],
        KeyCode::F1 => &["f1"],
        KeyCode::F2 => &["f2"],
        KeyCode::F3 => &["f3"],
        KeyCode::F4 => &["f4"],
        KeyCode::F5 => &["f5"],
        KeyCode::ArrowLeft => &["left"],
        KeyCode::ArrowRight => &["right"],
        KeyCode::ArrowUp => &["up"],
        KeyCode::ArrowDown => &["down"],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_reaches_the_machine_keyboard() {
        assert_eq!(map_msx_keys(KeyCode::Escape), Some(&["escape"][..]));
    }

    #[test]
    fn window_uses_catalogue_firmware_both_slots_and_live_regional_pacing() {
        let dir = std::env::temp_dir().join(format!("msx-ui-catalogue-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("directory");
        std::fs::write(dir.join("msx.rom"), vec![0x76; 32768]).expect("BIOS");
        std::fs::write(dir.join("cart.rom"), vec![0x5a; 32768]).expect("cart");
        let app = Msx {
            model: Model::SonyHb10,
            firmware: FirmwareOverrides {
                dir: Some(dir.clone()),
                ..FirmwareOverrides::none()
            },
            cart: Some(dir.join("cart.rom")),
            cart2: Some(dir.join("cart.rom")),
            mapper: emu198x_runtime_msx::MapperType::KonamiScc,
            mapper2: emu198x_runtime_msx::MapperType::Ascii16,
            ..Msx::default()
        };
        let runtime = app.build_ui_runtime().expect("window runtime");
        let mut system = app.ui_system();
        assert_eq!(system.variants().len(), Model::ALL.len());
        let mut replacement =
            build_replacement(&runtime, Model::SonyHb10p, &app.firmware).expect("PAL");
        assert_eq!(system.frame_ticks(&replacement), 228 * 313);
        assert_eq!(
            system.frame_duration(&replacement),
            Duration::from_secs_f64(1.0 / 50.0)
        );
        assert_eq!(system.framebuffer_size(&replacement), (278, 288));
        assert_eq!(system.framebuffer_size(&runtime), (280, 240));
        assert_eq!(
            replacement
                .machine()
                .expect("machine")
                .cartridge(2)
                .expect("slot 2")
                .1,
            emu198x_runtime_msx::MapperType::Ascii16
        );
        assert!(system.switch_variant(&mut replacement, "unknown").is_err());
        assert_eq!(replacement.model(), Model::SonyHb10p);
        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn a_reset_keeps_a_blank_tape_and_other_events_do_not() {
        use emu198x_shell::{MediaImage, MediaKind, MediaSet, ResetKind};
        let system = MsxSystem {
            model: Model::SonyHb10p,
        };
        assert_eq!(system.blank_media("tape-1"), Some(Vec::new()));
        assert_eq!(system.blank_media("cartridge-1"), None);
        let blank = |runtime: &mut MsxRuntime| {
            let mut media = MediaSet::new();
            media.push(MediaImage::new("tape-1", MediaKind::Tape, &[]).writable(true));
            runtime.load_media(&media).expect("blank tape");
        };
        for event in [MediaEvent::Reset, MediaEvent::Eject, MediaEvent::Replace] {
            let mut runtime = MsxRuntime::new(system.model, vec![0x76; 32768]).expect("runtime");
            blank(&mut runtime);
            let machine = runtime.machine_mut().expect("machine");
            let tape = machine.recording_mut().as_mut().expect("blank tape");
            tape.tick(true);
            tape.tick(false);
            match event {
                MediaEvent::Reset => runtime.reset(ResetKind::Hard),
                MediaEvent::Eject => runtime.eject_media("tape-1").expect("eject"),
                _ => blank(&mut runtime),
            }
            let kept = runtime.recording().is_some_and(|t| t.half_waves() > 0);
            assert_eq!(system.keeps_media("tape-1", event), kept, "{event:?}");
            assert!(system.export_tape(&runtime).is_err(), "no bytes were saved");
        }
    }

    #[test]
    fn a_reset_keeps_a_changed_disk_and_other_events_do_not() {
        use emu198x_shell::{
            FirmwareImage, FirmwareSet, HeadlessSession, MediaImage, MediaKind, MediaSet, ResetKind,
        };
        let no_drive = MsxSystem {
            model: Model::SonyHb10p,
        };
        assert_eq!(no_drive.blank_media("disk-1"), None);
        let system = MsxSystem {
            model: Model::PhilipsVg8235,
        };
        assert_eq!(system.blank_media("disk-1"), Some(Vec::new()));
        assert!(system.exports_disk("disk-1") && !system.exports_disk("tape-1"));

        // The BIOS fills the disk's first sector with $5A, then stops: slot 3-3
        // in page 1, drive A, sector 1, Write Sector, a byte for each request.
        let mut bios = vec![
            0xF3, 0x3E, 0x82, 0xD3, 0xAB, 0x3E, 0xCC, 0xD3, 0xA8, 0x3E, 0x8C, 0x32, 0xFF, 0xFF,
            0x3E, 0xC4, 0x32, 0xFD, 0x7F, 0x3E, 0x01, 0x32, 0xFA, 0x7F, 0x3E, 0xA0, 0x32, 0xF8,
            0x7F, 0x01, 0xFF, 0x7F, 0x0A, 0x87, 0xF2, 0x2E, 0x00, 0x38, 0xF9, 0x3E, 0x5A, 0x32,
            0xFB, 0x7F, 0x18, 0xF2, 0x18, 0xFE,
        ];
        bios.resize(0x8000, 0);
        let rom = vec![0; 0x4000];
        let mut firmware = FirmwareSet::new();
        firmware.push(FirmwareImage::new("msx1-bios", &bios));
        firmware.push(FirmwareImage::new("msx2-sub-rom", &rom));
        firmware.push(FirmwareImage::new("msx-disk-rom", &rom));
        let blank = |runtime: &mut MsxRuntime| {
            let mut media = MediaSet::new();
            media.push(MediaImage::new("disk-1", MediaKind::Disk, &[]).writable(true));
            runtime.load_media(&media).expect("blank disk");
        };
        for event in [MediaEvent::Reset, MediaEvent::Eject, MediaEvent::Replace] {
            let mut runtime = MsxRuntime::from_firmware(system.model, &firmware).expect("runtime");
            assert!(system.export_disk(&runtime, "disk-1").is_err());
            blank(&mut runtime);
            let mut session = HeadlessSession::new(runtime, system.model.frame_ticks());
            session.run_frames(5).expect("run");
            let (saved, extension) = system
                .export_disk(session.machine(), "disk-1")
                .expect("disk");
            assert_eq!((extension, saved.len()), ("dsk", 368_640));
            assert_eq!(saved[..512], [0x5A; 512]);

            let runtime = session.machine_mut();
            match event {
                MediaEvent::Reset => runtime.reset(ResetKind::Hard),
                MediaEvent::Eject => runtime.eject_media("disk-1").expect("eject"),
                _ => blank(runtime),
            }
            let kept = system
                .export_disk(runtime, "disk-1")
                .is_ok_and(|(disk, _)| disk == saved);
            assert_eq!(system.keeps_media("disk-1", event), kept, "{event:?}");
        }
    }

    #[test]
    fn cursor_keys_are_keyboard_cells_and_graph_maps() {
        assert_eq!(map_msx_keys(KeyCode::ArrowUp), Some(&["up"][..]));
        assert_eq!(map_msx_keys(KeyCode::KeyA), Some(&["a"][..]));
        assert_eq!(map_msx_keys(KeyCode::Enter), Some(&["enter"][..]));
        assert_eq!(map_msx_keys(KeyCode::AltLeft), Some(&["graph"][..]));
        assert_eq!(map_msx_keys(KeyCode::F1), Some(&["f1"][..]));
        // Keys with no MSX position are ignored.
        assert_eq!(map_msx_keys(KeyCode::PageUp), None);
    }
}
