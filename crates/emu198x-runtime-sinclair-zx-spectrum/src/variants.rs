//! `SpectrumMachine` impls + type aliases for each Spectrum-family variant.
//!
//! Every variant plugs into the generic `SpectrumRuntime<M>`. The
//! variant-specific query catalogue (boot banner, AY state, board
//! issue, kempston, SCLD high-res, …) is supplied here through
//! [`SpectrumMachine::variant_query_paths`] and
//! [`SpectrumMachine::resolve_variant_query`]; everything else (screen
//! text, keyboard, tape state, frame timing) is shared in
//! [`crate::queries`].

use crate::Model;
use emu198x_common_sinclair_zx_spectrum::audio::{AudioControls, SpeakerChannel};
use emu198x_common_sinclair_zx_spectrum::driver::SpectrumDriver;
use emu198x_common_sinclair_zx_spectrum::io_trace::IoEvent as SpectrumIoEvent;
use emu198x_common_sinclair_zx_spectrum::memory::MemoryBus;
use emu198x_common_sinclair_zx_spectrum::snapshot::Snapshot;
use emu198x_common_sinclair_zx_spectrum::tape::{TapeBlock, TapeSpan};
use emu198x_common_sinclair_zx_spectrum::timing::{
    SCREEN_HEIGHT, SCREEN_WIDTH, SCREEN_WIDTH_HIRES, TIMING_48K, TIMING_128K, TIMING_PENTAGON,
    TIMING_PLUS2A, TIMING_SCORPION,
};
use emu198x_common_sinclair_zx_spectrum_amstrad_class::{AmstradVariant, SpectrumAmstradClassCore};
use emu198x_common_timex_2068::{TIMING_TS2068, Timex2068, TimexBoard, TimexModel};
use emu198x_gi_ay_3_8912::Ay3_8912;
use emu198x_machine_pentagon_128::Pentagon128;
use emu198x_machine_scorpion_zs256::ScorpionZS256;
use emu198x_machine_sinclair_zx_spectrum_128k::Spectrum128K;
use emu198x_machine_sinclair_zx_spectrum_issue1::{SpectrumIssue1With16k, SpectrumIssue1With48k};
use emu198x_machine_sinclair_zx_spectrum_issue2::{SpectrumIssue2With16k, SpectrumIssue2With48k};
use emu198x_machine_sinclair_zx_spectrum_issue3::{SpectrumIssue3With16k, SpectrumIssue3With48k};
use emu198x_machine_sinclair_zx_spectrum_issue3b::{
    SpectrumIssue3BWith16k, SpectrumIssue3BWith48k,
};
use emu198x_machine_sinclair_zx_spectrum_issue4a::{
    SpectrumIssue4AWith16k, SpectrumIssue4AWith48k,
};
use emu198x_machine_sinclair_zx_spectrum_issue4b::{
    SpectrumIssue4BWith16k, SpectrumIssue4BWith48k,
};
use emu198x_machine_sinclair_zx_spectrum_issue5_6c001e6::{
    SpectrumIssue5Ula6c001e6With16k, SpectrumIssue5Ula6c001e6With48k,
};
use emu198x_machine_sinclair_zx_spectrum_issue5_6c001e7::{
    SpectrumIssue5Ula6c001e7With16k, SpectrumIssue5Ula6c001e7With48k,
};
use emu198x_machine_sinclair_zx_spectrum_issue6a::{
    SpectrumIssue6AWith16k, SpectrumIssue6AWith48k,
};
use emu198x_machine_sinclair_zx_spectrum_plus2::SpectrumPlus2;
use emu198x_machine_sinclair_zx_spectrum_plus2a::SpectrumPlus2A;
use emu198x_machine_sinclair_zx_spectrum_plus2b::SpectrumPlus2B;
use emu198x_machine_sinclair_zx_spectrum_plus3::SpectrumPlus3;
use emu198x_machine_timex_tc2048::TimexTC2048;
use emu198x_machine_timex_tc2068::TimexTC2068;
use emu198x_machine_timex_ts2068::TimexTS2068;
use emu198x_peripheral_kempston_sinclair_zx_spectrum_joystick::{KempstonButton, KempstonJoystick};
use emu198x_peripheral_kempston_sinclair_zx_spectrum_mouse::{KempstonMouse, MouseButton};
use emu198x_peripheral_sinclair_zx_spectrum_divmmc::DivMmc;
use emu198x_peripheral_sinclair_zx_spectrum_interface1::Interface1;
use emu198x_shell::{QueryError, QueryResult};
use serde_json::{Value, json};

/// Moves the Kempston mouse, plugging it in on the first event, as the
/// joystick helper does.
fn apply_mouse_motion(mouse: &mut KempstonMouse, dx: i32, dy: i32) -> bool {
    mouse.attached = true;
    mouse.move_by(dx, dy);
    true
}

/// Presses or releases a Kempston mouse button by host name, plugging the
/// mouse in on the first recognised event. Unknown names are dropped.
fn apply_mouse_button(mouse: &mut KempstonMouse, button: &str, pressed: bool) -> bool {
    let Some(button) = MouseButton::from_name(button) else {
        return false;
    };
    mouse.attached = true;
    mouse.set_button(button, pressed);
    true
}

/// Shared helper for [`SpectrumMachine::set_kempston_button`] overrides.
///
/// Translates the runtime-level button index (matching the bit position
/// on the Kempston read byte) into a [`KempstonButton`] enum value, then
/// flips the peripheral's `attached` flag and updates the bit. Returns
/// `false` for indices outside `0..=4` so callers can propagate the
/// failure signal back to the trait method's contract.
fn apply_kempston_button_index(joystick: &mut KempstonJoystick, button: u8, pressed: bool) -> bool {
    let Some(b) = KempstonButton::from_index(button) else {
        return false;
    };
    // First applied event makes the interface visible to software that
    // probes `$1F` for Kempston detection. Real hardware would have read
    // floating bus before the user touched the pad; we mirror that by
    // keeping `attached=false` until a recognised event arrives.
    joystick.attached = true;
    joystick.set_button(b, pressed);
    true
}

use crate::queries::{
    SpectrumBootStatus, boot_status_from_banners, chip_field, is_chip, screen_text_lines,
};
use crate::runtime::{SpectrumMachine, SpectrumRuntime};

/// Fixed Issue 1, 16 KiB RAM runtime.
pub type SpectrumIssue1Ram16kRuntime = SpectrumRuntime<SpectrumIssue1With16k>;

/// Fixed Issue 1, 48 KiB RAM runtime.
pub type SpectrumIssue1Ram48kRuntime = SpectrumRuntime<SpectrumIssue1With48k>;

/// Fixed Issue 2, 16 KiB RAM runtime.
pub type SpectrumIssue2Ram16kRuntime = SpectrumRuntime<SpectrumIssue2With16k>;

/// Fixed Issue 2, 48 KiB RAM runtime.
pub type SpectrumIssue2Ram48kRuntime = SpectrumRuntime<SpectrumIssue2With48k>;

/// Fixed Issue 3, 16 KiB RAM runtime.
pub type SpectrumIssue3Ram16kRuntime = SpectrumRuntime<SpectrumIssue3With16k>;

/// Fixed Issue 3, 48 KiB RAM runtime.
pub type SpectrumIssue3Ram48kRuntime = SpectrumRuntime<SpectrumIssue3With48k>;

/// Fixed Issue 3B, 16 KiB RAM runtime.
pub type SpectrumIssue3BRam16kRuntime = SpectrumRuntime<SpectrumIssue3BWith16k>;

/// Fixed Issue 3B, 48 KiB RAM runtime.
pub type SpectrumIssue3BRam48kRuntime = SpectrumRuntime<SpectrumIssue3BWith48k>;

/// Fixed Issue 4A, 16 KiB RAM runtime.
pub type SpectrumIssue4ARam16kRuntime = SpectrumRuntime<SpectrumIssue4AWith16k>;

/// Fixed Issue 4A, 48 KiB RAM runtime.
pub type SpectrumIssue4ARam48kRuntime = SpectrumRuntime<SpectrumIssue4AWith48k>;

/// Fixed Issue 4B, 16 KiB RAM runtime.
pub type SpectrumIssue4BRam16kRuntime = SpectrumRuntime<SpectrumIssue4BWith16k>;

/// Fixed Issue 4B, 48 KiB RAM runtime.
pub type SpectrumIssue4BRam48kRuntime = SpectrumRuntime<SpectrumIssue4BWith48k>;

/// Fixed Issue 5 / 6C001E-6, 16 KiB RAM runtime.
pub type SpectrumIssue5Ula6c001e6Ram16kRuntime = SpectrumRuntime<SpectrumIssue5Ula6c001e6With16k>;

/// Fixed Issue 5 / 6C001E-6, 48 KiB RAM runtime.
pub type SpectrumIssue5Ula6c001e6Ram48kRuntime = SpectrumRuntime<SpectrumIssue5Ula6c001e6With48k>;

/// Fixed Issue 5 / 6C001E-7, 16 KiB RAM runtime.
pub type SpectrumIssue5Ula6c001e7Ram16kRuntime = SpectrumRuntime<SpectrumIssue5Ula6c001e7With16k>;

/// Fixed Issue 5 / 6C001E-7, 48 KiB RAM runtime.
pub type SpectrumIssue5Ula6c001e7Ram48kRuntime = SpectrumRuntime<SpectrumIssue5Ula6c001e7With48k>;

/// Fixed Issue 6A / Ferranti, 16 KiB RAM runtime.
pub type SpectrumIssue6ARam16kRuntime = SpectrumRuntime<SpectrumIssue6AWith16k>;

/// Fixed Issue 6A / Ferranti, 48 KiB RAM runtime.
pub type SpectrumIssue6ARam48kRuntime = SpectrumRuntime<SpectrumIssue6AWith48k>;

/// ZX Spectrum 128K / +2 runtime.
pub type Spectrum128kRuntime = SpectrumRuntime<Spectrum128K>;

/// Sinclair-branded Amstrad-built grey +2 runtime.
pub type SpectrumPlus2Runtime = SpectrumRuntime<SpectrumPlus2>;

/// ZX Spectrum +2A runtime.
pub type SpectrumPlus2ARuntime = SpectrumRuntime<SpectrumPlus2A>;

/// ZX Spectrum +2B runtime.
pub type SpectrumPlus2BRuntime = SpectrumRuntime<SpectrumPlus2B>;

/// ZX Spectrum +3 runtime.
pub type SpectrumPlus3Runtime = SpectrumRuntime<SpectrumPlus3>;

/// Pentagon 128 runtime.
pub type Pentagon128Runtime = SpectrumRuntime<Pentagon128>;

/// Scorpion ZS-256 runtime.
pub type ScorpionZS256Runtime = SpectrumRuntime<ScorpionZS256>;

/// Timex TC2048 runtime.
pub type TimexTC2048Runtime = SpectrumRuntime<TimexTC2048>;

/// Timex TC2068 / TS2068 runtime.
pub type TimexTS2068Runtime = SpectrumRuntime<TimexTS2068>;
/// Fixed PAL Timex board runtime.
pub type TimexTC2068Runtime = SpectrumRuntime<TimexTC2068>;

// ─────────────────────────────────────────────────────────────────────
// Boot-banner constants
//
// Each variant supplies the screen-text banners its boot ROM paints.
// Where we can't confirm the banner from a real ROM we mark it TODO
// and fall back to "boot.detected = false". The 48K ROM is the only
// one whose banner strings have been verified against a booted
// machine in this fresh-start workspace.
// ─────────────────────────────────────────────────────────────────────

