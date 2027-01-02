//! Interactive UI mode — the Commodore 64 and 128 on the shared `emu198x-ui`
//! harness.
//!
//! This replaces the former bespoke winit + wgpu runner with a thin
//! [`UiSystem`] descriptor over [`C64RuntimeKind`]. The harness owns the window,
//! video filters, framed audio, gamepad/keyboard plumbing, the native menu,
//! save-states, tape transport, and live variant switching; this file supplies
//! only the C64-specific knobs:
//!
//! - **Keyboard**: [`map_c64_keys`] maps each physical host key to one or more
//!   C64-matrix key names (the cursor combos, the shifted function keys, the
//!   platform-key Commodore alias). In keyboard-joystick mode (toggled with
//!   Page Up) the arrow keys + Space fall through to the gameport-2 joystick.
//!   RESTORE, which is off the matrix, is F12.
//! - **Gamepad / keyboard-joystick**: [`C64_JOYSTICK_MAP`] drives gameport 2
//!   (port 0); every face button is the single C64 fire.
//! - **Paddles**: `--input paddles` puts a pair in each control port instead,
//!   turned by the mouse and the gamepads' sticks, and port 1's come first.
//! - **Variants**: the four C64 models and the PAL and NTSC C128 as the
//!   Machine-menu radio. [`switch_variant`](UiSystem::switch_variant) rebuilds
//!   the runtime from the model's ROMs by convention.
//! - **C128 screens**: Page Down shows the 40-column VIC-IIe screen or the
//!   80-column VDC screen; the 40/80 key itself is End.
//! - **Drives**: [`drive_ports`](UiSystem::drive_ports) /
//!   [`set_port_drive`](UiSystem::set_port_drive) back the Machine → Drives menu,
//!   letting the user pick a 1541/1571/1581 (or none) per IEC device 8–11.
//!   Models whose DOS ROM was not loaded show disabled.
//! - **Cartridges**, and the ROM in a C128's internal socket: plugging one in or
//!   taking it out restarts the machine, which is when it looks for one.
//! - **Tape**: the transport and turbo shortcuts come free from the harness,
//!   gated on the `tape-1` slot; [`tape_playing`](UiSystem::tape_playing) drives
//!   turbo.
//! - **The C128's own keys**: [`map_c128_keys`], and F11 for CAPS LOCK, which
//!   locks as the real one does.
//!
//! Compiled only with the `ui` Cargo feature; the shared launcher opens the
//! window when no automation flag is given, with the runtime `app.rs` built.

use std::borrow::Cow;
use std::path::Path;
use std::time::Duration;

use emu198x_runtime_commodore_c64::{C64RuntimeKind, C64Variant, DriveKind};
use emu198x_shell::launch::{LaunchError, MachineApp};
use emu198x_shell::{FirmwareOverrides, MachineCore, MachineError, ResetKind, build_variant};
use emu198x_ui::launch::UiApp;
use emu198x_ui::{
    AxisInputMap, AxisTarget, ButtonInputMap, ButtonTarget, DriveOption, DrivePortInfo, HostAxis,
    HostControl, KeyCode, MediaEvent, MouseButton, PlayerInputMap, UiSystem, VariantInfo,
};

use crate::app::{
    C64, CARTRIDGE_SLOT, Controllers, INTERNAL_ROM_SLOT, hold_commodore_key, start_in_c64_mode,
};

const DEFAULT_SCALE: u32 = 2;
const INPUT_SLICES_PER_FRAME: u32 = 8;

// Seam-2 input port convention: port 0 = C64 gameport 2 (CIA1 PA,
// the main "gameport"). See emu198x-runtime-commodore-c64/src/input.rs for
// the full mapping rationale. The host gamepad's face buttons all
// route to FIRE — the C64 stick is single-fire.
const C64_JOYSTICK_MAP: ButtonInputMap = ButtonInputMap::new(&[
    (HostControl::Up, ButtonTarget::new(0, "up")),
    (HostControl::Down, ButtonTarget::new(0, "down")),
    (HostControl::Left, ButtonTarget::new(0, "left")),
    (HostControl::Right, ButtonTarget::new(0, "right")),
    (HostControl::South, ButtonTarget::new(0, "fire")),
    (HostControl::East, ButtonTarget::new(0, "fire")),
    (HostControl::West, ButtonTarget::new(0, "fire")),
    (HostControl::North, ButtonTarget::new(0, "fire")),
]);

/// The joystick in `port`: control port 1, or 3 and 4 in a user-port adapter.
const fn joystick(port: u8) -> [(HostControl, ButtonTarget); 8] {
    [
        (HostControl::Up, ButtonTarget::new(port, "up")),
        (HostControl::Down, ButtonTarget::new(port, "down")),
        (HostControl::Left, ButtonTarget::new(port, "left")),
        (HostControl::Right, ButtonTarget::new(port, "right")),
        (HostControl::South, ButtonTarget::new(port, "fire")),
        (HostControl::East, ButtonTarget::new(port, "fire")),
        (HostControl::West, ButtonTarget::new(port, "fire")),
        (HostControl::North, ButtonTarget::new(port, "fire")),
    ]
}

const PLAYER_2_MAP: ButtonInputMap = ButtonInputMap::new(&const { joystick(1) });
const PLAYER_3_MAP: ButtonInputMap = ButtonInputMap::new(&const { joystick(3) });
const PLAYER_4_MAP: ButtonInputMap = ButtonInputMap::new(&const { joystick(4) });

/// The second player is in control port 1, as the first is in port 2, the main
/// one. The other two need a user-port adapter.
static OTHER_PLAYERS: [PlayerInputMap<'static>; 3] = [
    PlayerInputMap::digital(&PLAYER_2_MAP),
    PlayerInputMap::digital(&PLAYER_3_MAP),
    PlayerInputMap::digital(&PLAYER_4_MAP),
];

/// The button of the paddle in `port` whose button is on joystick line `line`.
const fn paddle_button(port: u8, line: &'static str) -> [(HostControl, ButtonTarget); 4] {
    [
        (HostControl::South, ButtonTarget::new(port, line)),
        (HostControl::East, ButtonTarget::new(port, line)),
        (HostControl::West, ButtonTarget::new(port, line)),
        (HostControl::North, ButtonTarget::new(port, line)),
    ]
}

