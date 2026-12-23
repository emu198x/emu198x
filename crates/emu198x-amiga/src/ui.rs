//! Interactive UI mode — the Commodore Amiga on the shared `emu198x-ui` harness.
//!
//! This replaces the former bespoke winit + wgpu runner with a thin
//! [`UiSystem`] descriptor over [`AmigaRuntimeKind`]. The harness owns the
//! window, video filters, framed audio, gamepad/keyboard plumbing, the native
//! menu, save-states, mouse capture, and live variant switching; this file
//! supplies only the Amiga-specific knobs:
//!
//! - **Mouse**: [`mouse_device`](UiSystem::mouse_device) opts the window into
//!   pointer capture as `mouse-1` (Amiga control port 1 / JOY0DAT). The harness
//!   translates cursor motion into relative `PointerMotion` deltas and clicks
//!   into `PointerButton`; [`map_mouse_button`](UiSystem::map_mouse_button) stays
//!   at the default left/right/middle.
//! - **Joystick / keyboard-joystick**: [`AMIGA_JOYSTICK_MAP`] drives control
//!   port 2 (JOY1DAT). In keyboard-joystick mode (toggled with Page Up) the arrow
//!   keys + Space fall through to that port.
//! - **Keyboard**: [`map_amiga_key`] maps each physical host key to one Amiga key
//!   name.
//! - **Variants**: all PAL and NTSC presets grouped by base machine, with
//!   RAM expansions and accelerator configurations named separately. Each
//!   switch resolves the runtime's conventional firmware and rebuilds the
//!   machine; inserted disks and launch overrides are not carried across.
//! - **Reset**: [`after_reset`](UiSystem::after_reset) re-inserts the DF0 ADF so
//!   Machine → Reset keeps the disk (the bespoke runner dropped it).
//!
//! Compiled only with the `ui` Cargo feature; the shared launcher opens the
//! window when no automation flag is given, with the runtime `app.rs` built.

use std::borrow::Cow;
use std::path::PathBuf;
use std::time::Duration;

use emu198x_shell::{
    FamilyRuntime, FirmwareOverrides, MachineCore, MachineError, MediaImage, MediaKind, MediaSet,
    build_variant, read_media_asset,
};
use emu198x_ui::launch::UiApp;
use emu198x_ui::{
    ButtonInputMap, ButtonTarget, HostControl, KeyCode, PlayerInputMap, UiSystem, VariantInfo,
};
use runtime_commodore_amiga::{AmigaLiveAccess, AmigaRuntimeKind, Model};

use crate::app::{Amiga, DEFAULT_FLOPPY_SLOT};

const DEFAULT_SCALE: u32 = 1;
// `AmigaRuntime::run_until` publishes complete video fields. A sub-field
// target therefore still advances one whole field, so the UI must issue one
// run request per displayed field rather than four nominal input slices.
const INPUT_SLICES_PER_FRAME: u32 = 1;
const MOUSE_DEVICE: &str = "mouse-1";

/// Games read the first joystick in control port 2 (JOY1DAT, *Mapping the
/// Amiga* p.460), so the first gamepad goes there.
const AMIGA_JOYSTICK_MAP: ButtonInputMap = ButtonInputMap::new(&const { joystick(2) });

const fn joystick(port: u8) -> [(HostControl, ButtonTarget); 8] {
    [
        (HostControl::Up, ButtonTarget::new(port, "up")),
        (HostControl::Down, ButtonTarget::new(port, "down")),
        (HostControl::Left, ButtonTarget::new(port, "left")),
        (HostControl::Right, ButtonTarget::new(port, "right")),
        (HostControl::South, ButtonTarget::new(port, "fire")), // primary fire
        (HostControl::East, ButtonTarget::new(port, "button2")), // 2nd fire (POTGOR)
        (HostControl::North, ButtonTarget::new(port, "button3")), // 3rd fire (POTGOR)
        (HostControl::West, ButtonTarget::new(port, "fire")),  // alt primary fire
    ]
}