/// Banners painted by the 48K ROM ("(C) 1982 Sinclair Research Ltd").
const SPECTRUM_48K_BANNERS: &[&str] = &[
    "(C) 1982 Sinclair Research Ltd",
    "© 1982 Sinclair Research Ltd",
    "1982 Sinclair Research Ltd",
];

// Confirmed 2026-05-01 by booting `~/.emu198x/roms/sinclair-zx-spectrum-128k/
// 128-{0,1}.rom` for 200 frames: row 23 reads
// `"© 1986 Sinclair Research Ltd"`. Reachable now because
// `glyph_byte` on `Spectrum128K` reads the standard table directly
// from ROM 1 (48 BASIC) regardless of paging — see
// `impl SpectrumMachine for Spectrum128K`.
//
// The grey +2 (Amstrad relabel of the 128K — `plus2-{0,1}.rom`)
// boots to the same Spectrum128K runtime but shows
// `"©1986, ©1982 Amstrad Consumer Electronics plc"` instead. Its
// rendering splits across rows 22-23, so the substring
// "Amstrad Consumer Electronics plc" is the most reliable single
// match. Both banners are accepted here so the same runtime
// detects "we're at the 128K menu" regardless of which ROM image
// is loaded.
const SPECTRUM_128K_BANNERS: &[&str] = &[
    "© 1986 Sinclair Research Ltd",
    "(C) 1986 Sinclair Research Ltd",
    // The Amstrad-built grey +2 ROMs occasionally end up in 128K
    // firmware paths; their banner wraps mid-phrase across rows 22-23
    // so we match on the row-22 substring rather than the full string.
    "Amstrad Consumer",
];

// The grey +2 boots to "©1986, ©1982 Amstrad Consumer" on row 22 and
// "Electronics plc" on row 23 — the banner wraps mid-phrase. The
// banner-substring matcher works line-by-line, so the substring has to
// fit within a single rendered row. "Amstrad Consumer" is distinctive
// enough to match the +2 splash without false positives elsewhere.
const SPECTRUM_PLUS2_BANNERS: &[&str] = &["Amstrad Consumer"];

// Confirmed 2026-05-01 by booting `~/.emu198x/roms/amstrad-zx-spectrum-plus3/
// plus3-{0,1,2,3}.rom` for 250 frames against each of Plus2A, Plus2B,
// and Plus3 models: row 22 reads `"©1982, 1986, 1987 Amstrad Plc."`
// across all three. Row 23 differs by model (+2A/+2B = "Drive M:
// available.", +3 = "Drives A:, B: and M: available.") but the
// row-22 banner is the same. Reachable now because `glyph_byte` on
// `SpectrumIssue3With48k` reads the standard table from ROM 3 (the 48 BASIC
// sub-ROM in the +3 layout) — see `impl SpectrumMachine for
// SpectrumIssue3With48k`.
const SPECTRUM_PLUS_BANNERS: &[&str] = &[
    "©1982, 1986, 1987 Amstrad Plc.",
    "(C)1982, 1986, 1987 Amstrad Plc.",
];

// Confirmed 2026-05-01 by booting `~/.emu198x/roms/pentagon-128/
// pentagon-{0,1}.rom` for 200 frames: row 23 reads
// `"© 1993 Sinclair Research Ltd"` — the Pentagon's revised banner
// dating the Russian-market reissue. Reachable via the same
// paging-aware `glyph_byte` override that 128K uses (Pentagon's
// ROM 1 carries the 48 BASIC glyph table).
const PENTAGON_128_BANNERS: &[&str] = &[
    "© 1993 Sinclair Research Ltd",
    "(C) 1993 Sinclair Research Ltd",
];

// The Scorpion ROMs boot through the Service monitor and TR-DOS back to
// ROM 0, which draws its boot menu above a "1992-94 Scorpion ZS 256" line
// (`emu198x-machine-scorpion-zs256/tests/boot_test.rs`).
const SCORPION_ZS256_BANNERS: &[&str] = &["Scorpion ZS 256"];

// Confirmed 2026-05-01 by booting `~/.emu198x/roms/timex-tc2048/tc2048.rom`
// for 200 frames and inspecting `screen.text.lines`: row 23 reads
// `"© 1982 Sinclair Research Ltd"` — same banner as the 48K because the
// TC2048 ships an enhanced 48K-compatible ROM (Timex of Portugal sold
// it as the Timex Computer 2048 for the European market). The decoder
// works directly on TC2048 because the ROM is a single 16K image — no
// paging, glyph table at $3D00 just like the 48K.
const TIMEX_TC2048_BANNERS: &[&str] = &[
    "(C) 1982 Sinclair Research Ltd",
    "© 1982 Sinclair Research Ltd",
    "1982 Sinclair Research Ltd",
];

// BLOCKED 2026-05-01 (refined 2026-05-01 by `probe_ts2068_screen_ram`):
// the TS2068 boot screen lives in **Timex 64-column high-resolution
// mode**, not the standard 32-column Sinclair layout. The probe shows
//   * standard pixel area $4000-$57FF: 3072/6144 nonzero (~50%)
//   * secondary pixel area $6000-$77FF: 3072/6144 nonzero (~50%)
//   * sample row 23: `39 00 39 00 39 00 39 00 …`
// The alternating `$39 $00` pattern is the SCLD (Timex hi-res
// controller) interleaving the two bitmap planes — even-indexed
// bytes from $4000-$57FF, odd-indexed from $6000-$77FF — to compose
// a 512×192 monochrome image. Our screen-text decoder reads only the
// 32-column standard layout, so it sees the even-indexed half of an
// interleaved hi-res bitmap and renders alternating `?` cells.
//
// Banner detection here can't use the standard $3D00 glyph table at
// all — there are no character cells to decode. The next contributor
// could either (a) add a Timex-mode-aware screen-text decoder that
// reconstructs the 512-pixel-wide bitmap and OCRs it, or (b) detect
// the boot via PC range / I/O register state (port $FF, the SCLD
// mode register) rather than a screen scan.
const TIMEX_TS2068_BANNERS: &[&str] = &[];

const COMMON_BOOT_PATHS: &[&str] = &["boot.detected", "boot.reason", "boot.row"];

/// AY-3-8912 query paths shared by every variant that owns an AY chip
/// (128K, +2A/+2B/+3, Pentagon, Scorpion, TS2068). The 48K and TC2048
/// have no AY and never expose these. Single source for both
/// advertisement (`ay_query_paths`) and resolution ([`resolve_ay_path`]).
/// Folded in from the old bespoke `query_ay` MCP tool (#456): the raw
/// register file plus the decoded tone / noise / amplitude / envelope
/// fields, grouped under the `ay` object and exposed as leaves.
pub(crate) const AY_QUERY_PATHS: &[&str] = &[
    "ay",
    "ay.selected_register",
    "ay.registers",
    "ay.tone_period_a",
    "ay.tone_period_b",
    "ay.tone_period_c",
    "ay.noise_period",
    "ay.mixer",
    "ay.amplitude_a",
    "ay.amplitude_b",
    "ay.amplitude_c",
    "ay.envelope_period",
    "ay.envelope_shape",
];

const SPECTRUM_48K_QUERY_PATHS: &[&str] = &[
    "boot.detected",
    "boot.reason",
    "boot.row",
    "machine.issue",
    "machine.physical_id",
    "machine.ula_part",
    "machine.memory_controller",
];

// 16K shares the 48K ROM image (same banner) and ships in the same
// Issue 2 / Issue 3 boards, so it exposes exactly the same query
// surface. Kept as its own constant rather than aliased so any future
// 16K-only path lands in one obvious place.
const SPECTRUM_128K_QUERY_PATHS: &[&str] = &["boot.detected", "boot.reason", "boot.row"];

// +2 shares the 128K's chip set and so exposes the same query surface.
// Distinct constant so any future +2-only path lands in one place.
const SPECTRUM_PLUS2_QUERY_PATHS: &[&str] = &["boot.detected", "boot.reason", "boot.row"];

const SPECTRUM_PLUS_QUERY_PATHS: &[&str] = &[
    "boot.detected",
    "boot.reason",
    "boot.row",
    "plus.disk_slot_supported",
];

const PENTAGON_128_QUERY_PATHS: &[&str] =
    &["boot.detected", "boot.reason", "boot.row", "kempston.state"];

const SCORPION_ZS256_QUERY_PATHS: &[&str] =
    &["boot.detected", "boot.reason", "boot.row", "kempston.state"];

const TIMEX_TC2048_QUERY_PATHS: &[&str] =
    &["boot.detected", "boot.reason", "boot.row", "kempston.state"];

const TIMEX_TS2068_QUERY_PATHS: &[&str] = &[
    "boot.detected",
    "boot.reason",
    "boot.row",
    "kempston.state",
    "timex.model",
];

fn boot_status_query<M: SpectrumMachine>(machine: &M, banners: &[&str]) -> SpectrumBootStatus {
    if banners.is_empty() {
        return SpectrumBootStatus::not_detected();
    }
    let lines = screen_text_lines(machine);
    boot_status_from_banners(&lines, banners)
}

fn resolve_boot_path<M: SpectrumMachine>(
    machine: &M,
    banners: &[&str],
    path: &str,
) -> Result<Option<QueryResult>, QueryError> {
    let value = match path {
        "boot.detected" => json!(boot_status_query(machine, banners).detected),
        "boot.reason" => json!(boot_status_query(machine, banners).reason),
        "boot.row" => json!(boot_status_query(machine, banners).row),
        _ => return Ok(None),
    };
    Ok(Some(QueryResult {
        path: path.to_owned(),
        value,
    }))
}

/// Decoded AY-3-8912 snapshot: the raw register file plus the periods,
/// amplitudes, and envelope fields the old `query_ay` MCP tool reported.
/// Backs both the grouped `ay` object and every `ay.*` leaf.
fn ay_snapshot(ay: &Ay3_8912) -> Value {
    let raw = ay.registers();
    let tone_period_a = u16::from(raw[0]) | (u16::from(raw[1] & 0x0F) << 8);
    let tone_period_b = u16::from(raw[2]) | (u16::from(raw[3] & 0x0F) << 8);
    let tone_period_c = u16::from(raw[4]) | (u16::from(raw[5] & 0x0F) << 8);
    let envelope_period = u16::from(raw[11]) | (u16::from(raw[12]) << 8);
    json!({
        "selected_register": ay.selected_register(),
        "registers": raw,
        "tone_period_a": tone_period_a,
        "tone_period_b": tone_period_b,
        "tone_period_c": tone_period_c,
        "noise_period": raw[6] & 0x1F,
        "mixer": raw[7],
        "amplitude_a": raw[8] & 0x1F,
        "amplitude_b": raw[9] & 0x1F,
        "amplitude_c": raw[10] & 0x1F,
        "envelope_period": envelope_period,
        "envelope_shape": raw[13] & 0x0F,
    })
}

/// Resolve `ay` / `ay.*` paths against an AY-3-8912 chip — the grouped
/// object or one decoded leaf. Used by every variant that owns an AY
/// (128K, +2A/+2B/+3, Pentagon, Scorpion, TS2068). Returns `Ok(None)`
/// for any path outside the `ay` namespace so callers can chain into
/// other variant-specific resolvers.
fn resolve_ay_path(ay: &Ay3_8912, path: &str) -> Result<Option<QueryResult>, QueryError> {
    if !is_chip(path, "ay") {
        return Ok(None);
    }
    Ok(chip_field(path, "ay", ay_snapshot(ay)))
}