// Two paddles share a port: one is its "x", with its button on the joystick's
// left line, and the other its "y", with its button on the right. The pair in
// port 1 comes first because games ask for the paddle there: the instructions
// for Clowns and Omega Race (Commodore, 1982) both say port 1.
const PADDLE_1_BUTTONS: ButtonInputMap = ButtonInputMap::new(&const { paddle_button(1, "left") });
const PADDLE_2_BUTTONS: ButtonInputMap = ButtonInputMap::new(&const { paddle_button(1, "right") });
const PADDLE_3_BUTTONS: ButtonInputMap = ButtonInputMap::new(&const { paddle_button(2, "left") });
const PADDLE_4_BUTTONS: ButtonInputMap = ButtonInputMap::new(&const { paddle_button(2, "right") });

static NO_AXES: AxisInputMap = AxisInputMap::new(&[]);
static PADDLE_1_AXIS: AxisInputMap =
    AxisInputMap::new(&[(HostAxis::LeftStickX, AxisTarget::new(1, "x"))]);
const PADDLE_2_AXIS: AxisInputMap =
    AxisInputMap::new(&[(HostAxis::LeftStickX, AxisTarget::new(1, "y"))]);
const PADDLE_3_AXIS: AxisInputMap =
    AxisInputMap::new(&[(HostAxis::LeftStickX, AxisTarget::new(2, "x"))]);
const PADDLE_4_AXIS: AxisInputMap =
    AxisInputMap::new(&[(HostAxis::LeftStickX, AxisTarget::new(2, "y"))]);

static OTHER_PADDLES: [PlayerInputMap<'static>; 3] = [
    PlayerInputMap {
        buttons: &PADDLE_2_BUTTONS,
        axes: &PADDLE_2_AXIS,
    },
    PlayerInputMap {
        buttons: &PADDLE_3_BUTTONS,
        axes: &PADDLE_3_AXIS,
    },
    PlayerInputMap {
        buttons: &PADDLE_4_BUTTONS,
        axes: &PADDLE_4_AXIS,
    },
];

/// Maps one physical host key to one or more C64-matrix key names. Lifted
/// verbatim from the bespoke `map_c64_keys`.
fn map_c64_keys(code: KeyCode) -> Option<&'static [&'static str]> {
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
        KeyCode::Enter | KeyCode::NumpadEnter => &["return"],
        KeyCode::Space => &["space"],
        KeyCode::Backspace | KeyCode::Delete => &["delete"],
        KeyCode::ShiftLeft => &["lshift"],
        KeyCode::ShiftRight => &["rshift"],
        KeyCode::ControlLeft | KeyCode::ControlRight => &["ctrl"],
        KeyCode::AltLeft | KeyCode::AltRight | KeyCode::SuperLeft | KeyCode::SuperRight => {
            &["commodore"]
        }
        KeyCode::ArrowRight => &["right"],
        KeyCode::ArrowLeft => &["lshift", "right"],
        KeyCode::ArrowDown => &["down"],
        KeyCode::ArrowUp => &["lshift", "down"],
        KeyCode::Home => &["home"],
        KeyCode::F1 => &["f1"],
        KeyCode::F2 => &["lshift", "f1"],
        KeyCode::F3 => &["f3"],
        KeyCode::F4 => &["lshift", "f3"],
        KeyCode::F5 => &["f5"],
        KeyCode::F6 => &["lshift", "f5"],
        KeyCode::F7 => &["f7"],
        KeyCode::F8 => &["lshift", "f7"],
        KeyCode::Minus => &["minus"],
        KeyCode::Equal => &["equals"],
        KeyCode::Comma => &["comma"],
        KeyCode::Period => &["period"],
        KeyCode::Slash => &["slash"],
        KeyCode::Semicolon => &["semicolon"],
        KeyCode::Quote => &["colon"],
        KeyCode::BracketLeft => &["at"],
        KeyCode::BracketRight => &["asterisk"],
        KeyCode::Backslash => &["plus"],
        KeyCode::Backquote => &["leftarrow"],
        KeyCode::Tab => &["runstop"],
        KeyCode::F12 => &["restore"],
        // The C128's 40/80 DISPLAY key; a C64 has no such key and drops it.
        KeyCode::End => &["40/80"],
        _ => return None,
    })
}

/// The keys only a C128 has, which come before [`map_c64_keys`] while one is
/// running. The right Alt key is ALT, and the left one stays the Commodore key.
///
/// The host's Tab key is RUN/STOP, as on the C64, so F9 is TAB. The host's arrow
/// keys stay on the cursor keys the C64 shares, which work in C64 mode too: the
/// grey ones are for scripts.
fn map_c128_keys(code: KeyCode) -> Option<&'static [&'static str]> {
    Some(match code {
        KeyCode::Escape => &["escape"],
        KeyCode::F9 => &["tab"],
        KeyCode::F10 => &["help"],
        KeyCode::AltRight => &["alt"],
        KeyCode::Insert => &["linefeed"],
        KeyCode::Pause | KeyCode::ScrollLock => &["noscroll"],
        KeyCode::Numpad0 => &["keypad0"],
        KeyCode::Numpad1 => &["keypad1"],
        KeyCode::Numpad2 => &["keypad2"],
        KeyCode::Numpad3 => &["keypad3"],
        KeyCode::Numpad4 => &["keypad4"],
        KeyCode::Numpad5 => &["keypad5"],
        KeyCode::Numpad6 => &["keypad6"],
        KeyCode::Numpad7 => &["keypad7"],
        KeyCode::Numpad8 => &["keypad8"],
        KeyCode::Numpad9 => &["keypad9"],
        KeyCode::NumpadAdd => &["keypadplus"],
        KeyCode::NumpadSubtract => &["keypadminus"],
        KeyCode::NumpadDecimal => &["keypadperiod"],
        KeyCode::NumpadEnter => &["keypadenter"],
        _ => return None,
    })
}