const PLAYER_2_MAP: ButtonInputMap = ButtonInputMap::new(&const { joystick(1) });
const PLAYER_3_MAP: ButtonInputMap = ButtonInputMap::new(&const { joystick(3) });
const PLAYER_4_MAP: ButtonInputMap = ButtonInputMap::new(&const { joystick(4) });

/// The second player's joystick takes the mouse's place in control port 1. The
/// third and fourth are on the parallel port adapter.
static OTHER_PLAYERS: [PlayerInputMap<'static>; 3] = [
    PlayerInputMap::digital(&PLAYER_2_MAP),
    PlayerInputMap::digital(&PLAYER_3_MAP),
    PlayerInputMap::digital(&PLAYER_4_MAP),
];

/// Maps one physical host key to a single-element Amiga key-name slice (the
/// keyboard path; the harness wants `&'static [&'static str]`). Ported from the
/// bespoke `map_amiga_key`, which returned the bare name.
fn map_amiga_key(code: KeyCode) -> Option<&'static [&'static str]> {
    Some(match code {
        KeyCode::Digit1 => &["1"],
        KeyCode::Digit2 => &["2"],
        KeyCode::Digit3 => &["3"],
        KeyCode::Digit4 => &["4"],
        KeyCode::Digit5 => &["5"],
        KeyCode::Digit6 => &["6"],
        KeyCode::Digit7 => &["7"],
        KeyCode::Digit8 => &["8"],
        KeyCode::Digit9 => &["9"],
        KeyCode::Digit0 => &["0"],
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
        KeyCode::Space => &["space"],
        KeyCode::Escape => &["escape"],
        KeyCode::Backspace => &["backspace"],
        KeyCode::Tab => &["tab"],
        KeyCode::Enter | KeyCode::NumpadEnter => &["enter"],
        _ => return None,
    })
}

/// The arrow keys + Space the keyboard-joystick mode steals from the keyboard
/// path and routes through the port-2 button map. Lifted from the bespoke
/// `map_amiga_joystick_key`.
fn map_amiga_joystick_key(code: KeyCode) -> Option<HostControl> {
    Some(match code {
        KeyCode::ArrowUp => HostControl::Up,
        KeyCode::ArrowDown => HostControl::Down,
        KeyCode::ArrowLeft => HostControl::Left,
        KeyCode::ArrowRight => HostControl::Right,
        KeyCode::Space => HostControl::South,
        _ => return None,
    })
}

// ---- The UiSystem ----------------------------------------------------------

/// The Amiga as a [`UiSystem`]. Tracks the active model so the title and the
/// Machine-menu radio follow live switches, the DF0 disk path (so a hard reset
/// can re-insert it), and whether the arrow keys / Space currently drive the
/// port-2 joystick (Page Up).
pub struct AmigaSystem {
    model: Model,
    disk: Option<PathBuf>,
    keyboard_joystick: bool,
    /// Whether the four-player adapter is in the parallel port.
    four_joysticks: bool,
}

impl UiSystem for AmigaSystem {
    type Runtime = AmigaRuntimeKind;

    fn window_title(&self) -> String {
        let mut title = "Emu198x Amiga".to_owned();
        if self.keyboard_joystick {
            title.push_str(" | joy1 keys");
        }
        title
    }

    fn default_scale(&self) -> u32 {
        DEFAULT_SCALE
    }

    fn framebuffer_size(&self, runtime: &Self::Runtime) -> (u32, u32) {
        runtime.framebuffer_dims()
    }

    fn frame_ticks(&self, runtime: &Self::Runtime) -> u64 {
        runtime.native_frame_ticks()
    }

    fn frame_duration(&self, runtime: &Self::Runtime) -> Duration {
        let rate = &runtime.profile().clock.rate;
        Duration::from_secs_f64(
            runtime.native_frame_ticks() as f64 * rate.denominator_hz as f64
                / rate.numerator_hz as f64,
        )
    }