/// The 48K's machine interface, for every board that runs the 48K's ROM and
/// memory map: the Issue 3 `SpectrumIssue3With48k`, and the Issue 1 and Issue 2 boards,
/// which differ only in their ULA and its wiring.
macro_rules! impl_48k_board_machine {
    ($machine:ty, $fixed:expr) => {
        impl SpectrumMachine for $machine {
            const FIXED_MODEL: Option<Model> = $fixed;

            /// The ULA family is the part of the saved state that names the
            /// board: 5C on the Issue 1 and 2, 6C on the Issue 3.
            fn accepts_restored(&self, restored: &Self) -> bool {
                self.has_valid_hardware() && restored.has_valid_hardware()
            }

            const FRAME_WIDTH: u32 = SCREEN_WIDTH as u32;
            const FRAME_HEIGHT: u32 = SCREEN_HEIGHT as u32;

            fn frame_halfcycles(&self) -> u32 {
                TIMING_48K.halfcycles_per_frame
            }
            fn run_frame(&mut self) {
                <$machine>::run_frame(self);
            }
            fn framebuffer(&self) -> &[u8] {
                <$machine>::framebuffer(self)
            }
            fn audio_frame(&self) -> &[f32] {
                <$machine>::audio_frame(self)
            }
            fn audio_controls(&self) -> AudioControls {
                <$machine>::audio_controls(self)
            }
            fn set_audio_controls(&mut self, controls: AudioControls) {
                <$machine>::set_audio_controls(self, controls);
            }
            fn set_audio_channel_enabled(&mut self, channel: SpeakerChannel, enabled: bool) {
                <$machine>::set_audio_channel_enabled(self, channel, enabled);
            }
            fn set_audio_channel_gain(&mut self, channel: SpeakerChannel, gain: f32) {
                <$machine>::set_audio_channel_gain(self, channel, gain);
            }
            fn set_keyboard_rows(&mut self, rows: &[u8; 8]) {
                *self.keyboard_mut().rows_mut() = *rows;
            }
            fn set_kempston_button(&mut self, button: u8, pressed: bool) -> bool {
                apply_kempston_button_index(self.kempston_mut(), button, pressed)
            }
            fn move_kempston_mouse(&mut self, dx: i32, dy: i32) -> bool {
                apply_mouse_motion(self.kempston_mouse_mut(), dx, dy)
            }
            fn set_kempston_mouse_button(&mut self, button: &str, pressed: bool) -> bool {
                apply_mouse_button(self.kempston_mouse_mut(), button, pressed)
            }
            fn attach_multiface(&mut self, rom: &[u8]) -> Result<(), String> {
                <$machine>::attach_multiface(self, rom).map_err(|err| err.to_string())
            }
            fn press_nmi_button(&mut self) -> bool {
                <$machine>::press_nmi_button(self)
            }
            fn attach_interface1(&mut self, rom: &[u8]) -> Result<(), String> {
                <$machine>::attach_interface1(self, rom).map_err(|err| err.to_string())
            }
            fn interface1(&self) -> Option<&Interface1> {
                Some(&self.interface1)
            }
            fn interface1_mut(&mut self) -> Option<&mut Interface1> {
                Some(&mut self.interface1)
            }
            fn attach_divmmc(&mut self, eeprom: &[u8]) -> Result<(), String> {
                <$machine>::attach_divmmc(self, eeprom).map_err(|err| err.to_string())
            }
            fn divmmc(&self) -> Option<&DivMmc> {
                Some(&self.divmmc)
            }
            fn divmmc_mut(&mut self) -> Option<&mut DivMmc> {
                Some(&mut self.divmmc)
            }
            fn load_tape_blocks(&mut self, blocks: Vec<TapeBlock>) {
                <$machine>::load_tape_blocks(self, blocks);
            }
            fn load_tape_stream(&mut self, stream: Vec<TapeSpan>) {
                <$machine>::load_tape_stream(self, stream);
            }
            fn tape_play(&mut self) {
                self.play_tape();
            }
            fn tape_stop(&mut self) {
                self.stop_tape();
            }
            fn tape_rewind(&mut self) {
                self.rewind_tape();
            }
            fn tape_seek_block(
                &mut self,
                direction: emu198x_common_sinclair_zx_spectrum::BlockSeek,
            ) -> bool {
                self.seek_tape_block(direction)
            }
            fn recorded_tape_blocks(&self) -> Vec<TapeBlock> {
                <$machine>::recorded_tape_blocks(self)
            }
            fn clear_tape_recording(&mut self) {
                <$machine>::clear_tape_recording(self);
            }
            fn reset_machine(&mut self) {
                self.reset();
            }
            fn after_restore(&mut self) {
                self.restore_volatile_refs();
            }

            fn read_byte(&self, addr: u16) -> u8 {
                <Self as MemoryBus>::read(self, addr)
            }
            fn write_byte(&mut self, addr: u16, value: u8) {
                <Self as MemoryBus>::write(self, addr, value);
            }
            fn apply_snapshot(&mut self, snap: &Snapshot) {
                <$machine>::apply_snapshot(self, snap);
            }
            fn keyboard_rows(&self) -> &[u8; 8] {
                <$machine>::keyboard(self).rows()
            }
            fn tape_is_loaded(&self) -> bool {
                <$machine>::tape_is_loaded(self)
            }
            fn tape_is_playing(&self) -> bool {
                <$machine>::tape_is_playing(self)
            }

            fn tape_player(&self) -> &emu198x_tape_playback::TapePlayer {
                <$machine>::tape(self)
            }
            fn half_cycle_in_frame(&self) -> u32 {
                <$machine>::hc(self)
            }
            fn tstate_in_frame(&self) -> u32 {
                <$machine>::tstate_in_frame(self)
            }

            fn variant_query_paths() -> &'static [&'static str] {
                SPECTRUM_48K_QUERY_PATHS
            }

            fn resolve_variant_query(&self, path: &str) -> Result<Option<QueryResult>, QueryError> {
                if COMMON_BOOT_PATHS.contains(&path) {
                    return resolve_boot_path(self, SPECTRUM_48K_BANNERS, path);
                }
                let value = match path {
                    "machine.issue" => {
                        json!(self.physical_board().issue())
                    }
                    "machine.physical_id" => json!(self.physical_machine_id()),
                    "machine.ula_part" => json!(self.physical_board().ula_part()),
                    "machine.memory_controller" => json!(if self.physical_board().has_zx8401() {
                        "Mullard ZX8401"
                    } else {
                        "discrete TTL"
                    }),
                    _ => return Ok(None),
                };
                Ok(Some(QueryResult {
                    path: path.to_owned(),
                    value,
                }))
            }

            fn start_memory_write_watch(
                &mut self,
                addr: u16,
                len: u16,
            ) -> Result<(), &'static str> {
                <$machine>::start_memory_write_watch(self, addr, len);
                Ok(())
            }
            fn stop_memory_write_watch(&mut self) {
                <$machine>::stop_memory_write_watch(self);
            }
            fn memory_write_watch_records(
                &self,
            ) -> Option<&[emu198x_common_sinclair_zx_spectrum::MemoryWriteRecord]> {
                <$machine>::memory_write_watch_records(self)
            }
            fn memory_write_watch_range(&self) -> Option<(u16, u16)> {
                <$machine>::memory_write_watch_range(self)
            }
            fn clear_memory_write_watch_records(&mut self) {
                <$machine>::clear_memory_write_watch_records(self);
            }
            fn capture_cycle_counts(
                &mut self,
                ticks: u32,
                observer: Option<&mut dyn emu198x_shell::cycle_profile::CycleObserver>,
            ) -> Result<emu198x_shell::cycle_profile::CycleCounts, emu198x_shell::MachineError>
            {
                crate::profiling::capture(self, ticks, observer)
            }
            fn z80_registers(&self) -> &emu198x_zilog_z80::Registers {
                &self.z80().regs
            }
            fn z80_instruction_pc(&self) -> Option<u16> {
                self.z80().observed_instruction_pc()
            }
            fn z80_halted(&self) -> bool {
                self.z80().halt
            }
            fn z80_instruction_complete(&self) -> bool {
                self.z80().instruction_complete()
            }

            fn z80_instructions_retired(&self) -> u64 {
                self.z80().instructions_retired()
            }
            fn port_read(&mut self, port: u16) -> u8 {
                self.port_read(port)
            }
            fn port_write(&mut self, port: u16, value: u8) {
                self.port_write(port, value);
            }
            fn supports_io_trace(&self) -> bool {
                true
            }
            fn start_io_trace(&mut self) {
                <$machine>::start_io_trace(self);
            }
            fn take_io_trace(&mut self) -> Vec<SpectrumIoEvent> {
                <$machine>::take_io_trace(self)
            }
        }
    };
}

impl_48k_board_machine!(SpectrumIssue1With16k, Some(Model::SpectrumIssue1Ram16kPal));
impl_48k_board_machine!(SpectrumIssue1With48k, Some(Model::SpectrumIssue1Ram48kPal));
impl_48k_board_machine!(SpectrumIssue2With16k, Some(Model::SpectrumIssue2Ram16kPal));
impl_48k_board_machine!(SpectrumIssue2With48k, Some(Model::SpectrumIssue2Ram48kPal));
impl_48k_board_machine!(SpectrumIssue3With16k, Some(Model::SpectrumIssue3Ram16kPal));
impl_48k_board_machine!(SpectrumIssue3With48k, Some(Model::SpectrumIssue3Ram48kPal));
impl_48k_board_machine!(
    SpectrumIssue3BWith16k,
    Some(Model::SpectrumIssue3BRam16kPal)
);
impl_48k_board_machine!(
    SpectrumIssue3BWith48k,
    Some(Model::SpectrumIssue3BRam48kPal)
);
impl_48k_board_machine!(
    SpectrumIssue4AWith16k,
    Some(Model::SpectrumIssue4ARam16kPal)
);
impl_48k_board_machine!(
    SpectrumIssue4AWith48k,
    Some(Model::SpectrumIssue4ARam48kPal)
);
impl_48k_board_machine!(
    SpectrumIssue4BWith16k,
    Some(Model::SpectrumIssue4BRam16kPal)
);
impl_48k_board_machine!(
    SpectrumIssue4BWith48k,
    Some(Model::SpectrumIssue4BRam48kPal)
);
impl_48k_board_machine!(
    SpectrumIssue5Ula6c001e6With16k,
    Some(Model::SpectrumIssue5Ula6c001e6Ram16kPal)
);
impl_48k_board_machine!(
    SpectrumIssue5Ula6c001e6With48k,
    Some(Model::SpectrumIssue5Ula6c001e6Ram48kPal)
);
impl_48k_board_machine!(
    SpectrumIssue5Ula6c001e7With16k,
    Some(Model::SpectrumIssue5Ula6c001e7Ram16kPal)
);
impl_48k_board_machine!(
    SpectrumIssue5Ula6c001e7With48k,
    Some(Model::SpectrumIssue5Ula6c001e7Ram48kPal)
);
impl_48k_board_machine!(
    SpectrumIssue6AWith16k,
    Some(Model::SpectrumIssue6ARam16kPal)
);
impl_48k_board_machine!(
    SpectrumIssue6AWith48k,
    Some(Model::SpectrumIssue6ARam48kPal)
);