/// The arrow keys + Space the keyboard-joystick mode steals from the keyboard
/// path and routes through the gameport-2 button map. Lifted from the bespoke
/// `map_c64_joystick_key`.
fn map_c64_joystick_key(code: KeyCode) -> Option<HostControl> {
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

/// The C64 family as a [`UiSystem`]. Tracks the active model so the title and the
/// Machine-menu radio follow live switches, and whether the arrow keys /
/// Space currently drive the gameport-2 joystick (Page Up).
pub struct C64System {
    model: C64Variant,
    keyboard_joystick: bool,
    /// What is in the control ports.
    controllers: Controllers,
    /// A user-port adapter is plugged in.
    four_joysticks: bool,
    /// `--turbo-tape`: start with the tape fast-forwarding.
    turbo_tape: bool,
    /// `--c64-mode`: each reset holds the C128's Commodore key down.
    c64_mode: bool,
}

impl UiSystem for C64System {
    type Runtime = C64RuntimeKind;

    fn window_title(&self) -> String {
        let machine = if self.model.is_c128() {
            "Commodore 128"
        } else {
            "Commodore 64"
        };
        format!("Emu198x | {machine} ({})", self.model.menu_label())
    }

    fn default_scale(&self) -> u32 {
        DEFAULT_SCALE
    }

    /// The picture being shown: the VIC-II's, or the C128's VDC when Page
    /// Down has picked the 80-column screen.
    fn framebuffer_size(&self, runtime: &Self::Runtime) -> (u32, u32) {
        let (_, width, height) = runtime.rgba_frame();
        (width, height)
    }

    fn frame_ticks(&self, _runtime: &Self::Runtime) -> u64 {
        u64::from(self.model.timing().cycles_per_frame)
    }

    fn frame_duration(&self, _runtime: &Self::Runtime) -> Duration {
        let timing = self.model.timing();
        Duration::from_secs_f64(f64::from(timing.cycles_per_frame) / timing.cpu_hz as f64)
    }

    fn input_slices_per_frame(&self) -> u32 {
        INPUT_SLICES_PER_FRAME
    }

    fn button_map(&self) -> &'static ButtonInputMap {
        match self.controllers {
            Controllers::Joysticks => &C64_JOYSTICK_MAP,
            Controllers::Paddles => &PADDLE_1_BUTTONS,
        }
    }

    fn axis_map(&self) -> &'static AxisInputMap {
        match self.controllers {
            Controllers::Joysticks => &NO_AXES,
            Controllers::Paddles => &PADDLE_1_AXIS,
        }
    }

    fn other_players(&self) -> &'static [PlayerInputMap<'static>] {
        match self.controllers {
            Controllers::Paddles => &OTHER_PADDLES,
            Controllers::Joysticks if self.four_joysticks => &OTHER_PLAYERS,
            Controllers::Joysticks => &OTHER_PLAYERS[..1],
        }
    }

    /// The mouse turns the first paddle.
    fn aim_port(&self) -> Option<u8> {
        (self.controllers == Controllers::Paddles).then_some(1)
    }

    /// The first paddle's button is the joystick's left line.
    fn map_aim_button(&self, button: MouseButton) -> Option<&'static str> {
        (button == MouseButton::Left).then_some("left")
    }

    fn map_keys(&self, code: KeyCode) -> Option<&'static [&'static str]> {
        // In keyboard-joystick mode the arrow keys + Space fall through to the
        // joystick path (returning `None` here so the harness routes them
        // through `map_key` + the button map instead).
        if self.keyboard_joystick && map_c64_joystick_key(code).is_some() {
            return None;
        }
        if self.model.is_c128()
            && let Some(keys) = map_c128_keys(code)
        {
            return Some(keys);
        }
        map_c64_keys(code)
    }

    fn map_key(&self, code: KeyCode) -> Option<HostControl> {
        // Only meaningful in keyboard-joystick mode; otherwise the arrow keys +
        // Space are handled as keyboard keys by `map_keys`.
        if self.keyboard_joystick {
            map_c64_joystick_key(code)
        } else {
            None
        }
    }

    /// Keys stay down through a reset, and Command is both the Commodore key
    /// and part of the reset shortcut. So the key goes up here, or the
    /// shortcut would always start a C128 in C64 mode.
    fn after_reset(&mut self, runtime: &mut Self::Runtime) -> Result<(), MachineError> {
        if self.c64_mode {
            return start_in_c64_mode(runtime);
        }
        hold_commodore_key(runtime, false);
        Ok(())
    }

    /// A machine looks for a cartridge or function ROM only as it starts, and pulling one out
    /// takes the running program with it. So either restarts the machine, as if
    /// it had been done with the power off.
    fn media_changed(
        &mut self,
        runtime: &mut Self::Runtime,
        slot: &str,
        _path: Option<&Path>,
    ) -> Result<(), String> {
        if !matches!(slot, CARTRIDGE_SLOT | INTERNAL_ROM_SLOT) {
            return Ok(());
        }
        runtime.reset(ResetKind::Hard);
        self.after_reset(runtime).map_err(|err| err.to_string())
    }

    fn handle_key(&mut self, runtime: &mut Self::Runtime, code: KeyCode, pressed: bool) -> bool {
        if code == KeyCode::PageDown {
            if pressed && runtime.as_c128().is_some() {
                let eighty = !runtime.alternate_screen();
                runtime.set_alternate_screen(eighty);
                eprintln!("display: {} columns", if eighty { 80 } else { 40 });
            }
            return true;
        }
        // macOS sends no Caps Lock event, so F11 does the same.
        if matches!(code, KeyCode::CapsLock | KeyCode::F11)
            && let Some(c128) = runtime.as_c128_mut()
        {
            if pressed {
                let down = !c128.machine().caps_lock();
                c128.machine_mut().set_caps_lock(down);
                eprintln!("CAPS LOCK: {}", if down { "down" } else { "up" });
            }
            return true;
        }
        if code == KeyCode::PageUp {
            // With paddles plugged in there is no joystick to switch to.
            if pressed && self.controllers == Controllers::Joysticks {
                self.keyboard_joystick = !self.keyboard_joystick;
                eprintln!(
                    "input: keyboard joystick {}",
                    if self.keyboard_joystick {
                        "enabled on gameport 2"
                    } else {
                        "disabled"
                    }
                );
            }
            return true;
        }
        false
    }

    fn starts_fast_forwarding_tape(&self) -> bool {
        self.turbo_tape
    }

    fn tape_playing(&self, runtime: &Self::Runtime) -> bool {
        runtime.tape_is_playing()
    }

    fn tape_export_filter(&self) -> Option<(&'static str, &'static str)> {
        Some(("Commodore tape recording", "tap"))
    }

    fn export_tape(&self, runtime: &Self::Runtime) -> Result<Vec<u8>, String> {
        runtime
            .flush_tape_image()?
            // A TAP file with nothing after its 20-byte header holds no recording.
            .filter(|tap| tap.len() > 20)
            .ok_or_else(|| "There is no tape recording to export. Insert a blank tape, press Play for RECORD and PLAY, and wait for SAVE to finish.".to_owned())
    }

    /// A tape, or a disk formatted for the 1541 and 1571.
    fn blank_media(&self, slot: &str) -> Option<Vec<u8>> {
        match slot {
            "tape-1" => Some(Vec::new()),
            "drive-8" => format198x_commodore_c64_d64::master("BLANK", "01", &[]).ok(),
            _ => None,
        }
    }

    /// A reset leaves the tape and disks in place. The tape deck has no eject.
    fn keeps_media(&self, slot: &str, event: MediaEvent) -> bool {
        event == MediaEvent::Reset || (slot == "tape-1" && event == MediaEvent::Eject)
    }

    fn exports_disk(&self, slot: &str) -> bool {
        slot.starts_with("drive-")
    }

    fn export_disk(
        &self,
        runtime: &Self::Runtime,
        slot: &str,
    ) -> Result<(Vec<u8>, &'static str), String> {
        let disk = slot
            .strip_prefix("drive-")
            .and_then(|device| device.parse().ok())
            .and_then(|device| runtime.flush_drive_image(device))
            .ok_or_else(|| "There is no disk in the drive to export.".to_owned())?;
        let extension = disk_extension(&disk);
        Ok((disk, extension))
    }

    /// Capture host mouse motion as `mouse-1` so a 1351 plugged in with
    /// `--mouse-1351` is drivable from the window. When no mouse is attached
    /// the runtime drops the events; the cursor is never grabbed, so
    /// keyboard/joystick users are unaffected.
    fn mouse_device(&self) -> Option<&'static str> {
        Some("mouse-1")
    }

    // A count is one 1351 count, which the 1351 manual's driver turns into
    // one step of its pointer: a hires pixel across, a line down, so one
    // framebuffer pixel each way. With no system pointer to find, the counts
    // replay the cursor's movement at this rate.
    fn pointer_counts_per_pixel(&self, _runtime: &Self::Runtime) -> (f64, f64) {
        (1.0, 1.0)
    }

    fn variants(&self) -> Vec<VariantInfo> {
        C64Variant::all()
            .into_iter()
            .map(|model| VariantInfo::new(model.variant_id(), model.menu_label()))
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
        let model =
            C64Variant::from_variant_id(variant).ok_or(MachineError::UnsupportedOperation {
                operation: "unknown Commodore 64 family variant",
            })?;
        // The model's ROMs by convention (env + `~/.emu198x/roms/…`), the
        // same resolution as the shell's `set_machine` and the Spectrum's
        // and Amiga's menus. A launch-time --rom-dir / --kernal pin is not
        // carried across a switch. The harness re-paces and refreshes;
        // state/media are not preserved (a hardware swap).
        *runtime =
            build_variant::<C64RuntimeKind>(model, &FirmwareOverrides::none()).map_err(|err| {
                MachineError::Host {
                    reason: format!("switching to {}: {err}", model.menu_label()),
                }
            })?;
        self.model = model;
        self.c64_mode = false;
        Ok(())
    }

    fn drive_ports(&self, runtime: &Self::Runtime) -> Vec<DrivePortInfo> {
        // The IEC bus carries devices 8–11 on a C64 and a C128; each can hold a
        // 1541, 1571, or 1581 (or be empty). Availability follows the loaded
        // DOS ROMs.
        (8u8..=11)
            .map(|device| DrivePortInfo {
                device,
                label: Cow::Owned(format!("Device {device}")),
                options: vec![
                    DriveOption {
                        id: Cow::Borrowed("none"),
                        label: Cow::Borrowed("Empty"),
                        available: true,
                    },
                    drive_option(runtime, DriveKind::C1541, "1541"),
                    drive_option(runtime, DriveKind::C1571, "1571"),
                    drive_option(runtime, DriveKind::C1581, "1581"),
                ],
                current: Cow::Borrowed(drive_kind_id(runtime.port_drive_kind(device))),
            })
            .collect()
    }

    fn set_port_drive(
        &mut self,
        runtime: &mut Self::Runtime,
        device: u8,
        kind_id: &str,
    ) -> Result<(), MachineError> {
        let kind = drive_kind_for_id(kind_id).ok_or(MachineError::UnsupportedOperation {
            operation: "unknown drive model",
        })?;
        runtime.set_port_drive(device, kind)
    }
}