    fn input_slices_per_frame(&self) -> u32 {
        INPUT_SLICES_PER_FRAME
    }

    fn button_map(&self) -> &'static ButtonInputMap {
        &AMIGA_JOYSTICK_MAP
    }

    fn other_players(&self) -> &'static [PlayerInputMap<'static>] {
        if self.four_joysticks {
            &OTHER_PLAYERS
        } else {
            &OTHER_PLAYERS[..1]
        }
    }

    fn mouse_device(&self) -> Option<&'static str> {
        Some(MOUSE_DEVICE)
    }

    fn guest_pointer(&self, runtime: &Self::Runtime) -> Option<(f64, f64)> {
        runtime.mouse_pointer()
    }

    fn pointer_counts_per_pixel(&self, runtime: &Self::Runtime) -> (f64, f64) {
        runtime.mouse_counts_per_pixel()
    }

    fn map_keys(&self, code: KeyCode) -> Option<&'static [&'static str]> {
        // In keyboard-joystick mode the arrow keys + Space fall through to the
        // joystick path (returning `None` here so the harness routes them
        // through `map_key` + the button map instead).
        if self.keyboard_joystick && map_amiga_joystick_key(code).is_some() {
            return None;
        }
        map_amiga_key(code)
    }

    fn map_key(&self, code: KeyCode) -> Option<HostControl> {
        // Only meaningful in keyboard-joystick mode; otherwise the arrow keys +
        // Space are handled as keyboard keys by `map_keys`.
        if self.keyboard_joystick {
            map_amiga_joystick_key(code)
        } else {
            None
        }
    }

    fn handle_key(&mut self, _runtime: &mut Self::Runtime, code: KeyCode, pressed: bool) -> bool {
        if code == KeyCode::PageUp {
            if pressed {
                self.keyboard_joystick = !self.keyboard_joystick;
                eprintln!(
                    "input: keyboard joystick {}",
                    if self.keyboard_joystick {
                        "enabled on port 2"
                    } else {
                        "disabled"
                    }
                );
            }
            return true;
        }
        false
    }

    fn after_reset(&mut self, runtime: &mut Self::Runtime) -> Result<(), MachineError> {
        // Re-insert the DF0 ADF after a hard reset — the bespoke runner dropped
        // the disk on reset; the harness's reset path runs this hook so the disk
        // survives.
        let Some(path) = &self.disk else {
            return Ok(());
        };
        let disk = read_media_asset(path, MediaKind::Disk).map_err(|err| MachineError::Host {
            reason: format!("failed to read disk {}: {err}", path.display()),
        })?;
        let mut media = MediaSet::new();
        media.push(MediaImage::new(
            DEFAULT_FLOPPY_SLOT,
            MediaKind::Disk,
            &disk.bytes,
        ));
        runtime.load_media(&media)
    }

    fn variants(&self) -> Vec<VariantInfo> {
        Model::VARIANTS
            .iter()
            .map(|model| {
                VariantInfo::new(model.variant_id(), model.menu_label())
                    .in_group(model.base_model_label())
            })
            .collect()
    }

    fn current_variant(&self) -> Option<Cow<'static, str>> {
        Some(Cow::Borrowed(self.model.variant_id()))
    }

    fn switch_variant(
        &mut self,
        runtime: &mut Self::Runtime,
        variant: &str,
    ) -> Result<(), MachineError> {
        let model = Model::from_variant_id(variant).ok_or(MachineError::UnsupportedOperation {
            operation: "unknown Amiga variant",
        })?;
        // The target model's Kickstart by convention (env +
        // `~/.emu198x/roms/…`), the same resolution as the shell's
        // `set_machine`, and the chipset variant rebuilt. A launch-time
        // --rom-dir / --kickstart / --cpu override is not carried across a
        // switch (it's model-specific). The inserted disk is lost — this is
        // a hardware model change.
        let drive_sounds = runtime.drive_sounds_enabled();
        *runtime = build_variant::<AmigaRuntimeKind>(model, &FirmwareOverrides::none()).map_err(
            |err| MachineError::Host {
                reason: format!("switching to {}: {err}", model.display_name()),
            },
        )?;
        runtime.set_drive_sounds(drive_sounds);
        runtime.set_parallel_joysticks(self.four_joysticks);
        self.model = model;
        Ok(())
    }
}