impl SpectrumMachine for Spectrum128K {
    fn capture_cycle_counts(
        &mut self,
        ticks: u32,
        observer: Option<&mut dyn emu198x_shell::cycle_profile::CycleObserver>,
    ) -> Result<emu198x_shell::cycle_profile::CycleCounts, emu198x_shell::MachineError> {
        crate::profiling::capture(self, ticks, observer)
    }
    const FRAME_WIDTH: u32 = SCREEN_WIDTH as u32;
    const FRAME_HEIGHT: u32 = SCREEN_HEIGHT as u32;

    fn frame_halfcycles(&self) -> u32 {
        TIMING_128K.halfcycles_per_frame
    }
    fn run_frame(&mut self) {
        Spectrum128K::run_frame(self);
    }
    fn framebuffer(&self) -> &[u8] {
        &self.framebuffer
    }
    fn audio_frame(&self) -> &[f32] {
        &self.audio_frame
    }
    fn audio_controls(&self) -> AudioControls {
        Spectrum128K::audio_controls(self)
    }
    fn set_audio_controls(&mut self, controls: AudioControls) {
        Spectrum128K::set_audio_controls(self, controls);
    }
    fn set_audio_channel_enabled(&mut self, channel: SpeakerChannel, enabled: bool) {
        Spectrum128K::set_audio_channel_enabled(self, channel, enabled);
    }
    fn set_audio_channel_gain(&mut self, channel: SpeakerChannel, gain: f32) {
        Spectrum128K::set_audio_channel_gain(self, channel, gain);
    }
    fn set_keyboard_rows(&mut self, rows: &[u8; 8]) {
        self.keyboard = *rows;
    }
    fn set_kempston_button(&mut self, button: u8, pressed: bool) -> bool {
        apply_kempston_button_index(self.kempston_mut(), button, pressed)
    }
    fn move_kempston_mouse(&mut self, dx: i32, dy: i32) -> bool {
        apply_mouse_motion(self.kempston_mouse_mut(), dx, dy)
    }
    fn set_kempston_mouse_button(&mut self, button: &str, pressed: bool) -> bool {
        apply_mouse_button(self.kempston_mouse_mut(), button, pressed)
    }
    fn attach_multiface(&mut self, rom: &[u8]) -> Result<(), String> {
        Spectrum128K::attach_multiface(self, rom).map_err(|err| err.to_string())
    }
    fn press_nmi_button(&mut self) -> bool {
        Spectrum128K::press_nmi_button(self)
    }
    fn attach_interface1(&mut self, rom: &[u8]) -> Result<(), String> {
        Spectrum128K::attach_interface1(self, rom).map_err(|err| err.to_string())
    }
    fn interface1(&self) -> Option<&Interface1> {
        Some(&self.interface1)
    }
    fn interface1_mut(&mut self) -> Option<&mut Interface1> {
        Some(&mut self.interface1)
    }
    fn attach_divmmc(&mut self, eeprom: &[u8]) -> Result<(), String> {
        Spectrum128K::attach_divmmc(self, eeprom).map_err(|err| err.to_string())
    }
    fn divmmc(&self) -> Option<&DivMmc> {
        Some(&self.divmmc)
    }
    fn divmmc_mut(&mut self) -> Option<&mut DivMmc> {
        Some(&mut self.divmmc)
    }
    fn load_tape_blocks(&mut self, blocks: Vec<TapeBlock>) {
        Spectrum128K::load_tape_blocks(self, blocks);
    }
    fn load_tape_stream(&mut self, stream: Vec<TapeSpan>) {
        Spectrum128K::load_tape_stream(self, stream);
    }
    fn tape_play(&mut self) {
        Spectrum128K::tape_play(self);
    }
    fn tape_stop(&mut self) {
        Spectrum128K::tape_stop(self);
    }
    fn tape_rewind(&mut self) {
        Spectrum128K::tape_rewind(self);
    }
    fn tape_seek_block(
        &mut self,
        direction: emu198x_common_sinclair_zx_spectrum::BlockSeek,
    ) -> bool {
        Spectrum128K::tape_seek_block(self, direction)
    }
    fn recorded_tape_blocks(&self) -> Vec<TapeBlock> {
        Spectrum128K::recorded_tape_blocks(self)
    }
    fn clear_tape_recording(&mut self) {
        Spectrum128K::clear_tape_recording(self);
    }
    fn reset_machine(&mut self) {
        Spectrum128K::reset(self);
    }
    fn after_restore(&mut self) {
        self.restore_volatile_refs();
    }

    fn apply_snapshot(&mut self, snap: &Snapshot) {
        Spectrum128K::apply_snapshot(self, snap);
    }

    fn read_byte(&self, addr: u16) -> u8 {
        self.memory.read(addr)
    }
    fn write_byte(&mut self, addr: u16, value: u8) {
        self.memory.write(addr, value);
    }
    /// 128K keeps the standard glyph table in ROM 1 (48 BASIC). After
    /// boot ROM 0 (the 128 BASIC editor) is mapped at $0000-$3FFF, so
    /// the default `read_byte($3D00 + offset)` would hit the editor.
    /// Read ROM 1 directly via the paging-aware accessor.
    fn glyph_byte(&self, offset: u16) -> u8 {
        self.memory.read_rom_byte(1, 0x3D00u16.wrapping_add(offset))
    }
    fn keyboard_rows(&self) -> &[u8; 8] {
        &self.keyboard
    }
    fn tape_is_loaded(&self) -> bool {
        self.tape.has_tape()
    }
    fn tape_is_playing(&self) -> bool {
        self.tape.is_playing()
    }

    fn tape_player(&self) -> &emu198x_tape_playback::TapePlayer {
        &self.tape
    }
    fn half_cycle_in_frame(&self) -> u32 {
        <Self as SpectrumDriver>::hc(self)
    }
    fn tstate_in_frame(&self) -> u32 {
        <Self as SpectrumDriver>::hc(self) / TIMING_128K.cpu_divisor
    }

    fn variant_query_paths() -> &'static [&'static str] {
        SPECTRUM_128K_QUERY_PATHS
    }

    fn ay_query_paths() -> &'static [&'static str] {
        AY_QUERY_PATHS
    }

    fn resolve_variant_query(&self, path: &str) -> Result<Option<QueryResult>, QueryError> {
        if COMMON_BOOT_PATHS.contains(&path) {
            return resolve_boot_path(self, SPECTRUM_128K_BANNERS, path);
        }
        if is_chip(path, "ay") {
            return resolve_ay_path(&self.ay, path);
        }
        Ok(None)
    }

    fn start_memory_write_watch(&mut self, addr: u16, len: u16) -> Result<(), &'static str> {
        Spectrum128K::start_memory_write_watch(self, addr, len);
        Ok(())
    }
    fn stop_memory_write_watch(&mut self) {
        Spectrum128K::stop_memory_write_watch(self);
    }
    fn memory_write_watch_records(
        &self,
    ) -> Option<&[emu198x_common_sinclair_zx_spectrum::MemoryWriteRecord]> {
        Spectrum128K::memory_write_watch_records(self)
    }
    fn memory_write_watch_range(&self) -> Option<(u16, u16)> {
        Spectrum128K::memory_write_watch_range(self)
    }
    fn clear_memory_write_watch_records(&mut self) {
        Spectrum128K::clear_memory_write_watch_records(self);
    }
    fn z80_registers(&self) -> &emu198x_zilog_z80::Registers {
        &self.z80.regs
    }
    fn z80_instruction_pc(&self) -> Option<u16> {
        self.z80.observed_instruction_pc()
    }
    fn z80_halted(&self) -> bool {
        self.z80.halt
    }
    fn z80_instruction_complete(&self) -> bool {
        self.z80.instruction_complete()
    }

    fn z80_instructions_retired(&self) -> u64 {
        self.z80.instructions_retired()
    }
    fn port_read(&mut self, port: u16) -> u8 {
        self.port_read(port)
    }
    fn port_write(&mut self, port: u16, value: u8) {
        self.port_write(port, value);
    }
    fn supports_io_trace(&self) -> bool {
        true
    }
    fn start_io_trace(&mut self) {
        Spectrum128K::start_io_trace(self);
    }
    fn take_io_trace(&mut self) -> Vec<SpectrumIoEvent> {
        Spectrum128K::take_io_trace(self)
    }
    fn start_ay_write_watch(&mut self) -> Result<(), &'static str> {
        Spectrum128K::start_ay_write_watch(self);
        Ok(())
    }
    fn stop_ay_write_watch(&mut self) {
        Spectrum128K::stop_ay_write_watch(self);
    }
    fn ay_write_watch_records(
        &self,
    ) -> Option<&[emu198x_common_sinclair_zx_spectrum::AyWriteRecord]> {
        Spectrum128K::ay_write_watch_records(self)
    }
    fn clear_ay_write_watch_records(&mut self) {
        Spectrum128K::clear_ay_write_watch_records(self);
    }
}

impl SpectrumMachine for SpectrumPlus2 {
    fn capture_cycle_counts(
        &mut self,
        ticks: u32,
        observer: Option<&mut dyn emu198x_shell::cycle_profile::CycleObserver>,
    ) -> Result<emu198x_shell::cycle_profile::CycleCounts, emu198x_shell::MachineError> {
        crate::profiling::capture(self, ticks, observer)
    }
    const FRAME_WIDTH: u32 = SCREEN_WIDTH as u32;
    const FRAME_HEIGHT: u32 = SCREEN_HEIGHT as u32;

    fn frame_halfcycles(&self) -> u32 {
        TIMING_128K.halfcycles_per_frame
    }
    fn run_frame(&mut self) {
        SpectrumPlus2::run_frame(self);
    }
    fn framebuffer(&self) -> &[u8] {
        &self.framebuffer
    }
    fn audio_frame(&self) -> &[f32] {
        &self.audio_frame
    }
    fn audio_controls(&self) -> AudioControls {
        SpectrumPlus2::audio_controls(self)
    }
    fn set_audio_controls(&mut self, controls: AudioControls) {
        SpectrumPlus2::set_audio_controls(self, controls);
    }
    fn set_audio_channel_enabled(&mut self, channel: SpeakerChannel, enabled: bool) {
        SpectrumPlus2::set_audio_channel_enabled(self, channel, enabled);
    }
    fn set_audio_channel_gain(&mut self, channel: SpeakerChannel, gain: f32) {
        SpectrumPlus2::set_audio_channel_gain(self, channel, gain);
    }
    fn set_keyboard_rows(&mut self, rows: &[u8; 8]) {
        self.keyboard = *rows;
    }
    fn set_kempston_button(&mut self, button: u8, pressed: bool) -> bool {
        apply_kempston_button_index(self.kempston_mut(), button, pressed)
    }
    fn move_kempston_mouse(&mut self, dx: i32, dy: i32) -> bool {
        apply_mouse_motion(self.kempston_mouse_mut(), dx, dy)
    }
    fn set_kempston_mouse_button(&mut self, button: &str, pressed: bool) -> bool {
        apply_mouse_button(self.kempston_mouse_mut(), button, pressed)
    }
    fn attach_multiface(&mut self, rom: &[u8]) -> Result<(), String> {
        SpectrumPlus2::attach_multiface(self, rom).map_err(|err| err.to_string())
    }
    fn press_nmi_button(&mut self) -> bool {
        SpectrumPlus2::press_nmi_button(self)
    }
    fn attach_interface1(&mut self, rom: &[u8]) -> Result<(), String> {
        SpectrumPlus2::attach_interface1(self, rom).map_err(|err| err.to_string())
    }
    fn interface1(&self) -> Option<&Interface1> {
        Some(&self.interface1)
    }
    fn interface1_mut(&mut self) -> Option<&mut Interface1> {
        Some(&mut self.interface1)
    }
    fn attach_divmmc(&mut self, eeprom: &[u8]) -> Result<(), String> {
        SpectrumPlus2::attach_divmmc(self, eeprom).map_err(|err| err.to_string())
    }
    fn divmmc(&self) -> Option<&DivMmc> {
        Some(&self.divmmc)
    }
    fn divmmc_mut(&mut self) -> Option<&mut DivMmc> {
        Some(&mut self.divmmc)
    }
    fn load_tape_blocks(&mut self, blocks: Vec<TapeBlock>) {
        SpectrumPlus2::load_tape_blocks(self, blocks);
    }
    fn load_tape_stream(&mut self, stream: Vec<TapeSpan>) {
        SpectrumPlus2::load_tape_stream(self, stream);
    }
    fn tape_play(&mut self) {
        SpectrumPlus2::tape_play(self);
    }
    fn tape_stop(&mut self) {
        SpectrumPlus2::tape_stop(self);
    }
    fn tape_rewind(&mut self) {
        SpectrumPlus2::tape_rewind(self);
    }
    fn tape_seek_block(
        &mut self,
        direction: emu198x_common_sinclair_zx_spectrum::BlockSeek,
    ) -> bool {
        SpectrumPlus2::tape_seek_block(self, direction)
    }
    fn recorded_tape_blocks(&self) -> Vec<TapeBlock> {
        SpectrumPlus2::recorded_tape_blocks(self)
    }
    fn clear_tape_recording(&mut self) {
        SpectrumPlus2::clear_tape_recording(self);
    }
    fn reset_machine(&mut self) {
        SpectrumPlus2::reset(self);
    }
    fn after_restore(&mut self) {
        self.restore_volatile_refs();
    }