/// The usual file extension for a disk image, told by its contents.
fn disk_extension(disk: &[u8]) -> &'static str {
    match disk.len() {
        _ if disk.starts_with(b"GCR-1541") => "g64",
        // 1581 disks hold 3,200 sectors and 1571 disks 1,366, some with an
        // error byte for each.
        819_200.. => "d81",
        349_696.. => "d71",
        _ => "d64",
    }
}

/// The Drives-menu option id for a drive model (or `"none"` for an empty port).
fn drive_kind_id(kind: Option<DriveKind>) -> &'static str {
    match kind {
        None => "none",
        Some(DriveKind::C1541) => "1541",
        Some(DriveKind::C1571) => "1571",
        Some(DriveKind::C1581) => "1581",
    }
}

/// Parse a Drives-menu option id into a drive selection. The outer `None` is an
/// unknown id; the inner `None` is the empty-port choice.
fn drive_kind_for_id(id: &str) -> Option<Option<DriveKind>> {
    match id {
        "none" => Some(None),
        "1541" => Some(Some(DriveKind::C1541)),
        "1571" => Some(Some(DriveKind::C1571)),
        "1581" => Some(Some(DriveKind::C1581)),
        _ => None,
    }
}

/// A Drives menu option for `kind`, disabled when its DOS ROM was not loaded.
fn drive_option(runtime: &C64RuntimeKind, kind: DriveKind, id: &'static str) -> DriveOption {
    DriveOption {
        id: Cow::Borrowed(id),
        label: Cow::Borrowed(id),
        available: runtime.drive_kind_available(kind),
    }
}