// ---- The launcher's window driver -------------------------------------------

impl UiApp for Amiga {
    type System = AmigaSystem;

    fn ui_system(&self) -> AmigaSystem {
        AmigaSystem {
            model: self.model,
            disk: self.disk.clone(),
            keyboard_joystick: false,
            four_joysticks: self.parallel_joysticks,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_player_has_a_port() {
        for (parallel_joysticks, ports) in [(false, &[2, 1][..]), (true, &[2, 1, 3, 4])] {
            let system = Amiga {
                parallel_joysticks,
                ..Amiga::default()
            }
            .ui_system();
            let found: Vec<_> = std::iter::once(system.button_map())
                .chain(system.other_players().iter().map(|player| player.buttons))
                .map(|buttons| buttons.target(HostControl::South).expect("fire"))
                .collect();
            let expected: Vec<_> = ports
                .iter()
                .map(|&port| ButtonTarget::new(port, "fire"))
                .collect();
            assert_eq!(found, expected);
        }
    }

    #[test]
    fn escape_reaches_the_machine_keyboard() {
        assert_eq!(map_amiga_key(KeyCode::Escape), Some(&["escape"][..]));
    }

    #[test]
    fn maps_basic_keyboard_keys() {
        assert_eq!(map_amiga_key(KeyCode::KeyA), Some(&["a"][..]));
        assert_eq!(map_amiga_key(KeyCode::Digit1), Some(&["1"][..]));
        assert_eq!(map_amiga_key(KeyCode::Space), Some(&["space"][..]));
        assert_eq!(map_amiga_key(KeyCode::Enter), Some(&["enter"][..]));
    }

    #[test]
    fn maps_host_keys_to_joystick_mode_controls() {
        assert_eq!(
            map_amiga_joystick_key(KeyCode::ArrowUp),
            Some(HostControl::Up)
        );
        assert_eq!(
            map_amiga_joystick_key(KeyCode::Space),
            Some(HostControl::South)
        );
        // Page Up is never an Amiga matrix key (it toggles keyboard-joystick mode).
        assert_eq!(map_amiga_key(KeyCode::PageUp), None);
    }

    #[test]
    fn variant_ids_round_trip_through_the_runtime_catalogue() {
        for (model, id) in Model::VARIANTS.into_iter().zip(Model::VARIANT_IDS) {
            assert_eq!(model.variant_id(), id, "id `{id}` must round-trip");
            assert_eq!(Model::from_variant_id(id), Some(model));
        }
    }

    #[test]
    fn variants_list_covers_every_runtime_preset() {
        let system = AmigaSystem {
            model: Model::A500OcsPal,
            disk: None,
            keyboard_joystick: false,
            four_joysticks: false,
        };
        let variants = system.variants();
        assert_eq!(variants.len(), runtime_commodore_amiga::profiles().len());
        let ids: Vec<_> = variants.iter().map(|v| v.id.as_ref()).collect();
        assert_eq!(ids, Model::VARIANT_IDS);
        assert_eq!(
            system.current_variant().as_deref(),
            Some("a500"),
            "current variant tracks the active model"
        );
    }

    #[test]
    fn menu_groups_presets_under_six_base_machines() {
        let system = AmigaSystem {
            model: Model::A500OcsPal,
            disk: None,
            keyboard_joystick: false,
            four_joysticks: false,
        };
        let variants = system.variants();
        let mut groups: Vec<_> = variants
            .iter()
            .map(|v| v.group.as_deref().expect("base model"))
            .collect();
        groups.sort_unstable();
        groups.dedup();
        assert_eq!(
            groups,
            [
                "Amiga 1000",
                "Amiga 1200",
                "Amiga 2000",
                "Amiga 500",
                "Amiga 500+",
                "Amiga 600"
            ]
        );
        let a500: Vec<_> = variants
            .iter()
            .filter(|v| v.group.as_deref() == Some("Amiga 500"))
            .collect();
        assert_eq!(a500.len(), 8, "four configurations in each region");
        assert!(a500.iter().any(|v| v.id == "a500-a501-ntsc"
            && v.label.contains("NTSC")
            && v.label.contains("A501")));
    }

    #[test]
    fn window_pacing_follows_the_live_region() {
        // Even when the driver's launch model is PAL, the live runtime owns pacing.
        let system = AmigaSystem {
            model: Model::A500OcsPal,
            disk: None,
            keyboard_joystick: false,
            four_joysticks: false,
        };
        let pal = AmigaRuntimeKind::blank(Model::A500OcsPal);
        let ntsc = AmigaRuntimeKind::blank(Model::A500OcsNtsc);
        assert_eq!(system.frame_ticks(&ntsc), ntsc.native_frame_ticks());
        assert!(system.frame_ticks(&ntsc) < system.frame_ticks(&pal));
        assert!(system.frame_duration(&ntsc) < system.frame_duration(&pal));
    }

    #[test]
    fn whole_field_runtime_uses_one_input_slice() {
        let system = AmigaSystem {
            model: Model::A500OcsPal,
            disk: None,
            keyboard_joystick: false,
            four_joysticks: false,
        };

        assert_eq!(system.input_slices_per_frame(), 1);
    }

    #[test]
    fn page_up_toggles_keyboard_joystick_on_keydown_only() {
        let mut system = AmigaSystem {
            model: Model::A500OcsPal,
            disk: None,
            keyboard_joystick: false,
            four_joysticks: false,
        };
        let mut runtime = blank_runtime();
        // Key-down flips the mode and consumes the key.
        assert!(system.handle_key(&mut runtime, KeyCode::PageUp, true));
        assert!(system.keyboard_joystick);
        // Key-up consumes the key but does not toggle again.
        assert!(system.handle_key(&mut runtime, KeyCode::PageUp, false));
        assert!(system.keyboard_joystick);
        // A second key-down flips it back off.
        assert!(system.handle_key(&mut runtime, KeyCode::PageUp, true));
        assert!(!system.keyboard_joystick);
    }

    #[test]
    fn keyboard_joystick_mode_steals_arrows_and_space_from_keyboard() {
        let mut system = AmigaSystem {
            model: Model::A500OcsPal,
            disk: None,
            keyboard_joystick: false,
            four_joysticks: false,
        };
        // Off: arrows are unmapped keyboard keys, no host control.
        assert_eq!(system.map_key(KeyCode::ArrowUp), None);
        // On: arrows fall through to the joystick path.
        system.keyboard_joystick = true;
        assert_eq!(system.map_keys(KeyCode::ArrowUp), None);
        assert_eq!(system.map_key(KeyCode::ArrowUp), Some(HostControl::Up));
        assert_eq!(system.map_key(KeyCode::Space), Some(HostControl::South));
        // A non-joystick key is still a keyboard key in joystick mode.
        assert!(system.map_keys(KeyCode::KeyA).is_some());
    }

    #[test]
    fn window_title_reflects_keyboard_joystick_mode() {
        let mut system = AmigaSystem {
            model: Model::A500OcsPal,
            disk: None,
            keyboard_joystick: false,
            four_joysticks: false,
        };
        assert_eq!(system.window_title(), "Emu198x Amiga");
        system.keyboard_joystick = true;
        assert_eq!(system.window_title(), "Emu198x Amiga | joy1 keys");
    }

    /// A blank Amiga runtime for tests that only exercise host-side state (key
    /// mapping, the Page-Up toggle) and never touch the runtime.
    fn blank_runtime() -> AmigaRuntimeKind {
        AmigaRuntimeKind::blank(Model::A500OcsPal)
    }
}