    fn apply_snapshot(&mut self, snap: &Snapshot) {
        SpectrumPlus2::apply_snapshot(self, snap);
    }

    fn read_byte(&self, addr: u16) -> u8 {
        self.memory.read(addr)
    }
    fn write_byte(&mut self, addr: u16, value: u8) {
        self.memory.write(addr, value);
    }
    /// +2 keeps the standard glyph table in ROM 1 (48 BASIC), same as
    /// the 128K. Read ROM 1 directly via the paging-aware accessor.
    fn glyph_byte(&self, offset: u16) -> u8 {
        self.memory.read_rom_byte(1, 0x3D00u16.wrapping_add(offset))
    }
    fn keyboard_rows(&self) -> &[u8; 8] {
        &self.keyboard
    }
    fn tape_is_loaded(&self) -> bool {
        self.tape.has_tape()
    }
    fn tape_is_playing(&self) -> bool {
        self.tape.is_playing()
    }

    fn tape_player(&self) -> &emu198x_tape_playback::TapePlayer {
        &self.tape
    }
    fn half_cycle_in_frame(&self) -> u32 {
        <Self as SpectrumDriver>::hc(self)
    }
    fn tstate_in_frame(&self) -> u32 {
        <Self as SpectrumDriver>::hc(self) / TIMING_128K.cpu_divisor
    }

    fn variant_query_paths() -> &'static [&'static str] {
        SPECTRUM_PLUS2_QUERY_PATHS
    }

    fn ay_query_paths() -> &'static [&'static str] {
        AY_QUERY_PATHS
    }

    fn resolve_variant_query(&self, path: &str) -> Result<Option<QueryResult>, QueryError> {
        if COMMON_BOOT_PATHS.contains(&path) {
            return resolve_boot_path(self, SPECTRUM_PLUS2_BANNERS, path);
        }
        if is_chip(path, "ay") {
            return resolve_ay_path(&self.ay, path);
        }
        Ok(None)
    }

    fn start_memory_write_watch(&mut self, addr: u16, len: u16) -> Result<(), &'static str> {
        SpectrumPlus2::start_memory_write_watch(self, addr, len);
        Ok(())
    }
    fn stop_memory_write_watch(&mut self) {
        SpectrumPlus2::stop_memory_write_watch(self);
    }
    fn memory_write_watch_records(
        &self,
    ) -> Option<&[emu198x_common_sinclair_zx_spectrum::MemoryWriteRecord]> {
        SpectrumPlus2::memory_write_watch_records(self)
    }
    fn memory_write_watch_range(&self) -> Option<(u16, u16)> {
        SpectrumPlus2::memory_write_watch_range(self)
    }
    fn clear_memory_write_watch_records(&mut self) {
        SpectrumPlus2::clear_memory_write_watch_records(self);
    }
    fn z80_registers(&self) -> &emu198x_zilog_z80::Registers {
        &self.z80.regs
    }
    fn z80_instruction_pc(&self) -> Option<u16> {
        self.z80.observed_instruction_pc()
    }
    fn z80_halted(&self) -> bool {
        self.z80.halt
    }
    fn z80_instruction_complete(&self) -> bool {
        self.z80.instruction_complete()
    }

    fn z80_instructions_retired(&self) -> u64 {
        self.z80.instructions_retired()
    }
    fn port_read(&mut self, port: u16) -> u8 {
        self.port_read(port)
    }
    fn port_write(&mut self, port: u16, value: u8) {
        self.port_write(port, value);
    }
    fn supports_io_trace(&self) -> bool {
        true
    }
    fn start_io_trace(&mut self) {
        SpectrumPlus2::start_io_trace(self);
    }
    fn take_io_trace(&mut self) -> Vec<SpectrumIoEvent> {
        SpectrumPlus2::take_io_trace(self)
    }
    fn start_ay_write_watch(&mut self) -> Result<(), &'static str> {
        SpectrumPlus2::start_ay_write_watch(self);
        Ok(())
    }
    fn stop_ay_write_watch(&mut self) {
        SpectrumPlus2::stop_ay_write_watch(self);
    }
    fn ay_write_watch_records(
        &self,
    ) -> Option<&[emu198x_common_sinclair_zx_spectrum::AyWriteRecord]> {
        SpectrumPlus2::ay_write_watch_records(self)
    }
    fn clear_ay_write_watch_records(&mut self) {
        SpectrumPlus2::clear_ay_write_watch_records(self);
    }
}

// Blanket impl across the Amstrad-class variants — +2A, +2B, +3 share
// every method. Variant-specific behaviour (disk slot acceptance,
// model id) comes from the marker trait's associated consts. This
// keeps `variants.rs` to one impl block instead of three near-identical
// copies.
impl<V: AmstradVariant> SpectrumMachine for SpectrumAmstradClassCore<V> {
    fn capture_cycle_counts(
        &mut self,
        ticks: u32,
        observer: Option<&mut dyn emu198x_shell::cycle_profile::CycleObserver>,
    ) -> Result<emu198x_shell::cycle_profile::CycleCounts, emu198x_shell::MachineError> {
        crate::profiling::capture(self, ticks, observer)
    }
    const FRAME_WIDTH: u32 = SCREEN_WIDTH as u32;
    const FRAME_HEIGHT: u32 = SCREEN_HEIGHT as u32;

    fn frame_halfcycles(&self) -> u32 {
        TIMING_PLUS2A.halfcycles_per_frame
    }
    fn run_frame(&mut self) {
        SpectrumAmstradClassCore::<V>::run_frame(self);
    }
    fn framebuffer(&self) -> &[u8] {
        &self.framebuffer
    }
    fn audio_frame(&self) -> &[f32] {
        &self.audio_frame
    }
    fn audio_controls(&self) -> AudioControls {
        SpectrumAmstradClassCore::<V>::audio_controls(self)
    }
    fn set_audio_controls(&mut self, controls: AudioControls) {
        SpectrumAmstradClassCore::<V>::set_audio_controls(self, controls);
    }
    fn set_audio_channel_enabled(&mut self, channel: SpeakerChannel, enabled: bool) {
        SpectrumAmstradClassCore::<V>::set_audio_channel_enabled(self, channel, enabled);
    }
    fn set_audio_channel_gain(&mut self, channel: SpeakerChannel, gain: f32) {
        SpectrumAmstradClassCore::<V>::set_audio_channel_gain(self, channel, gain);
    }
    fn set_keyboard_rows(&mut self, rows: &[u8; 8]) {
        self.keyboard = *rows;
    }
    fn attach_multiface(&mut self, rom: &[u8]) -> Result<(), String> {
        SpectrumAmstradClassCore::<V>::attach_multiface(self, rom).map_err(|err| err.to_string())
    }
    fn press_nmi_button(&mut self) -> bool {
        SpectrumAmstradClassCore::<V>::press_nmi_button(self)
    }
    fn attach_divmmc(&mut self, eeprom: &[u8]) -> Result<(), String> {
        SpectrumAmstradClassCore::<V>::attach_divmmc(self, eeprom).map_err(|err| err.to_string())
    }
    fn divmmc(&self) -> Option<&DivMmc> {
        Some(&self.divmmc)
    }
    fn divmmc_mut(&mut self) -> Option<&mut DivMmc> {
        Some(&mut self.divmmc)
    }
    fn load_tape_blocks(&mut self, blocks: Vec<TapeBlock>) {
        SpectrumAmstradClassCore::<V>::load_tape_blocks(self, blocks);
    }
    fn load_tape_stream(&mut self, stream: Vec<TapeSpan>) {
        SpectrumAmstradClassCore::<V>::load_tape_stream(self, stream);
    }
    fn tape_play(&mut self) {
        SpectrumAmstradClassCore::<V>::tape_play(self);
    }
    fn tape_stop(&mut self) {
        SpectrumAmstradClassCore::<V>::tape_stop(self);
    }
    fn tape_rewind(&mut self) {
        SpectrumAmstradClassCore::<V>::tape_rewind(self);
    }
    fn tape_seek_block(
        &mut self,
        direction: emu198x_common_sinclair_zx_spectrum::BlockSeek,
    ) -> bool {
        SpectrumAmstradClassCore::<V>::tape_seek_block(self, direction)
    }
    fn recorded_tape_blocks(&self) -> Vec<TapeBlock> {
        SpectrumAmstradClassCore::<V>::recorded_tape_blocks(self)
    }
    fn clear_tape_recording(&mut self) {
        SpectrumAmstradClassCore::<V>::clear_tape_recording(self);
    }
    fn reset_machine(&mut self) {
        SpectrumAmstradClassCore::<V>::reset(self);
    }
    fn after_restore(&mut self) {
        self.restore_volatile_refs();
        self.fdc.after_restore();
    }

    fn apply_snapshot(&mut self, snap: &Snapshot) {
        SpectrumAmstradClassCore::<V>::apply_snapshot(self, snap);
    }

    fn plus3_read_id_timing(&self) -> Option<emu198x_nec_upd765a::ReadIdTiming> {
        V::HAS_FDC.then(|| self.fdc.read_id_timing())
    }

    fn restore_plus3_read_id_timing(
        &mut self,
        timing: Option<emu198x_nec_upd765a::ReadIdTiming>,
    ) -> bool {
        if !V::HAS_FDC {
            return false;
        }
        if let Some(timing) = timing {
            self.fdc.restore_read_id_timing(timing)
        } else {
            self.restore_legacy_fdc_motor();
            true
        }
    }

    fn supports_disk_slot(&self, slot: &str) -> bool {
        V::HAS_DISK_SLOT && slot == "disk-a"
    }