// ---- The launcher's window driver -------------------------------------------

impl UiApp for C64 {
    type System = C64System;

    fn ui_system(&self) -> C64System {
        C64System {
            model: self.model,
            keyboard_joystick: false,
            controllers: self.controllers,
            four_joysticks: self.user_port_joysticks.is_some(),
            turbo_tape: self.turbo_tape,
            c64_mode: self.c64_mode,
        }
    }

    /// The runtime for the window, whose `--disk` takes writes in memory so
    /// that File → Export can keep them.
    fn build_ui_runtime(&self) -> Result<Self::Runtime, LaunchError> {
        let app = Self {
            disk_writable: true,
            ..self.clone()
        };
        app.build_runtime()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu198x_runtime_commodore_c64::AsC64Runtime;
    use emu198x_runtime_commodore_c64::{C128Model, Model, UserPortJoysticks};

    #[test]
    fn each_player_has_a_port() {
        for (user_port_joysticks, ports) in [
            (None, &[1][..]),
            (Some(UserPortJoysticks::Starbyte), &[1, 3, 4]),
        ] {
            let app = C64 {
                user_port_joysticks,
                ..C64::default()
            };
            let found: Vec<_> = app
                .ui_system()
                .other_players()
                .iter()
                .map(|player| player.buttons.target(HostControl::South).expect("fire"))
                .collect();
            let expected: Vec<_> = ports
                .iter()
                .map(|&port| ButtonTarget::new(port, "fire"))
                .collect();
            assert_eq!(found, expected);
        }
    }

    #[test]
    fn key_map_covers_cursors_and_shifted_function_keys() {
        assert_eq!(
            map_c64_keys(KeyCode::ArrowLeft),
            Some(&["lshift", "right"][..])
        );
        assert_eq!(
            map_c64_keys(KeyCode::ArrowUp),
            Some(&["lshift", "down"][..])
        );
        assert_eq!(map_c64_keys(KeyCode::F2), Some(&["lshift", "f1"][..]));
        assert_eq!(map_c64_keys(KeyCode::F8), Some(&["lshift", "f7"][..]));
        assert_eq!(map_c64_keys(KeyCode::Tab), Some(&["runstop"][..]));
        assert_eq!(map_c64_keys(KeyCode::F12), Some(&["restore"][..]));
        assert_eq!(map_c64_keys(KeyCode::AltLeft), Some(&["commodore"][..]));
        // Page Up is never a C64 matrix key (it toggles keyboard-joystick mode).
        assert_eq!(map_c64_keys(KeyCode::PageUp), None);
    }

    #[test]
    fn joystick_key_map_is_host_only() {
        assert_eq!(
            map_c64_joystick_key(KeyCode::ArrowLeft),
            Some(HostControl::Left)
        );
        assert_eq!(
            map_c64_joystick_key(KeyCode::Space),
            Some(HostControl::South)
        );
        assert_eq!(map_c64_joystick_key(KeyCode::F8), None);
    }

    #[test]
    fn the_variant_menu_lists_every_model_by_its_id() {
        let system = C64System {
            model: Model::C64cNtsc.into(),
            keyboard_joystick: false,
            controllers: Controllers::Joysticks,
            four_joysticks: false,
            turbo_tape: false,
            c64_mode: false,
        };
        let ids: Vec<_> = system.variants().iter().map(|v| v.id.to_string()).collect();
        assert_eq!(ids, C64Variant::VARIANT_IDS);
        assert_eq!(system.current_variant().as_deref(), Some("c64c-ntsc"));
    }

    #[test]
    fn page_up_toggles_keyboard_joystick_on_keydown_only() {
        let mut system = C64System {
            model: Model::C64PalBreadbin.into(),
            keyboard_joystick: false,
            controllers: Controllers::Joysticks,
            four_joysticks: false,
            turbo_tape: false,
            c64_mode: false,
        };
        // Key-down flips the mode and consumes the key.
        assert!(c64system_handle_pageup(&mut system, true));
        assert!(system.keyboard_joystick);
        // Key-up consumes the key but does not toggle again.
        assert!(c64system_handle_pageup(&mut system, false));
        assert!(system.keyboard_joystick);
        // A second key-down flips it back off.
        assert!(c64system_handle_pageup(&mut system, true));
        assert!(!system.keyboard_joystick);
    }

    /// Test helper: exercise `handle_key` for Page Up without a live runtime
    /// (the C64 `handle_key` ignores the runtime for the Page-Up toggle).
    fn c64system_handle_pageup(system: &mut C64System, pressed: bool) -> bool {
        // The runtime argument is unused by the Page-Up branch, so a null
        // pointer read is never reached; route through a fresh blank runtime to
        // satisfy the signature without booting firmware.
        let mut runtime = C64RuntimeKind::blank(Model::C64PalBreadbin.into());
        system.handle_key(&mut runtime, KeyCode::PageUp, pressed)
    }

    #[test]
    fn keyboard_joystick_mode_steals_arrows_and_space_from_keyboard() {
        let mut system = C64System {
            model: Model::C64PalBreadbin.into(),
            keyboard_joystick: false,
            controllers: Controllers::Joysticks,
            four_joysticks: false,
            turbo_tape: false,
            c64_mode: false,
        };
        // Off: arrows are keyboard keys, no host control.
        assert!(system.map_keys(KeyCode::ArrowUp).is_some());
        assert_eq!(system.map_key(KeyCode::ArrowUp), None);
        // On: arrows fall through to the joystick path.
        system.keyboard_joystick = true;
        assert_eq!(system.map_keys(KeyCode::ArrowUp), None);
        assert_eq!(system.map_key(KeyCode::ArrowUp), Some(HostControl::Up));
        assert_eq!(system.map_key(KeyCode::Space), Some(HostControl::South));
        // A non-joystick key is still a keyboard key in joystick mode.
        assert!(system.map_keys(KeyCode::KeyA).is_some());
    }

    fn blank_system() -> C64System {
        C64System {
            model: Model::C64PalBreadbin.into(),
            keyboard_joystick: false,
            controllers: Controllers::Joysticks,
            four_joysticks: false,
            turbo_tape: false,
            c64_mode: false,
        }
    }

    #[test]
    fn a_1351_count_is_one_framebuffer_pixel() {
        let system = blank_system();
        let runtime = C64RuntimeKind::blank(Model::C64PalBreadbin.into());
        assert_eq!(system.mouse_device(), Some("mouse-1"));
        assert_eq!(system.guest_pointer(&runtime), None, "no system pointer");
        assert_eq!(system.pointer_counts_per_pixel(&runtime), (1.0, 1.0));
    }

    #[test]
    fn drive_kind_ids_round_trip() {
        for kind in [
            None,
            Some(DriveKind::C1541),
            Some(DriveKind::C1571),
            Some(DriveKind::C1581),
        ] {
            assert_eq!(drive_kind_for_id(drive_kind_id(kind)), Some(kind));
        }
        assert_eq!(drive_kind_for_id("bogus"), None);
    }

    #[test]
    fn drive_ports_describes_all_four_iec_devices() {
        // A blank runtime has no drive DOS ROMs, so every model is unavailable
        // and every port is empty — the descriptor still lists all four devices.
        let system = blank_system();
        let runtime = C64RuntimeKind::blank(Model::C64PalBreadbin.into());
        let ports = system.drive_ports(&runtime);

        assert_eq!(ports.len(), 4);
        for (index, port) in ports.iter().enumerate() {
            assert_eq!(port.device, 8 + index as u8);
            assert_eq!(port.current, "none");
            let ids: Vec<&str> = port.options.iter().map(|o| o.id.as_ref()).collect();
            assert_eq!(ids, ["none", "1541", "1571", "1581"]);
            // "Empty" is always selectable; the models need their ROMs.
            assert!(port.options[0].available);
            assert!(port.options[1..].iter().all(|o| !o.available));
        }
    }

    #[test]
    fn set_port_drive_clears_maps_and_rejects_unknown_ids() {
        let mut system = blank_system();
        let mut runtime = C64RuntimeKind::blank(Model::C64PalBreadbin.into());

        // "none" empties a port and needs no firmware.
        assert!(system.set_port_drive(&mut runtime, 8, "none").is_ok());
        // A model whose ROM is absent is rejected (blank runtime has none).
        assert!(matches!(
            system.set_port_drive(&mut runtime, 8, "1541"),
            Err(MachineError::MissingFirmware { .. })
        ));
        // An unrecognised id is rejected before touching the runtime.
        assert!(matches!(
            system.set_port_drive(&mut runtime, 8, "bogus"),
            Err(MachineError::UnsupportedOperation { .. })
        ));
    }

    #[test]
    fn a_c128_shows_either_screen_and_has_the_drives_menu() {
        let mut system = C64System {
            model: C128Model::C128Pal.into(),
            keyboard_joystick: false,
            controllers: Controllers::Joysticks,
            four_joysticks: false,
            turbo_tape: false,
            c64_mode: false,
        };
        assert!(system.window_title().contains("Commodore 128"));
        let mut runtime = C64RuntimeKind::blank(C128Model::C128Pal.into());
        let vic = system.framebuffer_size(&runtime);
        assert!(system.handle_key(&mut runtime, KeyCode::PageDown, true));
        assert_eq!(system.framebuffer_size(&runtime), (704, 270));
        assert!(system.handle_key(&mut runtime, KeyCode::PageDown, true));
        assert_eq!(system.framebuffer_size(&runtime), vic);
        assert_eq!(system.drive_ports(&runtime).len(), 4);
        assert!(system.set_port_drive(&mut runtime, 8, "none").is_ok());
        assert!(matches!(
            system.set_port_drive(&mut runtime, 8, "1571"),
            Err(MachineError::MissingFirmware { .. })
        ));
        assert!(!system.tape_playing(&runtime));
        assert_eq!(map_c64_keys(KeyCode::End), Some(&["40/80"][..]));
    }

    #[test]
    fn a_c128_has_its_own_keys_and_a_caps_lock_that_locks() {
        let mut system = C64System {
            model: C128Model::C128Pal.into(),
            ..blank_system()
        };
        let mut c128 = C64RuntimeKind::blank(C128Model::C128Pal.into());
        for (code, name) in [
            (KeyCode::Escape, "escape"),
            (KeyCode::Numpad7, "keypad7"),
            (KeyCode::NumpadEnter, "keypadenter"),
            (KeyCode::AltLeft, "commodore"),
            (KeyCode::AltRight, "alt"),
            (KeyCode::Tab, "runstop"),
            (KeyCode::KeyA, "a"),
        ] {
            assert_eq!(system.map_keys(code), Some(&[name][..]), "{code:?}");
        }
        let locked = |runtime: &C64RuntimeKind| {
            let c128 = runtime.as_c128().expect("a C128");
            c128.machine().caps_lock()
        };
        for down in [true, false] {
            assert!(system.handle_key(&mut c128, KeyCode::F11, true));
            assert!(system.handle_key(&mut c128, KeyCode::F11, false));
            assert_eq!(locked(&c128), down);
        }

        let mut system = blank_system();
        let mut c64 = C64RuntimeKind::blank(Model::C64PalBreadbin.into());
        assert_eq!(system.map_keys(KeyCode::Escape), None);
        assert_eq!(system.map_keys(KeyCode::NumpadEnter), Some(&["return"][..]));
        assert!(!system.handle_key(&mut c64, KeyCode::F11, true));
    }

    #[test]
    fn a_blank_tape_goes_in_either_machine_and_exports_once_recorded() {
        for model in [
            C64Variant::from(Model::C64PalBreadbin),
            C128Model::C128Pal.into(),
        ] {
            let system = C64System {
                model,
                ..blank_system()
            };
            let mut runtime = C64RuntimeKind::blank(model);
            let blank = system.blank_media("tape-1").expect("a blank tape");
            let mut media = emu198x_shell::MediaSet::new();
            media.push(
                emu198x_shell::MediaImage::new("tape-1", emu198x_shell::MediaKind::Tape, &blank)
                    .writable(true),
            );
            runtime.load_media(&media).expect("insert");
            let reason = system.export_tape(&runtime).expect_err("nothing recorded");
            assert!(reason.contains("no tape recording"), "{reason}");
        }
    }

    /// Command+Shift+R is still down as the machine resets.
    #[test]
    fn the_reset_shortcut_does_not_hold_the_commodore_key() {
        let mut system = C64System {
            model: C128Model::C128Pal.into(),
            ..blank_system()
        };
        let mut runtime = C64RuntimeKind::blank(C128Model::C128Pal.into());
        let pressed = |runtime: &mut C64RuntimeKind| {
            let c128 = runtime.as_c128_mut().expect("a C128");
            c128.machine_mut().keyboard_mut().scan(0x7F) & 0x20 == 0
        };
        hold_commodore_key(&mut runtime, true);
        runtime.reset(ResetKind::Hard);
        assert!(pressed(&mut runtime), "a reset leaves the key down");
        system.after_reset(&mut runtime).expect("reset");
        assert!(!pressed(&mut runtime));
    }

    /// Changing a cartridge or a function ROM restarts the machine; changing a
    /// disk does not.
    #[test]
    fn only_a_cartridge_or_rom_change_restarts_the_machine() {
        for model in [
            C128Model::C128Pal.into(),
            C64Variant::from(Model::C64PalBreadbin),
        ] {
            let mut system = C64System {
                model,
                ..blank_system()
            };
            let mut runtime = C64RuntimeKind::blank(model);
            for (slot, restarts) in [
                ("drive-8", false),
                ("cartridge-1", true),
                ("internal-rom", true),
            ] {
                let until = runtime.time().saturating_add(20_000);
                runtime
                    .run_until(
                        until,
                        &mut HostIo {
                            input_events: &[],
                            frame_sink: &mut NullFrameSink,
                            audio_sink: &mut NullAudioSink,
                            trace_sink: &mut NullTraceSink,
                        },
                    )
                    .expect("run");
                let ran = runtime.time();
                system
                    .media_changed(&mut runtime, slot, None)
                    .expect("changed");
                assert_eq!(runtime.time() < ran, restarts, "{model:?} {slot}");
            }
        }
    }

    #[test]
    fn page_down_leaves_a_c64_on_its_one_screen() {
        let mut system = blank_system();
        let mut runtime = C64RuntimeKind::blank(Model::C64PalBreadbin.into());
        let size = system.framebuffer_size(&runtime);
        assert!(system.handle_key(&mut runtime, KeyCode::PageDown, true));
        assert_eq!(system.framebuffer_size(&runtime), size);
    }

    use emu198x_runtime_commodore_c64::C64SessionQueryProvider;
    use emu198x_shell::{
        ControlCommand, HeadlessSession, HostIo, MachineCore, MediaImage, MediaKind, MediaSet,
        MediaTransportAction, MediaTransportCommand, NullAudioSink, NullFrameSink, NullTraceSink,
        ResetKind,
    };

    type Session = HeadlessSession<C64RuntimeKind, C64SessionQueryProvider>;

    fn screen(session: &Session) -> String {
        let machine = session.machine().as_c64().expect("C64").machine();
        (0x0400..0x07E8)
            .map(|at| match machine.peek(at) & 0x7F {
                code @ 1..=26 => char::from(code + 64),
                code @ 32..=63 => char::from(code),
                _ => ' ',
            })
            .collect()
    }

    fn poke(session: &mut Session, at: u16, byte: u8) {
        let c64 = session.machine_mut().as_c64_mut().expect("C64");
        c64.machine_mut().poke(at, byte);
    }

    fn booted() -> Session {
        let app = C64::default();
        let ticks = u64::from(app.model.timing().cycles_per_frame);
        let runtime = app.build_ui_runtime().expect("ROMs");
        HeadlessSession::new_with_query_provider(runtime, ticks, C64SessionQueryProvider)
    }

    fn system() -> C64System {
        C64::default().ui_system()
    }

    #[test]
    fn turbo_tape_starts_the_window_fast_forwarding() {
        for turbo_tape in [false, true] {
            let app = C64 {
                turbo_tape,
                ..C64::default()
            };
            assert_eq!(app.ui_system().starts_fast_forwarding_tape(), turbo_tape);
        }
    }

    #[test]
    fn disk_extensions_follow_the_image() {
        assert_eq!(disk_extension(b"GCR-1541 and more"), "g64");
        for (size, extension) in [
            (174_848, "d64"),
            (175_531, "d64"),
            (349_696, "d71"),
            (351_062, "d71"),
            (819_200, "d81"),
            (822_400, "d81"),
        ] {
            assert_eq!(disk_extension(&vec![0; size]), extension);
        }
    }

    fn insert(session: &mut Session, slot: &'static str, kind: MediaKind, bytes: &[u8], new: bool) {
        let mut media = MediaSet::new();
        media.push(MediaImage::new(slot, kind, bytes).writable(new));
        session.load_media(&media).expect("inserts");
    }

    fn play(session: &mut Session) {
        let play = MediaTransportCommand::new("tape-1", MediaTransportAction::Start);
        session
            .command(&ControlCommand::MediaTransport(play))
            .expect("PLAY");
    }

    fn wait_for(session: &mut Session, frames: u32, seen: impl Fn(&str) -> bool) {
        for _ in 0..frames {
            if seen(&screen(session)) {
                return;
            }
            session.run_frames(1).expect("runs");
        }
        panic!("not seen in {frames} frames: {:?}", screen(session));
    }

    /// Type through the KERNAL's ten-character keyboard buffer.
    fn type_text(session: &mut Session, text: &str) {
        for part in text.as_bytes().chunks(10) {
            for (at, &byte) in (0x0277u16..).zip(part) {
                poke(session, at, byte);
            }
            poke(
                session,
                0xC6,
                u8::try_from(part.len()).expect("at most ten"),
            );
            session.run_frames(20).expect("types");
        }
    }

    /// Whether BASIC is ready again after SAVE.
    fn saved(screen: &str) -> bool {
        screen
            .split("SAVING RT")
            .nth(1)
            .is_some_and(|after| after.contains("READY."))
    }

    /// Whether `keeps_media` says what each event really does to a save.
    fn check_what_is_kept(session: &mut Session, slot: &'static str, kind: MediaKind) {
        use emu198x_shell::{MachineCore, ResetKind};
        let system = system();
        let contents = |session: &Session| match kind {
            MediaKind::Tape => system.export_tape(session.machine()).ok(),
            _ => system
                .export_disk(session.machine(), slot)
                .ok()
                .map(|disk| disk.0),
        };
        let saved = contents(session).expect("something saved");
        let state = session.machine().snapshot().expect("snapshot");
        for event in [MediaEvent::Reset, MediaEvent::Eject, MediaEvent::Replace] {
            session.machine_mut().restore(&state).expect("restore");
            assert!(
                contents(session).as_ref() == Some(&saved),
                "a state lost it"
            );
            match event {
                MediaEvent::Reset => session.machine_mut().reset(ResetKind::Hard),
                // A deck that cannot eject keeps its tape.
                MediaEvent::Eject => drop(session.machine_mut().eject_media(slot)),
                _ => {
                    let blank = system.blank_media(slot).expect("blank");
                    insert(session, slot, kind, &blank, true);
                }
            }
            let kept = contents(session).as_ref() == Some(&saved);
            assert_eq!(system.keeps_media(slot, event), kept, "{slot} {event:?}");
        }
    }

    #[test]
    #[ignore = "FIXTURE: needs the machine's ROMs — run with --ignored"]
    fn a_blank_tape_keeps_a_program() {
        let system = system();
        let mut session = booted();
        wait_for(&mut session, 300, |text| text.contains("READY."));
        assert!(system.export_tape(session.machine()).is_err(), "no tape");
        let blank = system.blank_media("tape-1").expect("blank tape");
        insert(&mut session, "tape-1", MediaKind::Tape, &blank, true);
        assert!(system.export_tape(session.machine()).is_err(), "unrecorded");
        play(&mut session);
        type_text(&mut session, "10 PRINT\"ROUND\"+\"TRIP\"\rSAVE\"RT\"\r");
        wait_for(&mut session, 3_300, saved);
        let tap = system.export_tape(session.machine()).expect("recording");
        check_what_is_kept(&mut session, "tape-1", MediaKind::Tape);

        let mut session = booted();
        wait_for(&mut session, 300, |text| text.contains("READY."));
        insert(&mut session, "tape-1", MediaKind::Tape, &tap, false);
        play(&mut session);
        type_text(&mut session, "LOAD\r");
        wait_for(&mut session, 1_800, |text| text.contains("FOUND RT"));
        type_text(&mut session, " ");
        wait_for(&mut session, 3_000, |text| {
            text.contains("LOADING") && text.matches("READY.").count() == 2
        });
        type_text(&mut session, "RUN\r");
        wait_for(&mut session, 300, |text| text.contains("ROUNDTRIP"));
    }

    #[test]
    #[ignore = "FIXTURE: needs the machine's and the 1541's ROMs — run with --ignored"]
    fn a_blank_disk_keeps_a_program() {
        let system = system();
        let mut session = booted();
        wait_for(&mut session, 300, |text| text.contains("READY."));
        session.run_frames(100).expect("the drive starts");
        assert!(system.export_disk(session.machine(), "drive-8").is_err());
        let blank = system.blank_media("drive-8").expect("blank disk");
        insert(&mut session, "drive-8", MediaKind::Disk, &blank, true);
        type_text(&mut session, "10 PRINT\"ROUND\"+\"TRIP\"\rSAVE\"RT\",8\r");
        wait_for(&mut session, 1_500, saved);
        session.run_frames(100).expect("the drive finishes");
        let (disk, extension) = system
            .export_disk(session.machine(), "drive-8")
            .expect("disk");
        assert_eq!(extension, "d64");
        check_what_is_kept(&mut session, "drive-8", MediaKind::Disk);

        let mut session = booted();
        wait_for(&mut session, 300, |text| text.contains("READY."));
        session.run_frames(100).expect("the drive starts");
        insert(&mut session, "drive-8", MediaKind::Disk, &disk, false);
        type_text(&mut session, "LOAD\"*\",8\rRUN\r");
        wait_for(&mut session, 1_800, |text| text.contains("ROUNDTRIP"));
    }

    #[test]
    fn the_mouse_and_four_gamepads_turn_the_paddles() {
        let system = C64 {
            controllers: Controllers::Paddles,
            ..C64::default()
        }
        .ui_system();
        assert_eq!(system.aim_port(), Some(1));
        assert_eq!(system.map_aim_button(MouseButton::Left), Some("left"));
        assert_eq!(system.map_aim_button(MouseButton::Right), None);
        let first = PlayerInputMap {
            buttons: system.button_map(),
            axes: system.axis_map(),
        };
        let players: Vec<_> = std::iter::once(&first)
            .chain(system.other_players())
            .map(|player| {
                (
                    player.axes.target(HostAxis::LeftStickX),
                    player.buttons.target(HostControl::South),
                )
            })
            .collect();
        let paddle = |port, axis, button| {
            (
                Some(AxisTarget::new(port, axis)),
                Some(ButtonTarget::new(port, button)),
            )
        };
        assert_eq!(
            players,
            [
                paddle(1, "x", "left"),
                paddle(1, "y", "right"),
                paddle(2, "x", "left"),
                paddle(2, "y", "right"),
            ]
        );
        // A joystick's directions share the paddles' button lines.
        assert_eq!(first.buttons.target(HostControl::Left), None);
    }

    #[test]
    fn page_up_leaves_the_cursor_keys_alone_with_paddles() {
        for (controllers, joystick) in [
            (Controllers::Joysticks, true),
            (Controllers::Paddles, false),
        ] {
            let mut system = C64 {
                controllers,
                ..C64::default()
            }
            .ui_system();
            let mut runtime = C64RuntimeKind::blank(system.model);
            assert!(system.handle_key(&mut runtime, KeyCode::PageUp, true));
            assert_eq!(system.map_keys(KeyCode::ArrowDown).is_none(), joystick);
        }
    }
}