    fn load_disk_image(&mut self, slot: &str, bytes: &[u8]) -> Result<(), String> {
        self.load_disk_image_with_writable(slot, bytes, false)
    }

    fn load_disk_image_with_writable(
        &mut self,
        slot: &str,
        bytes: &[u8],
        writable: bool,
    ) -> Result<(), String> {
        if !self.supports_disk_slot(slot) {
            return Err(format!("unsupported disk slot `{slot}`"));
        }
        let image = emu198x_nec_upd765a::dsk::parse(bytes)?;
        // Insert via the FDC field directly — the +3-specific
        // `insert_disk` inherent only exists on Plus3Marker, but the
        // disk-slot guard above proves V::HAS_DISK_SLOT, so the FDC
        // is enabled and accepts the image.
        self.fdc.insert_disk_with_writable(0, image, writable);
        Ok(())
    }

    fn reattach_disk_image(&mut self, slot: &str, _bytes: &[u8]) -> Result<(), String> {
        if !self.supports_disk_slot(slot) {
            return Err(format!("unsupported disk slot `{slot}`"));
        }
        // Version 5 carries mounted media, protection and transfer state in
        // the controller. Replaying the original raw bytes would erase writes.
        if !self.fdc.has_disk(0) {
            return Err("snapshot has disk source bytes but no live mounted disk".to_owned());
        }
        Ok(())
    }

    fn export_disk_image(&self, slot: &str, format: &str) -> Result<Vec<u8>, String> {
        if !self.supports_disk_slot(slot) {
            return Err(format!("unsupported disk slot `{slot}`"));
        }
        if format != "edsk" {
            return Err(format!(
                "unsupported disk export format `{format}`; expected edsk"
            ));
        }
        emu198x_nec_upd765a::dsk::encode_extended(self.fdc.disk_for_export(0)?)
    }

    fn eject_disk_image(&mut self, slot: &str) -> Result<(), String> {
        if !self.supports_disk_slot(slot) {
            return Err(format!("unsupported disk slot `{slot}`"));
        }
        // Eject via the FDC field directly, mirroring `load_disk_image` (the
        // `Plus3Marker` inherent `eject_disk` isn't reachable behind the
        // generic `V`, but the slot guard proves the FDC is enabled).
        self.fdc.eject_disk(0);
        Ok(())
    }

    fn read_byte(&self, addr: u16) -> u8 {
        self.memory.read(addr)
    }
    fn write_byte(&mut self, addr: u16, value: u8) {
        self.memory.write(addr, value);
    }
    /// +2A/+2B/+3 keep the standard glyph table in ROM 3 (the 48
    /// BASIC sub-ROM). After boot ROM 0 (the +3 editor) is mapped at
    /// $0000-$3FFF, so the default glyph reader would miss. Reach
    /// ROM 3 directly via the paging-aware accessor.
    fn glyph_byte(&self, offset: u16) -> u8 {
        self.memory.read_rom_byte(3, 0x3D00u16.wrapping_add(offset))
    }
    fn keyboard_rows(&self) -> &[u8; 8] {
        &self.keyboard
    }
    fn tape_is_loaded(&self) -> bool {
        self.tape.has_tape()
    }
    fn tape_is_playing(&self) -> bool {
        self.tape.is_playing()
    }

    fn tape_player(&self) -> &emu198x_tape_playback::TapePlayer {
        &self.tape
    }
    fn half_cycle_in_frame(&self) -> u32 {
        <Self as SpectrumDriver>::hc(self)
    }
    fn tstate_in_frame(&self) -> u32 {
        <Self as SpectrumDriver>::hc(self) / TIMING_PLUS2A.cpu_divisor
    }

    fn variant_query_paths() -> &'static [&'static str] {
        SPECTRUM_PLUS_QUERY_PATHS
    }

    fn ay_query_paths() -> &'static [&'static str] {
        AY_QUERY_PATHS
    }

    fn resolve_variant_query(&self, path: &str) -> Result<Option<QueryResult>, QueryError> {
        if COMMON_BOOT_PATHS.contains(&path) {
            return resolve_boot_path(self, SPECTRUM_PLUS_BANNERS, path);
        }
        if is_chip(path, "ay") {
            return resolve_ay_path(&self.ay, path);
        }
        let value = match path {
            "plus.disk_slot_supported" => {
                json!(self.supports_disk_slot("disk-a"))
            }
            _ => return Ok(None),
        };
        Ok(Some(QueryResult {
            path: path.to_owned(),
            value,
        }))
    }

    fn start_memory_write_watch(&mut self, addr: u16, len: u16) -> Result<(), &'static str> {
        SpectrumAmstradClassCore::<V>::start_memory_write_watch(self, addr, len);
        Ok(())
    }
    fn stop_memory_write_watch(&mut self) {
        SpectrumAmstradClassCore::<V>::stop_memory_write_watch(self);
    }
    fn memory_write_watch_records(
        &self,
    ) -> Option<&[emu198x_common_sinclair_zx_spectrum::MemoryWriteRecord]> {
        SpectrumAmstradClassCore::<V>::memory_write_watch_records(self)
    }
    fn memory_write_watch_range(&self) -> Option<(u16, u16)> {
        SpectrumAmstradClassCore::<V>::memory_write_watch_range(self)
    }
    fn clear_memory_write_watch_records(&mut self) {
        SpectrumAmstradClassCore::<V>::clear_memory_write_watch_records(self);
    }
    fn z80_registers(&self) -> &emu198x_zilog_z80::Registers {
        &self.z80.regs
    }
    fn z80_instruction_pc(&self) -> Option<u16> {
        self.z80.observed_instruction_pc()
    }
    fn z80_halted(&self) -> bool {
        self.z80.halt
    }
    fn z80_instruction_complete(&self) -> bool {
        self.z80.instruction_complete()
    }

    fn z80_instructions_retired(&self) -> u64 {
        self.z80.instructions_retired()
    }
    fn port_read(&mut self, port: u16) -> u8 {
        self.port_read(port)
    }
    fn port_write(&mut self, port: u16, value: u8) {
        self.port_write(port, value);
    }
    fn supports_io_trace(&self) -> bool {
        true
    }
    fn start_io_trace(&mut self) {
        SpectrumAmstradClassCore::start_io_trace(self);
    }
    fn take_io_trace(&mut self) -> Vec<SpectrumIoEvent> {
        SpectrumAmstradClassCore::take_io_trace(self)
    }
    fn start_ay_write_watch(&mut self) -> Result<(), &'static str> {
        SpectrumAmstradClassCore::<V>::start_ay_write_watch(self);
        Ok(())
    }
    fn stop_ay_write_watch(&mut self) {
        SpectrumAmstradClassCore::<V>::stop_ay_write_watch(self);
    }
    fn ay_write_watch_records(
        &self,
    ) -> Option<&[emu198x_common_sinclair_zx_spectrum::AyWriteRecord]> {
        SpectrumAmstradClassCore::<V>::ay_write_watch_records(self)
    }
    fn clear_ay_write_watch_records(&mut self) {
        SpectrumAmstradClassCore::<V>::clear_ay_write_watch_records(self);
    }
}

const BETA_DISK_SLOT: &str = "disk-a";

fn validated_beta_disk(bytes: &[u8]) -> Result<Vec<u8>, String> {
    use format198x_sinclair_zx_spectrum_scl as scl;
    use format198x_sinclair_zx_spectrum_trd::{File, Geometry, decode, pack_files};

    let geometry = Geometry::Tracks80DoubleSided;
    // A valid TRD can begin with a catalogue entry named SINCLAIR.
    let image = match decode(bytes) {
        Ok(image) => image,
        Err(_) if scl::has_signature(bytes) => {
            let archive = scl::decode(bytes).map_err(|err| err.to_string())?;
            let files: Vec<_> = archive
                .files()
                .map(|file| File {
                    header: file.header,
                    sectors: file.sectors,
                })
                .collect();
            return pack_files(geometry, *b"SCL     ", &files).map_err(|err| err.to_string());
        }
        Err(err) => return Err(err.to_string()),
    };
    if image.geometry() != geometry {
        return Err("Beta 128 requires an 80-track double-sided TRD".to_owned());
    }
    Ok(image.as_bytes().to_vec())
}

impl SpectrumMachine for Pentagon128 {
    fn restore_legacy_beta_firmware(&mut self, live: &Self) {
        self.memory.retain_trdos_rom_from(&live.memory);
    }

    fn beta_disk_index_phase(&self) -> Option<u32> {
        Some(self.beta.index_phase())
    }

    fn restore_beta_disk_index_phase(&mut self, phase: u32) -> bool {
        self.beta.restore_index_phase(phase)
    }

    fn supports_disk_slot(&self, slot: &str) -> bool {
        slot == BETA_DISK_SLOT
    }

    fn load_disk_image(&mut self, slot: &str, bytes: &[u8]) -> Result<(), String> {
        if !self.supports_disk_slot(slot) {
            return Err(format!("unknown Beta disk slot {slot}"));
        }
        if !self.memory.has_trdos_rom() {
            return Err("disk-a requires a 16 KiB pentagon-trdos-rom".to_owned());
        }
        let bytes = validated_beta_disk(bytes)?;
        self.beta.insert_disk(0, bytes);
        Ok(())
    }

    fn eject_disk_image(&mut self, slot: &str) -> Result<(), String> {
        if !self.supports_disk_slot(slot) {
            return Err(format!("unknown Beta disk slot {slot}"));
        }
        self.beta.eject_disk(0);
        Ok(())
    }

    fn capture_cycle_counts(
        &mut self,
        ticks: u32,
        observer: Option<&mut dyn emu198x_shell::cycle_profile::CycleObserver>,
    ) -> Result<emu198x_shell::cycle_profile::CycleCounts, emu198x_shell::MachineError> {
        crate::profiling::capture(self, ticks, observer)
    }
    const FRAME_WIDTH: u32 = SCREEN_WIDTH as u32;
    const FRAME_HEIGHT: u32 = SCREEN_HEIGHT as u32;

    fn frame_halfcycles(&self) -> u32 {
        TIMING_PENTAGON.halfcycles_per_frame
    }
    fn run_frame(&mut self) {
        Pentagon128::run_frame(self);
    }
    fn framebuffer(&self) -> &[u8] {
        &self.framebuffer
    }
    fn audio_frame(&self) -> &[f32] {
        &self.audio_frame
    }
    fn audio_controls(&self) -> AudioControls {
        Pentagon128::audio_controls(self)
    }
    fn set_audio_controls(&mut self, controls: AudioControls) {
        Pentagon128::set_audio_controls(self, controls);
    }
    fn set_audio_channel_enabled(&mut self, channel: SpeakerChannel, enabled: bool) {
        Pentagon128::set_audio_channel_enabled(self, channel, enabled);
    }
    fn set_audio_channel_gain(&mut self, channel: SpeakerChannel, gain: f32) {
        Pentagon128::set_audio_channel_gain(self, channel, gain);
    }
    fn set_keyboard_rows(&mut self, rows: &[u8; 8]) {
        self.keyboard = *rows;
    }
    fn set_kempston_button(&mut self, button: u8, pressed: bool) -> bool {
        apply_kempston_button_index(&mut self.kempston, button, pressed)
    }
    fn load_tape_blocks(&mut self, blocks: Vec<TapeBlock>) {
        Pentagon128::load_tape_blocks(self, blocks);
    }
    fn load_tape_stream(&mut self, stream: Vec<TapeSpan>) {
        Pentagon128::load_tape_stream(self, stream);
    }
    fn tape_play(&mut self) {
        Pentagon128::tape_play(self);
    }
    fn tape_stop(&mut self) {
        Pentagon128::tape_stop(self);
    }
    fn tape_rewind(&mut self) {
        Pentagon128::tape_rewind(self);
    }
    fn tape_seek_block(
        &mut self,
        direction: emu198x_common_sinclair_zx_spectrum::BlockSeek,
    ) -> bool {
        Pentagon128::tape_seek_block(self, direction)
    }
    fn recorded_tape_blocks(&self) -> Vec<TapeBlock> {
        Pentagon128::recorded_tape_blocks(self)
    }
    fn clear_tape_recording(&mut self) {
        Pentagon128::clear_tape_recording(self);
    }
    fn reset_machine(&mut self) {
        Pentagon128::reset(self);
    }
    fn after_restore(&mut self) {
        self.restore_volatile_refs();
    }

    fn apply_snapshot(&mut self, snap: &Snapshot) {
        Pentagon128::apply_snapshot(self, snap);
    }

    fn read_byte(&self, addr: u16) -> u8 {
        self.memory.read(addr)
    }
    fn write_byte(&mut self, addr: u16, value: u8) {
        self.memory.write(addr, value);
    }
    /// Pentagon is a 128K-derivative; its ROM 1 (48 BASIC) carries
    /// the standard glyph table. After boot ROM 0 is mapped at
    /// $0000-$3FFF, so we reach ROM 1 directly.
    fn glyph_byte(&self, offset: u16) -> u8 {
        self.memory.read_rom_byte(1, 0x3D00u16.wrapping_add(offset))
    }
    fn keyboard_rows(&self) -> &[u8; 8] {
        &self.keyboard
    }
    fn tape_is_loaded(&self) -> bool {
        self.tape.has_tape()
    }
    fn tape_is_playing(&self) -> bool {
        self.tape.is_playing()
    }

    fn tape_player(&self) -> &emu198x_tape_playback::TapePlayer {
        &self.tape
    }
    fn half_cycle_in_frame(&self) -> u32 {
        <Self as SpectrumDriver>::hc(self)
    }
    fn tstate_in_frame(&self) -> u32 {
        <Self as SpectrumDriver>::hc(self) / TIMING_PENTAGON.cpu_divisor
    }

    fn z80_registers(&self) -> &emu198x_zilog_z80::Registers {
        &self.z80.regs
    }
    fn z80_instruction_pc(&self) -> Option<u16> {
        self.z80.observed_instruction_pc()
    }
    fn z80_halted(&self) -> bool {
        self.z80.halt
    }
    fn z80_instruction_complete(&self) -> bool {
        self.z80.instruction_complete()
    }

    fn z80_instructions_retired(&self) -> u64 {
        self.z80.instructions_retired()
    }
    fn port_read(&mut self, port: u16) -> u8 {
        self.port_read(port)
    }
    fn port_write(&mut self, port: u16, value: u8) {
        self.port_write(port, value);
    }
    fn supports_io_trace(&self) -> bool {
        true
    }
    fn start_io_trace(&mut self) {
        Pentagon128::start_io_trace(self);
    }
    fn take_io_trace(&mut self) -> Vec<SpectrumIoEvent> {
        Pentagon128::take_io_trace(self)
    }

    fn variant_query_paths() -> &'static [&'static str] {
        PENTAGON_128_QUERY_PATHS
    }

    fn ay_query_paths() -> &'static [&'static str] {
        AY_QUERY_PATHS
    }

    fn resolve_variant_query(&self, path: &str) -> Result<Option<QueryResult>, QueryError> {
        if COMMON_BOOT_PATHS.contains(&path) {
            return resolve_boot_path(self, PENTAGON_128_BANNERS, path);
        }
        if is_chip(path, "ay") {
            return resolve_ay_path(&self.ay, path);
        }
        let value = match path {
            "kempston.state" => json!(self.kempston.state),
            _ => return Ok(None),
        };
        Ok(Some(QueryResult {
            path: path.to_owned(),
            value,
        }))
    }
}

impl SpectrumMachine for ScorpionZS256 {
    fn beta_disk_index_phase(&self) -> Option<u32> {
        Some(self.beta.index_phase())
    }

    fn restore_beta_disk_index_phase(&mut self, phase: u32) -> bool {
        self.beta.restore_index_phase(phase)
    }

    fn supports_disk_slot(&self, slot: &str) -> bool {
        slot == BETA_DISK_SLOT
    }

    fn load_disk_image(&mut self, slot: &str, bytes: &[u8]) -> Result<(), String> {
        if !self.supports_disk_slot(slot) {
            return Err(format!("unknown Beta disk slot {slot}"));
        }
        let bytes = validated_beta_disk(bytes)?;
        self.beta.insert_disk(0, bytes);
        Ok(())
    }

    fn eject_disk_image(&mut self, slot: &str) -> Result<(), String> {
        if !self.supports_disk_slot(slot) {
            return Err(format!("unknown Beta disk slot {slot}"));
        }
        self.beta.eject_disk(0);
        Ok(())
    }

    fn capture_cycle_counts(
        &mut self,
        ticks: u32,
        observer: Option<&mut dyn emu198x_shell::cycle_profile::CycleObserver>,
    ) -> Result<emu198x_shell::cycle_profile::CycleCounts, emu198x_shell::MachineError> {
        crate::profiling::capture(self, ticks, observer)
    }
    const FRAME_WIDTH: u32 = SCREEN_WIDTH as u32;
    const FRAME_HEIGHT: u32 = SCREEN_HEIGHT as u32;

    fn frame_halfcycles(&self) -> u32 {
        TIMING_SCORPION.halfcycles_per_frame
    }
    fn run_frame(&mut self) {
        ScorpionZS256::run_frame(self);
    }
    fn framebuffer(&self) -> &[u8] {
        &self.framebuffer
    }
    fn audio_frame(&self) -> &[f32] {
        &self.audio_frame
    }
    fn audio_controls(&self) -> AudioControls {
        ScorpionZS256::audio_controls(self)
    }
    fn set_audio_controls(&mut self, controls: AudioControls) {
        ScorpionZS256::set_audio_controls(self, controls);
    }
    fn set_audio_channel_enabled(&mut self, channel: SpeakerChannel, enabled: bool) {
        ScorpionZS256::set_audio_channel_enabled(self, channel, enabled);
    }
    fn set_audio_channel_gain(&mut self, channel: SpeakerChannel, gain: f32) {
        ScorpionZS256::set_audio_channel_gain(self, channel, gain);
    }
    fn set_keyboard_rows(&mut self, rows: &[u8; 8]) {
        self.keyboard = *rows;
    }
    fn set_kempston_button(&mut self, button: u8, pressed: bool) -> bool {
        apply_kempston_button_index(&mut self.kempston, button, pressed)
    }
    fn load_tape_blocks(&mut self, blocks: Vec<TapeBlock>) {
        ScorpionZS256::load_tape_blocks(self, blocks);
    }
    fn load_tape_stream(&mut self, stream: Vec<TapeSpan>) {
        ScorpionZS256::load_tape_stream(self, stream);
    }
    fn tape_play(&mut self) {
        ScorpionZS256::tape_play(self);
    }
    fn tape_stop(&mut self) {
        ScorpionZS256::tape_stop(self);
    }
    fn tape_rewind(&mut self) {
        ScorpionZS256::tape_rewind(self);
    }
    fn tape_seek_block(
        &mut self,
        direction: emu198x_common_sinclair_zx_spectrum::BlockSeek,
    ) -> bool {
        ScorpionZS256::tape_seek_block(self, direction)
    }
    fn recorded_tape_blocks(&self) -> Vec<TapeBlock> {
        ScorpionZS256::recorded_tape_blocks(self)
    }
    fn clear_tape_recording(&mut self) {
        ScorpionZS256::clear_tape_recording(self);
    }
    fn reset_machine(&mut self) {
        ScorpionZS256::reset(self);
    }
    fn after_restore(&mut self) {
        self.restore_volatile_refs();
    }

    fn apply_snapshot(&mut self, snap: &Snapshot) {
        ScorpionZS256::apply_snapshot(self, snap);
    }

    fn read_byte(&self, addr: u16) -> u8 {
        self.memory.read(addr)
    }
    fn write_byte(&mut self, addr: u16, value: u8) {
        self.memory.write(addr, value);
    }
    /// Scorpion is 128K-derivative — ROM 1 (48 BASIC) holds the
    /// standard glyph table. ROMs 2 and 3 are TR-DOS / Service ROM.
    fn glyph_byte(&self, offset: u16) -> u8 {
        self.memory.read_rom_byte(1, 0x3D00u16.wrapping_add(offset))
    }
    fn keyboard_rows(&self) -> &[u8; 8] {
        &self.keyboard
    }
    fn tape_is_loaded(&self) -> bool {
        self.tape.has_tape()
    }
    fn tape_is_playing(&self) -> bool {
        self.tape.is_playing()
    }

    fn tape_player(&self) -> &emu198x_tape_playback::TapePlayer {
        &self.tape
    }
    fn half_cycle_in_frame(&self) -> u32 {
        <Self as SpectrumDriver>::hc(self)
    }
    fn tstate_in_frame(&self) -> u32 {
        <Self as SpectrumDriver>::hc(self) / TIMING_SCORPION.cpu_divisor
    }

    fn z80_registers(&self) -> &emu198x_zilog_z80::Registers {
        &self.z80.regs
    }
    fn z80_instruction_pc(&self) -> Option<u16> {
        self.z80.observed_instruction_pc()
    }
    fn z80_halted(&self) -> bool {
        self.z80.halt
    }
    fn z80_instruction_complete(&self) -> bool {
        self.z80.instruction_complete()
    }

    fn z80_instructions_retired(&self) -> u64 {
        self.z80.instructions_retired()
    }
    fn port_read(&mut self, port: u16) -> u8 {
        self.port_read(port)
    }
    fn port_write(&mut self, port: u16, value: u8) {
        self.port_write(port, value);
    }
    fn supports_io_trace(&self) -> bool {
        true
    }
    fn start_io_trace(&mut self) {
        ScorpionZS256::start_io_trace(self);
    }
    fn take_io_trace(&mut self) -> Vec<SpectrumIoEvent> {
        ScorpionZS256::take_io_trace(self)
    }

    fn variant_query_paths() -> &'static [&'static str] {
        SCORPION_ZS256_QUERY_PATHS
    }

    fn ay_query_paths() -> &'static [&'static str] {
        AY_QUERY_PATHS
    }

    fn resolve_variant_query(&self, path: &str) -> Result<Option<QueryResult>, QueryError> {
        if COMMON_BOOT_PATHS.contains(&path) {
            return resolve_boot_path(self, SCORPION_ZS256_BANNERS, path);
        }
        if is_chip(path, "ay") {
            return resolve_ay_path(&self.ay, path);
        }
        let value = match path {
            "kempston.state" => json!(self.kempston.state),
            _ => return Ok(None),
        };
        Ok(Some(QueryResult {
            path: path.to_owned(),
            value,
        }))
    }
}

impl SpectrumMachine for TimexTC2048 {
    fn capture_cycle_counts(
        &mut self,
        ticks: u32,
        observer: Option<&mut dyn emu198x_shell::cycle_profile::CycleObserver>,
    ) -> Result<emu198x_shell::cycle_profile::CycleCounts, emu198x_shell::MachineError> {
        crate::profiling::capture(self, ticks, observer)
    }
    const FRAME_WIDTH: u32 = SCREEN_WIDTH_HIRES as u32;
    const FRAME_HEIGHT: u32 = SCREEN_HEIGHT as u32;

    fn frame_halfcycles(&self) -> u32 {
        TIMING_48K.halfcycles_per_frame
    }
    fn run_frame(&mut self) {
        TimexTC2048::run_frame(self);
    }
    fn framebuffer(&self) -> &[u8] {
        &self.framebuffer
    }
    fn audio_frame(&self) -> &[f32] {
        &self.audio_frame
    }
    fn audio_controls(&self) -> AudioControls {
        TimexTC2048::audio_controls(self)
    }
    fn set_audio_controls(&mut self, controls: AudioControls) {
        TimexTC2048::set_audio_controls(self, controls);
    }
    fn set_audio_channel_enabled(&mut self, channel: SpeakerChannel, enabled: bool) {
        TimexTC2048::set_audio_channel_enabled(self, channel, enabled);
    }
    fn set_audio_channel_gain(&mut self, channel: SpeakerChannel, gain: f32) {
        TimexTC2048::set_audio_channel_gain(self, channel, gain);
    }
    fn set_keyboard_rows(&mut self, rows: &[u8; 8]) {
        self.keyboard = *rows;
    }
    fn set_kempston_button(&mut self, button: u8, pressed: bool) -> bool {
        apply_kempston_button_index(&mut self.kempston, button, pressed)
    }
    fn load_tape_blocks(&mut self, blocks: Vec<TapeBlock>) {
        TimexTC2048::load_tape_blocks(self, blocks);
    }
    fn load_tape_stream(&mut self, stream: Vec<TapeSpan>) {
        TimexTC2048::load_tape_stream(self, stream);
    }
    fn tape_play(&mut self) {
        TimexTC2048::tape_play(self);
    }
    fn tape_stop(&mut self) {
        TimexTC2048::tape_stop(self);
    }
    fn tape_rewind(&mut self) {
        TimexTC2048::tape_rewind(self);
    }
    fn tape_seek_block(
        &mut self,
        direction: emu198x_common_sinclair_zx_spectrum::BlockSeek,
    ) -> bool {
        TimexTC2048::tape_seek_block(self, direction)
    }
    fn recorded_tape_blocks(&self) -> Vec<TapeBlock> {
        TimexTC2048::recorded_tape_blocks(self)
    }
    fn clear_tape_recording(&mut self) {
        TimexTC2048::clear_tape_recording(self);
    }
    fn reset_machine(&mut self) {
        TimexTC2048::reset(self);
    }
    fn after_restore(&mut self) {
        self.restore_volatile_refs();
    }

    fn apply_snapshot(&mut self, snap: &Snapshot) {
        TimexTC2048::apply_snapshot(self, snap);
    }

    fn read_byte(&self, addr: u16) -> u8 {
        self.memory.read(addr)
    }
    fn write_byte(&mut self, addr: u16, value: u8) {
        self.memory.write(addr, value);
    }
    fn keyboard_rows(&self) -> &[u8; 8] {
        &self.keyboard
    }
    fn tape_is_loaded(&self) -> bool {
        self.tape.has_tape()
    }
    fn tape_is_playing(&self) -> bool {
        self.tape.is_playing()
    }

    fn tape_player(&self) -> &emu198x_tape_playback::TapePlayer {
        &self.tape
    }
    fn half_cycle_in_frame(&self) -> u32 {
        <Self as SpectrumDriver>::hc(self)
    }
    fn tstate_in_frame(&self) -> u32 {
        <Self as SpectrumDriver>::hc(self) / TIMING_48K.cpu_divisor
    }

    fn z80_registers(&self) -> &emu198x_zilog_z80::Registers {
        &self.z80.regs
    }
    fn z80_instruction_pc(&self) -> Option<u16> {
        self.z80.observed_instruction_pc()
    }
    fn z80_halted(&self) -> bool {
        self.z80.halt
    }
    fn z80_instruction_complete(&self) -> bool {
        self.z80.instruction_complete()
    }

    fn z80_instructions_retired(&self) -> u64 {
        self.z80.instructions_retired()
    }
    fn port_read(&mut self, port: u16) -> u8 {
        self.port_read(port)
    }
    fn port_write(&mut self, port: u16, value: u8) {
        self.port_write(port, value);
    }
    fn supports_io_trace(&self) -> bool {
        true
    }
    fn start_io_trace(&mut self) {
        TimexTC2048::start_io_trace(self);
    }
    fn take_io_trace(&mut self) -> Vec<SpectrumIoEvent> {
        TimexTC2048::take_io_trace(self)
    }

    fn variant_query_paths() -> &'static [&'static str] {
        TIMEX_TC2048_QUERY_PATHS
    }

    fn resolve_variant_query(&self, path: &str) -> Result<Option<QueryResult>, QueryError> {
        if COMMON_BOOT_PATHS.contains(&path) {
            return resolve_boot_path(self, TIMEX_TC2048_BANNERS, path);
        }
        let value = match path {
            "kempston.state" => json!(self.kempston.state),
            _ => return Ok(None),
        };
        Ok(Some(QueryResult {
            path: path.to_owned(),
            value,
        }))
    }
}

impl<B: TimexBoard> SpectrumMachine for Timex2068<B> {
    const FIXED_MODEL: Option<Model> = Some(match B::MODEL {
        TimexModel::TC2068 => Model::TimexTC2068,
        TimexModel::TS2068 => Model::TimexTS2068,
    });
    fn capture_cycle_counts(
        &mut self,
        ticks: u32,
        observer: Option<&mut dyn emu198x_shell::cycle_profile::CycleObserver>,
    ) -> Result<emu198x_shell::cycle_profile::CycleCounts, emu198x_shell::MachineError> {
        crate::profiling::capture(self, ticks, observer)
    }
    const FRAME_WIDTH: u32 = SCREEN_WIDTH_HIRES as u32;
    const FRAME_HEIGHT: u32 = SCREEN_HEIGHT as u32;

    fn frame_halfcycles(&self) -> u32 {
        match self.model() {
            TimexModel::TC2068 => TIMING_48K.halfcycles_per_frame,
            TimexModel::TS2068 => TIMING_TS2068.halfcycles_per_frame,
        }
    }
    fn run_frame(&mut self) {
        Timex2068::run_frame(self);
    }
    fn framebuffer(&self) -> &[u8] {
        &self.framebuffer
    }
    fn audio_frame(&self) -> &[f32] {
        &self.audio_frame
    }
    fn audio_controls(&self) -> AudioControls {
        Timex2068::audio_controls(self)
    }
    fn set_audio_controls(&mut self, controls: AudioControls) {
        Timex2068::set_audio_controls(self, controls);
    }
    fn set_audio_channel_enabled(&mut self, channel: SpeakerChannel, enabled: bool) {
        Timex2068::set_audio_channel_enabled(self, channel, enabled);
    }
    fn set_audio_channel_gain(&mut self, channel: SpeakerChannel, gain: f32) {
        Timex2068::set_audio_channel_gain(self, channel, gain);
    }
    fn set_keyboard_rows(&mut self, rows: &[u8; 8]) {
        self.keyboard = *rows;
    }
    fn set_kempston_button(&mut self, button: u8, pressed: bool) -> bool {
        apply_kempston_button_index(&mut self.kempston, button, pressed)
    }
    fn load_tape_blocks(&mut self, blocks: Vec<TapeBlock>) {
        Timex2068::load_tape_blocks(self, blocks);
    }
    fn load_tape_stream(&mut self, stream: Vec<TapeSpan>) {
        Timex2068::load_tape_stream(self, stream);
    }
    fn tape_play(&mut self) {
        Timex2068::tape_play(self);
    }
    fn tape_stop(&mut self) {
        Timex2068::tape_stop(self);
    }
    fn tape_rewind(&mut self) {
        Timex2068::tape_rewind(self);
    }
    fn tape_seek_block(
        &mut self,
        direction: emu198x_common_sinclair_zx_spectrum::BlockSeek,
    ) -> bool {
        Timex2068::tape_seek_block(self, direction)
    }
    fn recorded_tape_blocks(&self) -> Vec<TapeBlock> {
        Timex2068::recorded_tape_blocks(self)
    }
    fn clear_tape_recording(&mut self) {
        Timex2068::clear_tape_recording(self);
    }
    fn reset_machine(&mut self) {
        Timex2068::reset(self);
    }
    fn after_restore(&mut self) {
        self.restore_volatile_refs();
    }

    fn apply_snapshot(&mut self, snap: &Snapshot) {
        Timex2068::apply_snapshot(self, snap);
    }

    fn read_byte(&self, addr: u16) -> u8 {
        self.memory.read(addr)
    }
    fn write_byte(&mut self, addr: u16, value: u8) {
        self.memory.write(addr, value);
    }
    fn keyboard_rows(&self) -> &[u8; 8] {
        &self.keyboard
    }
    fn tape_is_loaded(&self) -> bool {
        self.tape.has_tape()
    }
    fn tape_is_playing(&self) -> bool {
        self.tape.is_playing()
    }

    fn tape_player(&self) -> &emu198x_tape_playback::TapePlayer {
        &self.tape
    }
    fn half_cycle_in_frame(&self) -> u32 {
        <Self as SpectrumDriver>::hc(self)
    }
    fn tstate_in_frame(&self) -> u32 {
        <Self as SpectrumDriver>::hc(self) / TIMING_48K.cpu_divisor
    }

    fn z80_registers(&self) -> &emu198x_zilog_z80::Registers {
        &self.z80.regs
    }
    fn z80_instruction_pc(&self) -> Option<u16> {
        self.z80.observed_instruction_pc()
    }
    fn z80_halted(&self) -> bool {
        self.z80.halt
    }
    fn z80_instruction_complete(&self) -> bool {
        self.z80.instruction_complete()
    }

    fn z80_instructions_retired(&self) -> u64 {
        self.z80.instructions_retired()
    }
    fn port_read(&mut self, port: u16) -> u8 {
        self.port_read(port)
    }
    fn port_write(&mut self, port: u16, value: u8) {
        self.port_write(port, value);
    }
    fn supports_io_trace(&self) -> bool {
        true
    }
    fn start_io_trace(&mut self) {
        Timex2068::start_io_trace(self);
    }
    fn take_io_trace(&mut self) -> Vec<SpectrumIoEvent> {
        Timex2068::take_io_trace(self)
    }

    fn variant_query_paths() -> &'static [&'static str] {
        TIMEX_TS2068_QUERY_PATHS
    }

    fn ay_query_paths() -> &'static [&'static str] {
        AY_QUERY_PATHS
    }

    fn resolve_variant_query(&self, path: &str) -> Result<Option<QueryResult>, QueryError> {
        if COMMON_BOOT_PATHS.contains(&path) {
            return resolve_boot_path(self, TIMEX_TS2068_BANNERS, path);
        }
        if is_chip(path, "ay") {
            return resolve_ay_path(&self.ay, path);
        }
        let value = match path {
            "kempston.state" => json!(self.kempston.state),
            "timex.model" => json!(match self.model() {
                TimexModel::TC2068 => "tc2068",
                TimexModel::TS2068 => "ts2068",
            }),
            _ => return Ok(None),
        };
        Ok(Some(QueryResult {
            path: path.to_owned(),
            value,
        }))
    }
}
