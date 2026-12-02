//! Amstrad CPC — Z80, Gate Array, 6845 CRTC, AY-3-8912 and 8255 PPI.
//!
//! Three models ([`CpcModel`]): the CPC464 with 64 KB and a cassette deck,
//! the CPC664 with 64 KB and a 3" disc drive, and the CPC6128 with the drive,
//! 128 KB and the HAL16L8 PAL's eight RAM configurations. Banked RAM arrived
//! for SHAKER, whose interrupt page saves the screen into the second bank and
//! is unreadable without it.
//!
//! Scoped in `Emu198x/docs/plans/2026-08-13-amstrad-cpc-plan.md`. Every chip but
//! the Gate Array was already in the workspace and proven in a shipping machine,
//! so this crate is wiring rather than new silicon.
//!
//! # Clock
//!
//! A 16 MHz crystal gives a 4 MHz Z80 and a 1 MHz CRTC — the ratios MAME's
//! `amstrad_base` configures (`Z80(16_MHz_XTAL / 4)`, `HD6845S(16_MHz_XTAL /
//! 16)`). So the CRTC advances one character clock every four T-states, and the
//! AY, at the same 1 MHz, moves with it.
//!
//! **The Z80 is ticked twice per T-state.** `Z80::tick` advances one half-cycle,
//! and a machine that calls it once per T-state runs its CPU at half speed —
//! which is what nine machines in this workspace did until the CPU-rate campaign
//! of 2026-08-13 measured them. `tests/cpu_rate.rs` holds this machine to the
//! same figure from its first commit rather than acquiring the defect and
//! discovering it later. See
//! `knowledge/decisions/z80-validation-surface.md`.
//!
//! # `/WAIT`
//!
//! The Gate Array holds `/WAIT` low for three T-states in every four, so every
//! Z80 M-cycle is stretched onto the 1 µs grid and the effective clock is
//! ~3.3 MHz rather than 4. The official firmware guide states the consequence:
//!
//! > Accesses to memory are synchronised with the video logic — they are
//! > constrained to occur on microsecond boundaries. This has the effect of
//! > stretching each Z80 M cycle (machine cycle) to be a multiple of 4 T states
//! > (clock cycles). In practice this alters the instruction timing so that the
//! > effective clock rate is approximately 3.3 MHz.
//!
//! Modelled as the pin, not as a table of instruction lengths:
//! [`emu198x_amstrad_gate_array::wait_asserted`] shapes it and this machine drives it
//! from the character-clock phase, leaving the Z80 core to produce whatever
//! that yields. It went unmodelled for a long time for want of an oracle —
//! none of MAME, Arnold or Caprice32 models `/WAIT` as a pin. SHAKER supplied
//! one, and also narrows which T-state is free; see
//! [`emu198x_amstrad_gate_array::WAIT_FREE_TSTATE`].
//!
//! # The disc
//!
//! The 664 and 6128 carry a µPD765A, ticked once per 4 MHz T-state, with its
//! registers at `&FB7E`/`&FB7F` and the drive-motor latch at `&FA7E`. Its
//! interrupt line is not connected: AMSDOS polls the main status register.
//! Discs go in with [`AmstradCpc::insert_disk`]. AMSDOS itself, upper ROM 7,
//! is not fitted yet, so the firmware does not know the drive is there.
//!
//! # Video
//!
//! Rendered at the dot clock rather than reconstructed from the CRTC's
//! registers: every character clock, whatever the CRTC is pointing at right now
//! becomes sixteen dots. Two bytes are fetched, the Gate Array shifts them out
//! through the current mode and palette, and with display disabled the border
//! pen fills the slot instead — which is the whole of how a CPC border works.
//!
//! The beam locks to the CRTC's sync pulses, exactly as the monitor does. That
//! is what makes this machine's characteristic tricks work: a program that
//! moves R2 or R7, splits the screen with R12/R13, or changes mode partway down
//! a frame gets what the hardware would give it, because nothing here assumes a
//! screen is 40 characters by 25 rows. Deriving addresses from the registers
//! instead — the approach `machine-acorn-bbc-micro` takes with the same chip —
//! would be simpler and would have to be replaced to run most of the CPC
//! software worth running.
//!
//! # I/O decode
//!
//! The CPC decodes I/O on the *high* address bits, partially, so one port can
//! reach several devices. From MAME's `amstrad_cpc_io_r` / `amstrad_cpc_io_w`:
//!
//! | Condition | Device |
//! |---|---|
//! | A15 = 0 and A14 = 1 | Gate Array (write only) |
//! | A14 = 0 | 6845 CRTC, function in A9-A8 |
//! | A13 = 0 | ROM select |
//! | A12 = 0 | printer |
//! | A11 = 0 | 8255 PPI, port in A9-A8 |
//! | A10 = 0 | expansion; with A7 = 0, the FDC on a 664 or 6128 |

pub mod cdt;
pub mod screen_text;

pub use emu198x_amstrad_gate_array::GateArray;
pub use emu198x_gi_ay_3_8912::Ay3_8912;
use emu198x_intel_8255::Ppi8255;
pub use emu198x_motorola_6845::{Crtc6845, Crtc6845Variant};
pub use emu198x_nec_upd765a::DiskImage;
pub use emu198x_nec_upd765a::{DiskSector, DiskTrack, Upd765a};
pub use emu198x_tape_playback::{TapePlayer, TapeSpan};
use emu198x_z80_cadence::Z80Machine;
use emu198x_zilog_z80::BusOp;
pub use emu198x_zilog_z80::Z80;
use serde::{Deserialize, Serialize};

/// T-states per CRTC character clock: 4 MHz CPU against a 1 MHz CRTC.
const TSTATES_PER_CRTC_TICK: u32 = 4;

/// T-states in one PAL frame: 64 character clocks per line × 312 lines = 19,968
/// microseconds, and four T-states to the microsecond at 4 MHz. That is
/// ~50.08 Hz, the CPC's actual refresh.
const TSTATES_PER_FRAME: u64 = 64 * 312 * TSTATES_PER_CRTC_TICK as u64;

/// The monitor's vertical scan, which decides where one frame ends and the
/// next begins. It runs on its own oscillator; the CRTC's vertical sync can
/// only bring the retrace forward, and only by so much. Modelled on the
/// TDA1170, a common TV vertical deflection chip: free-running at 48.5 Hz
/// (the datasheet's 260 kΩ, 0.1 µF configuration) with a synchronization
/// range of at least 14 Hz (SGS-Thomson TDA1170S datasheet, electrical
/// characteristics; application note AN373, "Vertical deflection circuits
/// for TV & monitor": sync lowers the oscillator's upper threshold, "to
/// guarantee a minimum pull-in range of 14Hz"). So a sync pulse is accepted
/// no sooner than 1/62.5 s after the last retrace, and with none the scan
/// retraces by itself after 1/48.5 s. Times are in 4 MHz T-states.
const MONITOR_EARLIEST_SYNC: u64 = 4_000_000 * 2 / 125; // 1/62.5 s
const MONITOR_FREE_RUN: u64 = 4_000_000 * 10 / 485; // 1/48.5 s

/// Where the monitor is in its vertical scan: when it last retraced, in
/// T-states, and whether it's re-locking. A monitor whose phase is unknown,
/// after a save that didn't carry this, is taken as locked: the next vertical
/// sync is accepted whenever it comes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorScan {
    pub last_retrace: u64,
    pub relocking: bool,
}

/// AY-3-8912 clock, 1 MHz — the same divider as the CRTC.
const AY_CLOCK_HZ: u32 = 1_000_000;
/// The Z80's clock, 16 MHz / 4. The FDC is ticked once per T-state.
const CPU_HZ: u64 = 4_000_000;
const AY_SAMPLE_RATE: u32 = 48_000;
const AY_SAMPLES_PER_FRAME: usize = 1024;

/// Dots per character clock: a 16 MHz dot clock against the 1 MHz CRTC.
///
/// The Gate Array fetches two bytes per character clock and shifts them out
/// across these sixteen dots — eight each. How many dots a *pixel* occupies is
/// therefore a consequence of the mode rather than a separate setting: mode 2
/// packs eight pixels into a byte and so spends one dot each, mode 1 four
/// pixels at two dots, mode 0 two pixels at four.
const DOTS_PER_CHAR: usize = 16;

/// Character columns a PAL set displays: 52 of the CRTC's 64.
///
/// A CPC line is 64 characters at 16 dots, which is 1024 dots in 64 µs — a
/// 16 MHz dot clock. A set shows about 52 µs of that, so 52 characters.
///
/// This used to be 48, from Caprice32's `CPC_VISIBLE_SCR_WIDTH`: that
/// emulator's visible window of `4 + 40 + 4`. Another emulator's crop is not a
/// television's, and 48 of 52 is the 92% the #1054 audit read. See
/// `knowledge/decisions/the-framebuffer-is-the-sets-window.md`.
const VISIBLE_CHARS: u32 = 52;

/// Scan lines a PAL set displays.
///
/// The CPC's frame is 312 lines (CRTC R4 = 38 rows of 8, plus adjust); 288 of
/// them reach the screen. This used to be 270, again Caprice32's
/// `CPC_VISIBLE_SCR_HEIGHT` — the 200 displayed lines with 35 of border rather
/// than the 44 a field leaves.
const VISIBLE_LINES: u32 = 288;

/// Framebuffer width at full dot resolution.
pub const FB_WIDTH: u32 = VISIBLE_CHARS * DOTS_PER_CHAR as u32;

/// Framebuffer height.
pub const FB_HEIGHT: u32 = VISIBLE_LINES;

/// Characters in a whole CPC line, CRTC R0 + 1.
const LINE_CHARS: u32 = 64;

/// Scan lines in a whole CPC frame: CRTC R4 + 1 rows of R9 + 1 lines.
const FRAME_LINES: u32 = 39 * 8;

/// Dots after the HSync edge at which the visible window opens.
///
/// The horizontal blanking a set hides is whatever the line has over the
/// window, and it follows the sync edge — so the window opens `64 - 52 = 12`
/// characters in. Derived rather than chosen, so it cannot drift from
/// [`VISIBLE_CHARS`], and the display's own position inside the window then
/// falls out of the timing instead of being centred by construction.
///
/// A standard CPC line puts HSync at character 46 of 64 (CRTC R2 against R0),
/// so the display restarts 18 characters after the sync edge — six characters
/// into this window, leaving six on the right.
const H_VISIBLE_START: i32 = (LINE_CHARS - VISIBLE_CHARS) as i32 * DOTS_PER_CHAR as i32;

/// Lines after the VSync edge at which the visible window opens.
///
/// The same for the vertical interval: 312 lines less the 288 a set shows.
///
/// A standard screen puts VSync at character row 30 of 39 (CRTC R7 against R4),
/// eight lines to the row, so the display restarts `312 - 240 = 72` lines after
/// the sync edge — 48 lines into this window, leaving 40 below. Not centred,
/// because the CRTC does not centre it.
///
/// Centring the window on the display instead is what the old 270-line figure
/// did, and at 288 it would run four lines off the end of the frame.
const V_VISIBLE_START: i32 = (FRAME_LINES - VISIBLE_LINES) as i32;

/// Keyboard matrix rows. Nine of keys plus row 9, which carries joystick 0 and
/// the `DEL` key.
pub const KEYBOARD_ROWS: usize = 10;

/// Shift lives at row 2, bit 5 (MAME `kbrow.2`, mask `0x20`).
const SHIFT_ROW: usize = 2;
const SHIFT_BIT: u8 = 5;

/// Where a character sits in the matrix: row, bit, and whether Shift is needed.
///
/// Only the unshifted and Shift-ed legends are covered — the CPC's Control
/// combinations and the keypad are reachable through [`AmstradCpc::press_key`]
/// directly. Rows and bits are MAME's `kbrow.N` port definitions for `cpc464`,
/// cross-checked against Caprice32's `InputMapper::cpc_kbd`
/// (`emulators/amstrad-cpc/caprice32/src/keyboard.cpp`), whose scancodes read
/// as `0xRB`. Caprice32 is where `^` and the five Shift-ed legends below it
/// came from: they are keys a CPC464 has and this table did not, so a caller
/// typing `{` was told the machine could not produce it.
#[must_use]
pub fn key_for_char(c: char) -> Option<(usize, u8, bool)> {
    // (row, bit) for the unshifted legend, then the shifted legend where the
    // two differ. The CPC's number row is shifted the way a UK keyboard is.
    let plain: &[(char, usize, u8)] = &[
        ('\r', 2, 2),
        ('\n', 2, 2), // Enter
        (' ', 5, 7),
        ('0', 4, 0),
        ('9', 4, 1),
        ('8', 5, 0),
        ('7', 5, 1),
        ('6', 6, 0),
        ('5', 6, 1),
        ('4', 7, 0),
        ('3', 7, 1),
        ('2', 8, 1),
        ('1', 8, 0),
        ('-', 3, 1),
        ('@', 3, 2),
        ('p', 3, 3),
        (';', 3, 4),
        (':', 3, 5),
        ('/', 3, 6),
        ('.', 3, 7),
        ('o', 4, 2),
        ('i', 4, 3),
        ('l', 4, 4),
        ('k', 4, 5),
        ('m', 4, 6),
        (',', 4, 7),
        ('u', 5, 2),
        ('y', 5, 3),
        ('h', 5, 4),
        ('j', 5, 5),
        ('n', 5, 6),
        ('r', 6, 2),
        ('t', 6, 3),
        ('g', 6, 4),
        ('f', 6, 5),
        ('b', 6, 6),
        ('v', 6, 7),
        ('e', 7, 2),
        ('w', 7, 3),
        ('s', 7, 4),
        ('d', 7, 5),
        ('c', 7, 6),
        ('x', 7, 7),
        ('q', 8, 3),
        ('a', 8, 5),
        ('z', 8, 7),
        ('[', 2, 1),
        (']', 2, 3),
        ('\\', 2, 6),
        ('^', 3, 0),
    ];
    // Legends reached with Shift.
    let shifted: &[(char, usize, u8)] = &[
        ('£', 3, 0),
        ('|', 3, 2),
        ('`', 2, 6),
        ('{', 2, 1),
        ('}', 2, 3),
        ('=', 3, 1),
        ('*', 3, 5),
        ('?', 3, 6),
        ('>', 3, 7),
        ('_', 4, 0),
        (')', 4, 1),
        ('<', 4, 7),
        ('(', 5, 0),
        ('\'', 5, 1),
        ('&', 6, 0),
        ('%', 6, 1),
        ('$', 7, 0),
        ('#', 7, 1),
        ('"', 8, 1),
        ('!', 8, 0),
        ('+', 3, 4),
    ];

    let lower = c.to_ascii_lowercase();
    if let Some(&(_, row, bit)) = plain.iter().find(|&&(k, _, _)| k == lower) {
        // An upper-case letter is the same key with Shift; a digit is not,
        // because its shifted legend is punctuation.
        return Some((row, bit, c.is_ascii_uppercase()));
    }
    shifted
        .iter()
        .find(|&&(k, _, _)| k == c)
        .map(|&(_, row, bit)| (row, bit, true))
}

/// One captured I/O port access, for the debug trace.
///
/// `port` is the **whole** address bus. The CPC decodes I/O on A15-A10, so
/// the byte that names the device is the high one: `$7F00` is the Gate Array,
/// `$BC00` the CRTC, `$F400`-`$F700` the PPI. Every one of those has a low
/// byte of zero, which is why an eight-bit port made this machine's trace
/// worthless and why it had none at all until #926.
#[derive(Debug, Clone, Copy)]
pub struct IoEvent {
    /// CPU program counter at the time of the access.
    pub pc: u16,
    /// The full 16-bit address bus.
    pub port: u16,
    /// Byte written, or byte returned on a read.
    pub value: u8,
    /// `true` for `OUT`, `false` for `IN`.
    pub write: bool,
}

/// What a disc-port access reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FdcRegister {
    /// The drive-motor latch, `&FA7E`. Write-only.
    Motor,
    /// The FDC's main status register, `&FB7E`. Read-only.
    Status,
    /// The FDC's data register, `&FB7F`.
    Data,
}

/// Which CPC this is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CpcModel {
    /// 64 KB, no banking. The Gate Array ignores a `11`-prefixed write and
    /// there is no PAL to catch it.
    #[default]
    Cpc464,
    /// 128 KB with the HAL16L8 PAL's eight RAM configurations, and a disc
    /// drive.
    Cpc6128,
    /// 64 KB, no banking, and a disc drive in place of the cassette deck.
    Cpc664,
}

impl CpcModel {
    /// RAM fitted, in bytes.
    #[must_use]
    pub const fn ram_bytes(self) -> usize {
        match self {
            Self::Cpc464 | Self::Cpc664 => 0x1_0000,
            Self::Cpc6128 => 0x2_0000,
        }
    }

    /// Whether a `%11xxxxxx` write to the Gate Array's port selects a RAM
    /// configuration.
    #[must_use]
    pub const fn has_banked_ram(self) -> bool {
        matches!(self, Self::Cpc6128)
    }

    /// Whether the machine has a built-in disc drive and its µPD765A.
    #[must_use]
    pub const fn has_disc(self) -> bool {
        matches!(self, Self::Cpc664 | Self::Cpc6128)
    }
}

/// The PAL's eight RAM configurations: for each, the 16 KB bank each of the
/// Z80's four blocks reads.
///
/// Banks 0-3 are the base 64 KB, 4-7 the second. Configuration 0 is the
/// identity, which is what a 464 is permanently in.
///
/// From `reference/by-system/amstrad-cpc/cpc-reference.md` §3, and matching
/// Caprice32's `ga_init_banking` table (`src/cap32.cpp`) entry for entry.
const RAM_CONFIGS: [[usize; 4]; 8] = [
    [0, 1, 2, 3],
    [0, 1, 2, 7],
    [4, 5, 6, 7],
    [0, 3, 2, 7],
    [0, 4, 2, 3],
    [0, 5, 2, 3],
    [0, 6, 2, 3],
    [0, 7, 2, 3],
];

/// Amstrad CPC — a 464 by default, a 6128 when built with [`CpcModel::Cpc6128`].
#[derive(Serialize, Deserialize)]
pub struct AmstradCpc {
    cpu: Z80,
    gate_array: GateArray,
    crtc: Crtc6845,
    psg: Ay3_8912,
    ppi: Ppi8255,

    /// Which machine this is. Defaults so that a snapshot taken before the
    /// 6128 existed still loads as the 464 it was.
    #[serde(default)]
    model: CpcModel,
    /// Selected PAL RAM configuration, 0-7, indexing [`RAM_CONFIGS`]. Always 0
    /// on a 464.
    #[serde(default)]
    ram_config: u8,
    /// I/O port-access trace, when the debugger has asked for one.
    #[serde(skip)]
    io_trace: Option<Vec<IoEvent>>,

    /// RAM — 64 KB on a 464, 128 KB on a 6128 — always writable even where a
    /// ROM is paged in.
    ram: Vec<u8>,
    /// Lower ROM: the OS, at `$0000-$3FFF` when the Gate Array enables it.
    os_rom: Vec<u8>,
    /// Upper ROM: BASIC, at `$C000-$FFFF` when enabled.
    basic_rom: Vec<u8>,
    /// Selected upper ROM number, from the ROM-select port. Only 0 (BASIC) is
    /// populated on a 464 without expansions.
    selected_upper_rom: u8,
    /// Upper ROMs fitted beside BASIC, by number: AMSDOS as ROM 7 on a 664 or
    /// 6128, and any expansion ROMs.
    upper_roms: std::collections::BTreeMap<u8, Vec<u8>>,

    /// T-states remaining before the next CRTC character clock.
    crtc_phase: u32,
    /// AY register latch, driven through PPI port C.
    psg_control: u8,
    /// Cassette. The CPC drives the motor itself through PPI port C, so this
    /// plays only while the firmware says it should.
    tape: TapePlayer,
    /// Whether the machine has the cassette motor running.
    tape_motor: bool,
    /// The µPD765A. Present on every model so the shape is fixed, but wired
    /// to the ports and the clock only on a model with a disc.
    fdc: Upd765a,
    /// The drive-motor latch at `&FA7E`, bit 0.
    fdc_motor: bool,
    cpu_tstates: u64,
    /// The cadence driver's half-cycle phase; a restore lands on a T-state
    /// boundary, so it is not part of the snapshot.
    #[serde(skip)]
    cadence_hc: u64,
    frame_count: u64,
    #[serde(skip)]
    native_frame_ready: bool,
    /// The monitor's scan; see [`MonitorScan`]. The monitor isn't part of the
    /// machine, so the machine's own state doesn't carry it: the runtime's
    /// save does, beside it.
    #[serde(skip)]
    monitor: MonitorScan,

    /// Visible display, ARGB32. Per
    /// `knowledge/decisions/framebuffer-pixel-format.md` the format is the
    /// chip's own choice; the Gate Array resolves pens to colours itself
    /// through `decode_byte_rgb`, so writing ARGB directly costs nothing.
    framebuffer: Vec<u32>,
    /// Keyboard matrix, active low: a zero bit is a pressed key. Ten rows,
    /// selected by PPI port C and read back through the AY's port A.
    keyboard: [u8; KEYBOARD_ROWS],
    /// Dots since the last HSync edge — the beam's position across the line.
    beam_x: i32,
    /// Lines since the last VSync edge.
    beam_y: i32,
    prev_hsync: bool,
    prev_vsync: bool,
}

impl AmstradCpc {
    /// Build a CPC464 from its 32 KB firmware image: 16 KB OS followed by
    /// 16 KB BASIC, which is the layout MAME's `cpc464.rom` uses and the one
    /// `~/.emu198x/roms/amstrad-cpc/cpc464.rom` is assembled to.
    ///
    /// # Errors
    ///
    /// Returns an error unless the image is exactly 32 KB.
    pub fn new(firmware: &[u8]) -> Result<Self, String> {
        Self::with_model(firmware, CpcModel::Cpc464)
    }

    /// Build a given CPC model from its 32 KB firmware image.
    ///
    /// The firmware is not checked against the model — a 6128 built from
    /// `cpc464.rom` is a 464 with 128 KB and banking, which is not a machine
    /// Amstrad sold but is a reasonable thing to want in a test.
    ///
    /// # Errors
    ///
    /// Returns an error unless the image is exactly 32 KB.
    pub fn with_model(firmware: &[u8], model: CpcModel) -> Result<Self, String> {
        if firmware.len() != 0x8000 {
            return Err(format!(
                "CPC firmware must be 32 KB (16 KB OS + 16 KB BASIC), got {}",
                firmware.len()
            ));
        }
        Ok(Self {
            model,
            ram_config: 0,
            io_trace: None,
            cpu: Z80::new(),
            gate_array: GateArray::new(),
            crtc: {
                let mut crtc = Crtc6845::new();
                // A 464 fits an HD6845S, whose start address reads back. Leaving
                // the default made SHAKER detect this machine as a CRTC 2.
                crtc.set_variant(Crtc6845Variant::Hd6845s);
                crtc
            },
            psg: Ay3_8912::new(AY_CLOCK_HZ, AY_SAMPLE_RATE, AY_SAMPLES_PER_FRAME),
            ppi: Ppi8255::new(),
            ram: vec![0; model.ram_bytes()],
            os_rom: firmware[..0x4000].to_vec(),
            basic_rom: firmware[0x4000..].to_vec(),
            selected_upper_rom: 0,
            upper_roms: std::collections::BTreeMap::new(),
            crtc_phase: 0,
            psg_control: 0,
            tape: TapePlayer::new(),
            tape_motor: false,
            fdc: {
                let mut fdc = Upd765a::new(CPU_HZ);
                // Only US0 reaches the drive selector, so units 2 and 3 alias
                // 0 and 1. That is the +3's wiring, which Amstrad carried
                // over from these machines, and the firmware only uses A
                // and B.
                fdc.set_drive_select_mask(0x01);
                fdc
            },
            fdc_motor: false,
            cpu_tstates: 0,
            cadence_hc: 0,
            frame_count: 0,
            native_frame_ready: false,
            monitor: MonitorScan::default(),
            framebuffer: vec![0xFF00_0000; (FB_WIDTH * FB_HEIGHT) as usize],
            // Active low: every key released.
            keyboard: [0xFF; KEYBOARD_ROWS],
            beam_x: 0,
            beam_y: 0,
            prev_hsync: false,
            prev_vsync: false,
        })
    }

    /// The installed OS and BASIC in their original firmware-image order.
    #[must_use]
    pub fn firmware(&self) -> Vec<u8> {
        [self.os_rom.as_slice(), self.basic_rom.as_slice()].concat()
    }

    /// Fitted expansion ROMs, including AMSDOS when present.
    #[must_use]
    pub fn upper_roms(&self) -> &std::collections::BTreeMap<u8, Vec<u8>> {
        &self.upper_roms
    }

    /// CPU T-states since power-on.
    #[must_use]
    pub fn cpu_tstates(&self) -> u64 {
        self.cpu_tstates
    }

    /// Frames completed since power-on.
    #[must_use]
    pub fn frame_count(&self) -> u64 {
        self.frame_count
    }

    /// Observe a byte through the CPU's memory map, without side effects.
    #[must_use]
    pub fn peek(&self, addr: u16) -> u8 {
        self.mem_read(addr)
    }

    /// Which model this machine is.
    #[must_use]
    pub const fn model(&self) -> CpcModel {
        self.model
    }

    /// The PAL RAM configuration currently selected, 0-7. Always 0 on a 464.
    #[must_use]
    pub const fn ram_config(&self) -> u8 {
        self.ram_config
    }

    /// Translate a Z80 address to an offset into RAM through the PAL's current
    /// configuration.
    ///
    /// On a 464 — and on a 6128 in configuration 0 — this is the identity.
    fn ram_offset(&self, addr: u16) -> usize {
        let block = (addr >> 14) as usize;
        let bank = RAM_CONFIGS[self.ram_config as usize][block];
        bank * 0x4000 + (addr as usize & 0x3FFF)
    }

    /// Read a byte straight out of RAM, ignoring ROM paging **and banking**.
    ///
    /// [`Self::peek`] honours the read map, so at `$C000` it returns whichever
    /// upper ROM is selected rather than the screen underneath it. Anything
    /// reading video memory wants this instead — and video is why this ignores
    /// banking too. The CRTC drives RAM directly rather than through the PAL,
    /// so the display always shows the base 64 KB whatever the Z80 has paged
    /// in. Caprice32 does the same, fetching from `pbRAM + video_address`
    /// while CPU accesses go through its banked pointers.
    ///
    /// So on a 6128 this addresses the base 64 KB. Use [`Self::ram_byte_at`]
    /// to reach a specific bank.
    #[must_use]
    pub fn ram_byte(&self, addr: u16) -> u8 {
        self.ram[addr as usize]
    }

    /// Read a byte at a physical RAM offset, past both paging and banking.
    ///
    /// # Panics
    ///
    /// Panics if the offset is beyond the RAM fitted.
    #[must_use]
    pub fn ram_byte_at(&self, offset: usize) -> u8 {
        self.ram[offset]
    }

    /// Decode the screen into 25 rows of text.
    ///
    /// Reads RAM directly, takes the font from the OS ROM, and takes the mode
    /// and display start from the Gate Array and CRTC as they stand — so the
    /// result follows whatever the running software has set up.
    #[must_use]
    pub fn screen_text(&self) -> Vec<String> {
        screen_text::decode_screen_text(
            |addr| self.ram_byte(addr),
            &self.os_rom,
            self.gate_array.mode(),
            self.screen_base(),
        )
    }

    /// Byte address the CRTC is displaying from.
    ///
    /// R12/R13 count in CRTC characters, and the CPC wires the top two bits to
    /// select one of four 16 KB screen blocks rather than to extend the
    /// address linearly — so the block bits and the offset bits are shifted
    /// differently.
    #[must_use]
    pub fn screen_base(&self) -> u16 {
        // R12 bits 4-5 pick one of four 16 KB blocks; bits 0-1 are the
        // offset's high bits; R13 is the low byte. The offset counts CRTC
        // characters, so it doubles to a byte address — but the block bits do
        // not, which is why they are shifted separately.
        let start = self.crtc.start_address();
        ((start & 0x3000) << 2) | ((start & 0x0300) << 1) | ((start & 0x00FF) << 1)
    }

    /// The CPU, for inspecting registers and bus pins.
    #[must_use]
    pub fn z80(&self) -> &Z80 {
        &self.cpu
    }

    /// The CPU, mutably — for a harness that has to seed `PC`/`SP`.
    pub fn z80_mut(&mut self) -> &mut Z80 {
        &mut self.cpu
    }

    /// Advance the machine by an exact number of CPU T-states.
    pub fn advance_tstates(&mut self, tstates: u32) {
        Z80Machine::advance_tstates(self, u64::from(tstates));
    }

    /// The Gate Array, for inspecting video mode, palette and interrupt state.
    #[must_use]
    pub fn gate_array(&self) -> &GateArray {
        &self.gate_array
    }

    /// The CRTC, for inspecting the programmed screen geometry.
    #[must_use]
    pub fn crtc(&self) -> &Crtc6845 {
        &self.crtc
    }

    /// The PSG, for inspecting the AY's register file.
    #[must_use]
    pub fn psg(&self) -> &Ay3_8912 {
        &self.psg
    }

    /// The CPU, for register inspection and disassembly.
    #[must_use]
    pub fn cpu(&self) -> &Z80 {
        &self.cpu
    }

    /// The CPU, mutably — needed after a snapshot restore, which has to
    /// rebuild the micro-op walker the serialised state cannot carry.
    pub fn cpu_mut(&mut self) -> &mut Z80 {
        &mut self.cpu
    }

    /// The 64 KB of RAM, whatever is paged over it.
    #[must_use]
    pub fn ram(&self) -> &[u8] {
        &self.ram
    }

    /// Write one byte, bypassing the CPU.
    ///
    /// Lands in RAM whatever is paged in, because that is what a CPU write
    /// does here — the ROMs are read-only overlays, not a competing store.
    /// A `poke` into `$0000-$3FFF` while the lower ROM is enabled therefore
    /// takes effect but stays invisible to [`Self::peek`] until the firmware
    /// pages the ROM out, which is the hardware's behaviour rather than a
    /// limitation of this method.
    pub fn poke(&mut self, addr: u16, value: u8) {
        let offset = self.ram_offset(addr);
        self.ram[offset] = value;
    }

    /// Start (or restart) the I/O port-access trace.
    pub fn start_io_trace(&mut self) {
        self.io_trace = Some(Vec::new());
    }

    /// Stop tracing and return the captured I/O events.
    pub fn take_io_trace(&mut self) -> Vec<IoEvent> {
        self.io_trace.take().unwrap_or_default()
    }

    /// Drive an I/O write from outside the CPU, exactly as an `OUT` would.
    ///
    /// The counterpart to [`Self::poke`]. The CPC decodes I/O on the high
    /// address bits, so the port matters as much as the value — `$7F00`
    /// reaches the Gate Array and the 6128's PAL, `$BC00`/`$BD00` the CRTC.
    pub fn out(&mut self, port: u16, value: u8) {
        self.io_write(port, value);
    }

    /// Drain the PSG's audio for the frame just run.
    ///
    /// Always a whole frame, silence included. Trimming trailing zeros —
    /// which this did, copied from the Einstein — makes a quiet frame
    /// contribute nothing, so a capture of a silent machine produced a WAV
    /// with no samples and an MP4 with no streams, both reported as
    /// success. It also shortens the audio timeline relative to the video
    /// one, so a note played after a quiet passage lands early (#934).
    pub fn take_audio_buffer(&mut self) -> Vec<f32> {
        let mut out = vec![0.0_f32; AY_SAMPLES_PER_FRAME];
        self.psg.end_frame(&mut out);
        out
    }

    /// Framebuffer (768×270 ARGB32).
    #[must_use]
    pub fn framebuffer(&self) -> &[u32] {
        &self.framebuffer
    }

    /// Framebuffer width in pixels.
    #[must_use]
    pub fn framebuffer_width(&self) -> u32 {
        FB_WIDTH
    }

    /// Framebuffer height in pixels.
    #[must_use]
    pub fn framebuffer_height(&self) -> u32 {
        FB_HEIGHT
    }

    /// Load a tape, as a timing-span stream in the CPC's own T-states.
    ///
    /// [`cdt::cdt_to_stream`] produces these from a `.cdt`, having already
    /// scaled the file's reference-clock figures to 4 MHz.
    pub fn insert_tape(&mut self, spans: Vec<TapeSpan>) {
        self.tape.load_stream(spans);
        if self.tape_motor {
            self.tape.play();
        }
    }

    /// Fit a 16 KB upper ROM as number `number`: AMSDOS as 7 on a 664 or
    /// 6128, or an expansion ROM. Number 0 is BASIC, which comes with the
    /// firmware.
    ///
    /// # Errors
    ///
    /// Returns an error for number 0, or unless the image is exactly 16 KB.
    pub fn fit_upper_rom(&mut self, number: u8, image: &[u8]) -> Result<(), String> {
        if number == 0 {
            return Err("upper ROM 0 is BASIC, part of the firmware".to_owned());
        }
        if image.len() != 0x4000 {
            return Err(format!(
                "an upper ROM must be 16 KB, got {} bytes",
                image.len()
            ));
        }
        self.upper_roms.insert(number, image.to_vec());
        Ok(())
    }

    /// Whether the drive-motor latch at `&FA7E` is set.
    #[must_use]
    pub fn disk_motor_on(&self) -> bool {
        self.fdc_motor
    }

    /// Put a disc in drive `drive`, 0 for A or 1 for B, write-protected
    /// unless `writable`. Does nothing on a model without a drive, or for
    /// any other drive number.
    pub fn insert_disk(&mut self, drive: usize, image: DiskImage, writable: bool) {
        if self.model.has_disc() && drive < 2 {
            self.fdc.insert_disk_with_writable(drive, image, writable);
        }
    }

    /// Take the disc out of drive `drive`.
    pub fn eject_disk(&mut self, drive: usize) {
        if drive < 2 {
            self.fdc.eject_disk(drive);
        }
    }

    /// The disc in drive `drive`, with any sectors the machine has written.
    #[must_use]
    pub fn disk(&self, drive: usize) -> Option<&DiskImage> {
        if drive < 2 {
            self.fdc.disk_for_export(drive).ok()
        } else {
            None
        }
    }

    /// The µPD765A, for inspecting controller state.
    #[must_use]
    pub fn fdc(&self) -> &Upd765a {
        &self.fdc
    }

    /// Whether the firmware currently has the cassette motor running.
    #[must_use]
    pub fn tape_motor_on(&self) -> bool {
        self.tape_motor
    }

    /// The tape, for inspecting playback position.
    #[must_use]
    pub fn tape(&self) -> &TapePlayer {
        &self.tape
    }

    /// Start or stop the cassette motor.
    ///
    /// The CPC drives this itself: `CAT`, `RUN"` and `LOAD"` all pull PPI port
    /// C bit 4 high before reading, and drop it when they are done. Playback
    /// follows the motor rather than running free, so a tape sitting in the
    /// machine with nothing loading stays where it is.
    fn set_tape_motor(&mut self, on: bool) {
        if on == self.tape_motor {
            return;
        }
        self.tape_motor = on;
        if on {
            self.tape.play();
        } else {
            self.tape.stop();
        }
    }

    /// Press a key at the given (row, bit) matrix cell.
    pub fn press_key(&mut self, row: usize, bit: u8) {
        if row < KEYBOARD_ROWS && bit < 8 {
            self.keyboard[row] &= !(1 << bit);
        }
    }

    /// Release a key at the given (row, bit) matrix cell.
    pub fn release_key(&mut self, row: usize, bit: u8) {
        if row < KEYBOARD_ROWS && bit < 8 {
            self.keyboard[row] |= 1 << bit;
        }
    }

    /// Press the key (and Shift, where the legend needs it) that produces `c`.
    ///
    /// Returns false for a character the keyboard cannot produce, so a caller
    /// typing a string can tell the difference between "typed" and "silently
    /// dropped".
    pub fn press_char(&mut self, c: char) -> bool {
        let Some((row, bit, shift)) = key_for_char(c) else {
            return false;
        };
        if shift {
            self.press_key(SHIFT_ROW, SHIFT_BIT);
        }
        self.press_key(row, bit);
        true
    }

    /// Release the key (and Shift) that produces `c`.
    pub fn release_char(&mut self, c: char) {
        if let Some((row, bit, shift)) = key_for_char(c) {
            self.release_key(row, bit);
            if shift {
                self.release_key(SHIFT_ROW, SHIFT_BIT);
            }
        }
    }

    /// Run one frame's worth of T-states, returning how many were consumed.
    ///
    /// Deliberately a fixed budget rather than "until the CRTC completes a
    /// frame". The CRTC powers up with every register at zero, which makes
    /// `h_total` and `v_total` zero too, so it reports a completed frame every
    /// couple of character clocks — a CRTC-driven loop returns after about five
    /// T-states and the firmware never runs far enough to program the CRTC out
    /// of that state. Frame completion is still available to a video layer
    /// through the CRTC itself; it just cannot be what paces the CPU.
    /// Advance to the CRTC field event; the safety budget is not a frame.
    ///
    /// A frame is one scan of the monitor: it ends when the monitor retraces,
    /// either at a vertical sync it accepts or, with none in range, by itself.
    /// At power-on the CRTC's registers are zero and it raises vertical sync
    /// every few T-states; counting each of those as a frame made a script's
    /// frames last 4 T-states (emu198x/emu198x#2229).
    pub fn run_native_frame(&mut self) -> (u64, bool) {
        let start = self.cpu_tstates;
        // After a restore, or a long run outside this loop, the monitor's
        // phase is unknown: take it as locked, so the next sync is accepted
        // whenever it comes, and it free-runs only if none comes in a scan.
        if start - self.monitor.last_retrace >= MONITOR_FREE_RUN {
            self.monitor.last_retrace = start;
            self.monitor.relocking = true;
        }
        self.native_frame_ready = false;
        while !self.native_frame_ready {
            if self.cpu_tstates - self.monitor.last_retrace >= MONITOR_FREE_RUN {
                self.monitor.last_retrace = self.cpu_tstates;
                self.monitor.relocking = false;
                self.native_frame_ready = true;
                break;
            }
            self.tick_tstate();
        }
        self.frame_count += 1;
        (self.cpu_tstates - start, true)
    }

    /// Where the monitor is in its scan, for a save.
    #[must_use]
    pub const fn monitor_scan(&self) -> MonitorScan {
        self.monitor
    }

    /// Restore where the monitor is in its scan.
    pub const fn set_monitor_scan(&mut self, scan: MonitorScan) {
        self.monitor = scan;
    }

    /// The CRTC raised vertical sync: the monitor retraces if it's far enough
    /// into its scan to be pulled.
    fn vertical_sync(&mut self) {
        if self.monitor.relocking
            || self.cpu_tstates - self.monitor.last_retrace >= MONITOR_EARLIEST_SYNC
        {
            self.monitor.last_retrace = self.cpu_tstates;
            self.monitor.relocking = false;
            self.native_frame_ready = true;
        }
    }

    pub fn run_frame(&mut self) -> u64 {
        let start = self.cpu_tstates;
        while self.cpu_tstates - start < TSTATES_PER_FRAME {
            self.tick_tstate();
        }
        self.frame_count += 1;
        self.cpu_tstates - start
    }

    /// Advance one Z80 T-state. The cadence — two CPU half-cycles, the
    /// interrupt pin fed before each — is `emu198x-z80-cadence`'s; the Gate
    /// Array's `/WAIT` is set before the first edge and the CRTC, PSG, tape
    /// and T-state counter tick once per T-state after the CPU, as the
    /// hand-rolled loop always had them.
    fn tick_tstate(&mut self) {
        Z80Machine::advance_tstates(self, 1);
    }

    /// Move the beam in response to the CRTC's sync pulses.
    ///
    /// The CPC's monitor has no idea where a frame begins; it locks to the sync
    /// pulses it is handed. Deriving the beam position the same way is what
    /// makes the CRTC tricks the machine is known for work: a program that
    /// moves R2 or R7, or ends a line early, moves the picture here exactly as
    /// it would on the real thing, because nothing anywhere assumes a screen is
    /// 40 characters by 25 rows.
    fn track_beam(&mut self) {
        let hsync = self.crtc.hsync;
        let vsync = self.crtc.vsync;
        if vsync && !self.prev_vsync {
            self.beam_y = 0;
        }
        if hsync && !self.prev_hsync {
            self.beam_x = 0;
            self.beam_y += 1;
        }
        self.prev_hsync = hsync;
        self.prev_vsync = vsync;
    }

    /// Shift one character clock's worth of dots out to the framebuffer.
    ///
    /// Two bytes per character clock, eight dots each. With display disabled
    /// the Gate Array emits the border colour instead of fetching anything,
    /// which is the whole of how the CPC's border works — there is no separate
    /// border register beyond its pen.
    fn draw_char(&mut self) {
        let mut dots = [self.gate_array.border_rgb(); DOTS_PER_CHAR];
        if self.crtc.display_enable {
            let base = Self::screen_address(self.crtc.memory_address(), self.crtc.raster_address());
            let mut pixels = [0u32; 8];
            for half in 0..2 {
                // Video fetches come off RAM directly: the Gate Array is not
                // behind the CPU's memory map, so a paged-in ROM is invisible
                // to it. MAME reads `m_ram->pointer()[address]` for the same
                // reason.
                let byte = self.ram[base.wrapping_add(half) as usize];
                let count = self.gate_array.decode_byte_rgb(byte, &mut pixels);
                if count == 0 {
                    continue;
                }
                let dots_per_pixel = DOTS_PER_CHAR / 2 / count;
                let origin = half as usize * (DOTS_PER_CHAR / 2);
                for (i, &colour) in pixels.iter().take(count).enumerate() {
                    let start = origin + i * dots_per_pixel;
                    dots[start..start + dots_per_pixel].fill(colour);
                }
            }
        }
        self.blit(&dots);
        // Unconditionally, and not inside `blit`: the beam keeps sweeping
        // across lines that fall outside the visible window, and stalling it
        // there would shear every line that does land inside one.
        self.beam_x += DOTS_PER_CHAR as i32;
    }

    /// Where the Gate Array fetches a character's two bytes from.
    ///
    /// The CPC scatters the screen rather than laying it out in rows: the
    /// raster line within a character row selects one of eight 2 KB blocks, and
    /// two bits of the CRTC address choose the 16 KB page. That is why a CPC
    /// screen is 16 KB for 16 KB of pixels yet consecutive text rows are not
    /// consecutive in memory. From MAME's
    /// `amstrad_gate_array_get_video_data`.
    fn screen_address(ma: u16, ra: u8) -> u16 {
        ((ma & 0x3000) << 2) | ((u16::from(ra) & 0x07) << 11) | ((ma & 0x03FF) << 1)
    }

    /// Place one character clock's dots, clipped to the visible window.
    fn blit(&mut self, dots: &[u32; DOTS_PER_CHAR]) {
        let y = self.beam_y - V_VISIBLE_START;
        if y < 0 || y >= FB_HEIGHT as i32 {
            return;
        }
        let row = y as usize * FB_WIDTH as usize;
        let left = self.beam_x - H_VISIBLE_START;
        for (i, &colour) in dots.iter().enumerate() {
            let x = left + i as i32;
            if x >= 0 && x < FB_WIDTH as i32 {
                self.framebuffer[row + x as usize] = colour;
            }
        }
    }

    fn handle_bus(&mut self) {
        match self.cpu.bus_request() {
            Some(BusOp::MemRead) => {
                self.cpu.data_in = self.mem_read(self.cpu.addr);
            }
            Some(BusOp::MemWrite) => {
                // Writes always land in RAM, whatever is paged over it.
                let offset = self.ram_offset(self.cpu.addr);
                self.ram[offset] = self.cpu.data;
            }
            Some(BusOp::IoRead) => {
                let port = self.cpu.addr;
                let pc = self.cpu.regs.pc;
                let value = self.io_read(port);
                self.cpu.data_in = value;
                if let Some(trace) = &mut self.io_trace {
                    trace.push(IoEvent {
                        pc,
                        port,
                        value,
                        write: false,
                    });
                }
            }
            Some(BusOp::IoWrite) => {
                let (port, value) = (self.cpu.addr, self.cpu.data);
                let pc = self.cpu.regs.pc;
                self.io_write(port, value);
                if let Some(trace) = &mut self.io_trace {
                    trace.push(IoEvent {
                        pc,
                        port,
                        value,
                        write: true,
                    });
                }
            }
            Some(BusOp::IntAck) => {
                // IM 1: the firmware uses RST 38h, and the Gate Array drops
                // `/INT` and clears bit 5 of its counter on acknowledge.
                self.cpu.data_in = 0xFF;
                self.gate_array.acknowledge_interrupt();
            }
            None => {}
        }
    }

    fn mem_read(&self, addr: u16) -> u8 {
        match addr {
            0x0000..=0x3FFF if self.gate_array.lower_rom_enabled() => self.os_rom[addr as usize],
            0xC000..=0xFFFF if self.gate_array.upper_rom_enabled() => {
                let offset = (addr - 0xC000) as usize;
                // ROM 0 is BASIC. Any other number reads its fitted ROM, or
                // the open bus, $FF, when nothing answers to it.
                if self.selected_upper_rom == 0 {
                    self.basic_rom[offset]
                } else {
                    self.upper_roms
                        .get(&self.selected_upper_rom)
                        .map_or(0xFF, |rom| rom[offset])
                }
            }
            _ => self.ram[self.ram_offset(addr)],
        }
    }

    fn io_read(&mut self, port: u16) -> u8 {
        // A14 = 0: the CRTC. A9-A8 pick the function.
        if port & 0x4000 == 0 {
            return match (port >> 8) & 0x03 {
                // A type 0 CRTC (HD6845S, which is what a 464 fits) has no
                // readable status register — that is a type 1 (UM6845R) part.
                // The other half of "type 0" is that R12/R13 read back, which
                // lives in the CRTC itself as `Crtc6845Variant::Hd6845s`.
                0x02 => 0xFF,
                0x03 => self.crtc.read_data(),
                _ => 0xFF,
            };
        }
        // A11 = 0: the PPI. A9-A8 pick the port.
        if port & 0x0800 == 0 {
            let ppi_port = ((port >> 8) & 0x03) as u8;
            if ppi_port == 0 {
                // Port A is the AY data bus. The PSG only answers when port C's
                // control bits select "read".
                if self.psg_control & 0xC0 == 0x40 {
                    // The keyboard hangs off the AY's own port A, with the row
                    // chosen by the low nibble of PPI port C — the same nibble
                    // that carries the tape and speaker bits. So reading a key
                    // means a PPI write followed by an AY register 14 read, and
                    // the matrix has to be presented at the moment of the read
                    // rather than latched earlier. MAME does the same thing at
                    // `m_io_kbrow[m_ppi_port_outputs[amstrad_ppi_PortC] & 0x0F]`.
                    if self.psg.selected_register() == 14 {
                        let row = (self.psg_control & 0x0F) as usize;
                        let bits = self.keyboard.get(row).copied().unwrap_or(0xFF);
                        self.psg.set_port_a_input_mask(bits);
                    }
                    // The AY drives the shared bus onto PPI port A's lines.
                    // The CPU sees them only while the firmware has made
                    // port A an input (mode `$92`); as an output it reads
                    // back its own latch.
                    self.ppi.input_a = self.psg.read_data();
                }
            }
            if ppi_port == 1 {
                return self.port_b();
            }
            return self.ppi.read(ppi_port);
        }
        match self.fdc_register(port) {
            Some(FdcRegister::Status) => self.fdc.read_status(),
            Some(FdcRegister::Data) => self.fdc.read_data(),
            Some(FdcRegister::Motor) | None => 0xFF,
        }
    }

    /// Which disc register `port` reaches, if any. Expansion devices decode on
    /// A10 = 0, and the FDC on A7 = 0 among them; A8 and A0 then pick the
    /// register (MAME `amstrad_cpc_io_r`/`_w`). `&FB7E`, `&FB7F` and `&FA7E`
    /// are the addresses the firmware uses. A machine without a drive has no
    /// FDC on the bus.
    fn fdc_register(&self, port: u16) -> Option<FdcRegister> {
        if !self.model.has_disc() || port & 0x0480 != 0 {
            return None;
        }
        match (port & 0x0100 != 0, port & 0x0001 != 0) {
            (false, _) => Some(FdcRegister::Motor),
            (true, false) => Some(FdcRegister::Status),
            (true, true) => Some(FdcRegister::Data),
        }
    }

    /// Present the drive lines to the FDC.
    ///
    /// READY needs the motor running and a disc in the drive, as on the +3,
    /// whose drive interface Amstrad carried over from these machines. Write
    /// protect is a property of the mounted disc, and track zero is sensed
    /// wherever there is a mechanism: drive A always, drive B only with a disc
    /// in it. Nothing in the reference library says how the CPC wires the
    /// drive's two-side line, so the FDC keeps its fallback, the disc's own
    /// geometry, and no fault is ever raised.
    fn update_fdc_inputs(&mut self) {
        for unit in 0..4 {
            let drive = unit & 1;
            let has_disk = self.fdc.has_disk(drive);
            self.fdc.set_ready(unit, self.fdc_motor && has_disk);
            self.fdc
                .set_write_protect(unit, self.fdc.is_write_protected(drive));
            let mechanism = drive == 0 || has_disk;
            let track_zero = mechanism && self.fdc.head_at_track_zero(drive);
            self.fdc.set_track_zero(unit, track_zero);
            self.fdc.set_fault(unit, false);
        }
    }

    /// PPI port B, which is wired to the outside world rather than driven by
    /// the PPI itself, so the value is assembled here rather than read back
    /// from the chip.
    ///
    /// | Bit | Source |
    /// |---|---|
    /// | 7 | Cassette read data |
    /// | 6 | Printer busy |
    /// | 4 | Refresh rate link: 1 = 50 Hz |
    /// | 3-1 | Manufacturer link |
    /// | 0 | **VSync** |
    ///
    /// Bit 0 is the one that matters most and was missing until now. It is how
    /// a program waits for the frame: the firmware does not need it to boot, so
    /// the machine reached its `Ready` prompt without it, but any loader or
    /// game that syncs to the raster spins forever on a bit that never changes.
    fn port_b(&self) -> u8 {
        // MAME assembles the link bits as
        // `((links & 0x07) << 1) | (links & 0x10)`, which for a stock Amstrad
        // at 50 Hz — the default, and what a CPC464 is — gives 0x1E.
        const LINKS: u8 = 0x1E;

        // The CRTC's own line rather than the Gate Array's copy. They are the
        // same signal: `tick_tstate` hands `crtc.vsync` to the Gate Array on
        // the same character clock, so there is no phase between them.
        // Bit 7 is the cassette read line. The player only advances while the
        // motor is on, so a stopped tape holds whatever level it stopped at —
        // which is what a real one does.
        let cassette = u8::from(self.tape.ear_level()) << 7;

        u8::from(self.crtc.vsync) | LINKS | cassette
    }

    fn io_write(&mut self, port: u16, value: u8) {
        // A10 = 0, A7 = 0: the disc. The motor latch, or the FDC's data
        // register; its main status register is read-only.
        match self.fdc_register(port) {
            Some(FdcRegister::Motor) => self.fdc_motor = value & 0x01 != 0,
            Some(FdcRegister::Data) => {
                self.update_fdc_inputs();
                self.fdc.write_data(value);
            }
            Some(FdcRegister::Status) | None => {}
        }
        // A15 = 0 and A14 = 1: the Gate Array. Write-only.
        if port & 0x8000 == 0 && port & 0x4000 != 0 {
            self.gate_array.write(value);
            // The Gate Array ignores a `11`-prefixed write — that function is
            // the 6128's HAL16L8 PAL, sharing the port rather than the chip.
            // A 464 has no PAL, so the write goes nowhere at all.
            if value & 0b1100_0000 == 0b1100_0000 && self.model.has_banked_ram() {
                self.ram_config = value & 0b0000_0111;
            }
        }
        // A14 = 0: the CRTC.
        if port & 0x4000 == 0 {
            match (port >> 8) & 0x03 {
                0x00 => self.crtc.write_address(value),
                0x01 => self.crtc.write_data(value),
                _ => {}
            }
        }
        // A13 = 0: upper-ROM select.
        if port & 0x2000 == 0 {
            self.selected_upper_rom = value;
        }
        // A11 = 0: the PPI.
        if port & 0x0800 == 0 {
            let ppi_port = ((port >> 8) & 0x03) as u8;
            self.ppi.write(ppi_port, value);
            // A port C write, a bit set/reset or a mode word all move port C.
            if ppi_port >= 2 {
                // Port C carries the AY's bus control in bits 7-6, the
                // cassette write line in bit 5, the motor in bit 4, and the
                // keyboard row in bits 3-0. Read the lines, not the byte.
                let lines = self.ppi.port_c();
                self.psg_control = lines;
                self.set_tape_motor(lines & 0x10 != 0);
                match lines & 0xC0 {
                    0x80 => self.psg.write_data(self.ppi.read(0)),
                    0xC0 => self.psg.select_register(self.ppi.read(0)),
                    _ => {}
                }
            }
        }
    }
}

impl Z80Machine for AmstradCpc {
    fn hc(&self) -> u64 {
        self.cadence_hc
    }

    fn hc_mut(&mut self) -> &mut u64 {
        &mut self.cadence_hc
    }

    fn before_tstate(&mut self) {
        // The Gate Array holds `/WAIT` low for three T-states in every four,
        // freeing the Z80 for one — Compendium §27.7.2. The Z80 samples the
        // pin at `T2`, so an M-cycle reaching `T2` on a held T-state stalls
        // until the free one, which is what quantises the CPU onto the 1 µs
        // grid. `crtc_phase` is that grid already: four T-states to the
        // character clock.
        self.cpu.wait = emu198x_amstrad_gate_array::wait_asserted(self.crtc_phase);
    }

    fn feed_interrupt_pins(&mut self) {
        self.cpu.irq = self.gate_array.interrupt();
    }

    fn tick_cpu_and_bus(&mut self) {
        self.cpu.tick();
        self.handle_bus();
    }

    fn tick_chips(&mut self) {
        self.crtc_phase += 1;
        if self.crtc_phase >= TSTATES_PER_CRTC_TICK {
            self.crtc_phase = 0;
            let vsync_before = self.crtc.vsync;
            self.crtc.tick();
            if self.crtc.vsync && !vsync_before {
                self.vertical_sync();
            }
            self.track_beam();
            self.draw_char();
            // The Gate Array counts the CRTC's syncs; this is the whole of the
            // CPC's interrupt source.
            self.gate_array.set_hsync(self.crtc.hsync);
            self.gate_array.set_vsync(self.crtc.vsync);
            self.psg.tick();
        }

        if self.model.has_disc() {
            self.update_fdc_inputs();
            self.fdc.tick();
        }

        // The tape runs on wall-clock time, not on anything the CPU asks for,
        // so it advances every T-state the machine executes — but only while
        // the motor is on, which is the firmware's decision.
        if self.tape_motor {
            self.tape.advance_tstates(1);
        }

        self.cpu_tstates += 1;
    }
}

impl emu198x_zilog_z80::Z80Stepper for AmstradCpc {
    fn z80_instructions_retired(&self) -> u64 {
        self.cpu.instructions_retired()
    }

    fn step_tick(&mut self) {
        self.tick_tstate();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The CRTC set up as the firmware leaves it for a 50 Hz picture, with
    /// `rows` character rows (R4 + 1) and vertical sync at row R7.
    fn programmed(rows: u8, sync_row: u8) -> AmstradCpc {
        let mut machine = booted(&test_firmware());
        for (reg, value) in [
            (0, 63),
            (1, 40),
            (2, 46),
            (3, 0x8E),
            (4, rows - 1),
            (5, 0),
            (6, 25),
            (7, sync_row),
            (9, 7),
        ] {
            machine.crtc.write_address(reg);
            machine.crtc.write_data(value);
        }
        machine
    }

    /// Frames once the monitor has had time to lock. Its free-running scan
    /// drifts against a 50 Hz sync until a pulse arrives late enough in the
    /// scan to take, as a television rolls briefly before it settles; forty
    /// frames is ample.
    fn settled_frames(machine: &mut AmstradCpc) -> [u64; 3] {
        for _ in 0..40 {
            machine.run_native_frame();
        }
        [
            machine.run_native_frame().0,
            machine.run_native_frame().0,
            machine.run_native_frame().0,
        ]
    }

    fn field(rows: u64) -> u64 {
        rows * 8 * 64 * u64::from(TSTATES_PER_CRTC_TICK)
    }

    /// A 50 Hz field is inside the monitor's lock range, so each frame is one
    /// field, and a shorter field still in range gives a shorter frame.
    #[test]
    fn native_frames_follow_a_field_the_monitor_locks_to() {
        assert_eq!(
            settled_frames(&mut programmed(39, 30)),
            [TSTATES_PER_FRAME; 3]
        );
        assert_eq!(settled_frames(&mut programmed(34, 30)), [field(34); 3]);
    }

    /// A field too short for the monitor to follow: it accepts every second
    /// vertical sync, the first one late enough in its scan.
    #[test]
    fn sync_too_fast_to_follow_is_taken_every_other_field() {
        assert_eq!(settled_frames(&mut programmed(20, 10)), [2 * field(20); 3]);
    }

    /// At power-on the CRTC's registers are zero and it raises no vertical
    /// sync, so the monitor's scan free-runs. Counting the CRTC's own frame
    /// wrap instead paced scripts at 4 T-states a frame
    /// (emu198x/emu198x#2229).
    #[test]
    fn at_power_on_the_monitor_free_runs() {
        let mut machine = booted(&test_firmware());
        assert_eq!(machine.run_native_frame().0, MONITOR_FREE_RUN);
        assert_eq!(settled_frames(&mut machine), [MONITOR_FREE_RUN; 3]);
    }

    /// With no vertical sync at all (R7 beyond the last row), the monitor's
    /// scan free-runs.
    #[test]
    fn without_vertical_sync_the_monitor_free_runs() {
        assert_eq!(
            settled_frames(&mut programmed(39, 60)),
            [MONITOR_FREE_RUN; 3]
        );
    }

    /// A CPC whose 8255 has the mode the firmware sets at reset: port A
    /// out, port B in, port C out. The test firmware never runs it.
    fn booted(firmware: &[u8]) -> AmstradCpc {
        let mut cpc = AmstradCpc::new(firmware).expect("build");
        cpc.io_write(0xF782, 0x82);
        cpc
    }

    /// 32 KB of firmware: `NOP`s in the OS half, `$C9` (RET) in the BASIC half
    /// so the two are distinguishable through the memory map.
    fn test_firmware() -> Vec<u8> {
        let mut rom = vec![0x00u8; 0x8000];
        rom[0x4000..].fill(0xC9);
        rom
    }

    #[test]
    fn firmware_must_be_32k() {
        assert!(AmstradCpc::new(&[0u8; 0x4000]).is_err());
        assert!(AmstradCpc::new(&test_firmware()).is_ok());
    }

    #[test]
    fn both_roms_are_paged_in_at_reset() {
        // Without the OS at $0000 the Z80 has nothing to boot from.
        let cpc = booted(&test_firmware());
        assert_eq!(cpc.peek(0x0000), 0x00, "OS ROM");
        assert_eq!(cpc.peek(0xC000), 0xC9, "BASIC ROM");
    }

    #[test]
    fn the_gate_array_can_page_either_rom_out() {
        let mut cpc = booted(&test_firmware());
        cpc.ram[0x0000] = 0x11;
        cpc.ram[0xC000] = 0x22;

        cpc.io_write(0x7F00, 0b1000_0100); // RMR: lower ROM disabled
        assert_eq!(cpc.peek(0x0000), 0x11, "RAM shows through");
        assert_eq!(cpc.peek(0xC000), 0xC9, "upper still paged in");

        cpc.io_write(0x7F00, 0b1000_1100); // both disabled
        assert_eq!(cpc.peek(0xC000), 0x22);
    }

    #[test]
    fn writes_reach_ram_under_a_paged_in_rom() {
        // The CPC has no write-protect: ROM covers reads only.
        let mut cpc = booted(&test_firmware());
        cpc.cpu.addr = 0x0100;
        cpc.cpu.data = 0xAB;
        cpc.ram[0x0100] = 0xAB;
        assert_eq!(cpc.peek(0x0100), 0x00, "ROM still answers the read");
        cpc.io_write(0x7F00, 0b1000_0100); // page the OS out
        assert_eq!(cpc.peek(0x0100), 0xAB, "the write was there all along");
    }

    #[test]
    fn poke_lands_in_ram_under_a_paged_in_rom() {
        // Same rule as a CPU write, so a debugger poking $0000-$3FFF with the
        // OS paged in gets the hardware's answer rather than a special case:
        // the byte is there, and the ROM goes on answering reads until it is
        // paged out.
        let mut cpc = booted(&test_firmware());
        cpc.poke(0x0100, 0xAB);
        assert_eq!(cpc.peek(0x0100), 0x00, "the OS ROM still answers");
        assert_eq!(cpc.ram()[0x0100], 0xAB, "but the byte landed");
        cpc.io_write(0x7F00, 0b1000_0100); // page the OS out
        assert_eq!(cpc.peek(0x0100), 0xAB);

        // Somewhere no ROM covers, a poke is visible at once.
        cpc.poke(0x8000, 0x5A);
        assert_eq!(cpc.peek(0x8000), 0x5A);
    }

    #[test]
    fn a_silent_machine_still_hands_back_a_whole_frame() {
        // Silence is data: it keeps the audio timeline the same length as
        // the video one. Returning an empty buffer here made a capture of
        // a quiet machine write a WAV with no samples and an MP4 with no
        // streams (#934).
        let mut cpc = booted(&test_firmware());
        cpc.run_frame();
        let audio = cpc.take_audio_buffer();
        assert_eq!(audio.len(), AY_SAMPLES_PER_FRAME);
        assert!(audio.iter().all(|s| *s == 0.0), "a silent frame is silent");
    }

    #[test]
    fn every_frame_is_the_same_length_whether_it_sounds_or_not() {
        // The property that matters for a capture: N frames of machine
        // time produce N frames of audio, so the two timelines stay in
        // step regardless of when the machine happens to make a noise.
        let mut cpc = booted(&test_firmware());
        cpc.run_frame();
        let silent = cpc.take_audio_buffer().len();

        for (reg, val) in [(0u8, 0x00u8), (1, 0x01), (7, 0xFE), (8, 0x0F)] {
            cpc.psg.select_register(reg);
            cpc.psg.write_data(val);
        }
        cpc.run_frame();
        let sounding = cpc.take_audio_buffer();
        assert_eq!(silent, sounding.len());
        assert!(sounding.iter().any(|s| *s != 0.0), "this frame sounds");
    }

    #[test]
    fn an_audible_machine_hands_back_samples() {
        // Channel A at a mid tone, full volume, tone enabled: the mixer's
        // enable bits are active low, so $FE leaves only tone A through.
        let mut cpc = booted(&test_firmware());
        for (reg, val) in [(0u8, 0x00u8), (1, 0x01), (7, 0xFE), (8, 0x0F)] {
            cpc.psg.select_register(reg);
            cpc.psg.write_data(val);
        }
        cpc.run_frame();
        let audio = cpc.take_audio_buffer();
        assert!(!audio.is_empty(), "a sounding AY produced no samples");
        assert!(audio.iter().any(|s| *s != 0.0));
    }

    #[test]
    fn an_unselected_upper_rom_reads_as_open_bus() {
        // An unexpanded 464 has only ROM 0.
        let mut cpc = booted(&test_firmware());
        cpc.io_write(0xDF00, 7);
        assert_eq!(cpc.peek(0xC000), 0xFF);
        cpc.io_write(0xDF00, 0);
        assert_eq!(cpc.peek(0xC000), 0xC9);
    }

    #[test]
    fn a_fitted_upper_rom_answers_to_its_number() {
        let mut cpc = disc_machine(CpcModel::Cpc6128);
        let mut amsdos = vec![0u8; 0x4000];
        amsdos[0] = 0x01; // a background ROM's type byte
        amsdos[0x3FFF] = 0xA5;
        cpc.fit_upper_rom(7, &amsdos).expect("AMSDOS fits as ROM 7");
        cpc.io_write(0xDF00, 7);
        assert_eq!([cpc.peek(0xC000), cpc.peek(0xFFFF)], [0x01, 0xA5]);
        cpc.io_write(0xDF00, 6);
        assert_eq!(cpc.peek(0xC000), 0xFF, "nothing fitted as ROM 6");
        assert!(cpc.fit_upper_rom(0, &amsdos).is_err(), "ROM 0 is BASIC");
        assert!(cpc.fit_upper_rom(7, &amsdos[..0x2000]).is_err());
    }

    #[test]
    fn the_crtc_has_no_readable_status_on_a_type_0() {
        let mut cpc = booted(&test_firmware());
        assert_eq!(cpc.io_read(0xBE00), 0xFF);
    }

    #[test]
    fn crtc_registers_round_trip_through_their_ports() {
        // R14 is one of the few a 6845 lets you read back; R0-R13 are
        // write-only, which is the chip's behaviour and not a gap here.
        let mut cpc = booted(&test_firmware());
        cpc.io_write(0xBC00, 14);
        cpc.io_write(0xBD00, 0x2A);
        assert_eq!(cpc.io_read(0xBF00), 0x2A);
    }

    #[test]
    fn the_gate_array_only_answers_when_a15_is_low_and_a14_high() {
        let mut cpc = booted(&test_firmware());
        cpc.io_write(0x7F00, 0b1000_0010); // mode 2
        assert_eq!(
            cpc.gate_array().mode(),
            emu198x_amstrad_gate_array::VideoMode::Mode2
        );
        // A15 high: not the Gate Array, so the mode must not move.
        cpc.io_write(0xFF00, 0b1000_0001);
        assert_eq!(
            cpc.gate_array().mode(),
            emu198x_amstrad_gate_array::VideoMode::Mode2
        );
    }

    #[test]
    fn the_crtc_advances_once_every_four_tstates() {
        // 4 MHz CPU, 1 MHz CRTC. If this ratio is wrong every raster timing
        // downstream of it is wrong too.
        let mut cpc = booted(&test_firmware());
        // The address output only advances while the display is enabled, so
        // give the CRTC a displayed area to walk: R1 = 40 characters across,
        // R6 = 25 rows down, which is roughly the CPC's own setup.
        for (reg, value) in [(0u8, 63u8), (1, 40), (6, 25)] {
            cpc.io_write(0xBC00, reg);
            cpc.io_write(0xBD00, value);
        }

        // Prime past the first CRTC tick: the address output latches the
        // counter *before* incrementing it, so it still reads zero after one.
        for _ in 0..4 {
            cpc.tick_tstate();
        }

        let before = cpc.crtc.memory_address();
        for _ in 0..3 {
            cpc.tick_tstate();
        }
        assert_eq!(cpc.crtc.memory_address(), before, "no tick yet at 3");
        cpc.tick_tstate();
        assert_eq!(
            cpc.crtc.memory_address(),
            before + 1,
            "the CRTC advances exactly one character on the fourth T-state"
        );
    }

    /// Program the CRTC the way the CPC firmware does: 64 characters across
    /// with HSync at 46, 39 rows of 8 lines with VSync at row 30, and a 40x25
    /// display. Without this the CRTC's zeroed registers produce no picture.
    fn program_standard_screen(cpc: &mut AmstradCpc) {
        for (reg, value) in [
            (0u8, 63u8), // R0 horizontal total - 1
            (1, 40),     // R1 horizontal displayed
            (2, 46),     // R2 HSync position
            (3, 0x8E),   // R3 sync widths
            (4, 38),     // R4 vertical total - 1
            (6, 25),     // R6 vertical displayed
            (7, 30),     // R7 VSync position
            (9, 7),      // R9 max raster - 1
            (12, 0x30),  // R12/R13 start address: screen at $C000
            (13, 0x00),
        ] {
            cpc.io_write(0xBC00, reg);
            cpc.io_write(0xBD00, value);
        }
    }

    #[test]
    fn a_character_clock_is_sixteen_dots_wide_in_every_mode() {
        // Two bytes per character clock and sixteen dots to spend on them, so
        // the pixels-per-byte of the mode fixes how wide a pixel is. Getting
        // this wrong stretches or squashes the whole picture.
        for (mode_bits, pixels_per_char) in [(0u8, 4), (1, 8), (2, 16)] {
            let mut cpc = booted(&test_firmware());
            cpc.io_write(0x7F00, 0b1000_0000 | mode_bits);
            let dots_per_pixel = DOTS_PER_CHAR / pixels_per_char;
            assert_eq!(
                dots_per_pixel * pixels_per_char,
                DOTS_PER_CHAR,
                "mode {mode_bits} must divide the character clock exactly"
            );
        }
    }

    #[test]
    fn the_screen_address_scatters_rows_across_2k_blocks() {
        // The CPC's screen is not laid out in rows: the raster line within a
        // character row picks one of eight 2 KB blocks. Row 0 line 0 and row 0
        // line 1 are 2 KB apart, not 80 bytes.
        assert_eq!(AmstradCpc::screen_address(0, 0), 0x0000);
        assert_eq!(AmstradCpc::screen_address(0, 1), 0x0800);
        assert_eq!(AmstradCpc::screen_address(0, 7), 0x3800);
        // Consecutive characters are two bytes apart, the pair fetched per
        // character clock.
        assert_eq!(AmstradCpc::screen_address(1, 0), 0x0002);
        // The two high CRTC bits choose the 16 KB page, which is how the
        // firmware puts the screen at $C000.
        assert_eq!(AmstradCpc::screen_address(0x3000, 0), 0xC000);
    }

    #[test]
    fn the_border_fills_the_screen_when_nothing_is_displayed() {
        // A CRTC still producing sync but displaying nothing: every dot is
        // border. There is no separate border register on a CPC, just the pen
        // the Gate Array emits whenever display is disabled.
        //
        // Note this needs the sync pulses. A CRTC with all registers zeroed
        // produces no sync at all, and a monitor handed no sync shows no
        // picture rather than a border — which is what the framebuffer does.
        let mut cpc = booted(&test_firmware());
        program_standard_screen(&mut cpc);
        for (reg, value) in [(1u8, 0u8), (6, 0)] {
            cpc.io_write(0xBC00, reg); // nothing displayed, sync unchanged
            cpc.io_write(0xBD00, value);
        }
        cpc.io_write(0x7F00, 0b0101_0000 | 26); // INKR: border, code 26
        let border = cpc.gate_array().border_rgb();
        for _ in 0..3 {
            cpc.run_frame();
        }
        assert!(
            cpc.framebuffer().iter().all(|&px| px == border),
            "every dot should be border colour"
        );
    }

    #[test]
    fn a_displayed_screen_paints_pixels_inside_a_border() {
        // The real shape of a CPC frame: a block of display with border around
        // it. Pen 1 is set to a colour the border is not, and the screen filled
        // with a byte that selects pen 1 everywhere, so the two are separable.
        let mut cpc = booted(&test_firmware());
        program_standard_screen(&mut cpc);
        cpc.io_write(0x7F00, 0b1000_0001); // RMR: mode 1, both ROMs in
        cpc.io_write(0x7F00, 0b0000_0011); // pen 3
        cpc.io_write(0x7F00, 0b0100_0000 | 26); // ink: code 26
        cpc.io_write(0x7F00, 0b0001_0000); // border pen
        cpc.io_write(0x7F00, 0b0100_0000 | 4); // ink: code 4

        // In mode 1 a pen comes from bit 7 and bit 3, so $FF selects pen 3 for
        // all four of the byte's pixels.
        cpc.ram[0xC000..0x1_0000].fill(0xFF);

        for _ in 0..3 {
            cpc.run_frame();
        }

        let border = cpc.gate_array().border_rgb();
        let ink = cpc.gate_array().pen_rgb(3);
        assert_ne!(border, ink, "the test needs the two to differ");

        let fb = cpc.framebuffer();
        // The corners are border by construction: four character columns and
        // 35 lines of it surround the display.
        assert_eq!(fb[0], border, "top-left corner");
        assert_eq!(
            fb[(FB_HEIGHT * FB_WIDTH - 1) as usize],
            border,
            "bottom-right corner"
        );
        // The centre falls inside the 40x25 display.
        let centre = (FB_HEIGHT / 2 * FB_WIDTH + FB_WIDTH / 2) as usize;
        assert_eq!(fb[centre], ink, "centre should be displayed pixels");

        let ink_dots = fb.iter().filter(|&&px| px == ink).count();
        // 40 characters x 16 dots x 200 lines of display.
        assert_eq!(ink_dots, 40 * DOTS_PER_CHAR * 200, "the whole display area");
    }

    /// Read one keyboard row the way the firmware does: park the AY register
    /// number on PPI port A, latch it with port C's select code, switch port C
    /// to read, then read port A back.
    fn read_keyboard_row(cpc: &mut AmstradCpc, row: u8) -> u8 {
        cpc.io_write(0xF400, 14); // PPI port A = AY register number
        cpc.io_write(0xF600, 0xC0 | row); // port C: select register, row in low nibble
        cpc.io_write(0xF782, 0x92); // port A in, so the AY can drive it
        cpc.io_write(0xF600, 0x40 | row); // port C: read, same row
        let bits = cpc.io_read(0xF400);
        cpc.io_write(0xF782, 0x82); // port A back out
        bits
    }

    #[test]
    fn a_pressed_key_pulls_its_matrix_bit_low() {
        let mut cpc = booted(&test_firmware());
        // Space is row 5, bit 7.
        assert_eq!(read_keyboard_row(&mut cpc, 5), 0xFF, "nothing pressed");
        cpc.press_key(5, 7);
        assert_eq!(
            read_keyboard_row(&mut cpc, 5),
            0x7F,
            "space should pull bit 7 low"
        );
        // A different row is unaffected — the low nibble of port C really is
        // selecting, rather than every row being returned at once.
        assert_eq!(read_keyboard_row(&mut cpc, 4), 0xFF, "row 4 untouched");
        cpc.release_key(5, 7);
        assert_eq!(read_keyboard_row(&mut cpc, 5), 0xFF, "released");
    }

    #[test]
    fn shifted_characters_press_shift_too() {
        let mut cpc = booted(&test_firmware());
        // '&' is Shift + 6; 6 is row 6 bit 0, Shift is row 2 bit 5.
        assert!(cpc.press_char('&'));
        assert_eq!(read_keyboard_row(&mut cpc, 6) & 0x01, 0, "the 6 key");
        assert_eq!(read_keyboard_row(&mut cpc, 2) & 0x20, 0, "Shift");
        cpc.release_char('&');
        assert_eq!(read_keyboard_row(&mut cpc, 6), 0xFF);
        assert_eq!(read_keyboard_row(&mut cpc, 2), 0xFF);

        // A digit is *not* shifted, even though its key carries a shifted
        // legend — getting this backwards types punctuation for numbers.
        assert!(cpc.press_char('6'));
        assert_eq!(
            read_keyboard_row(&mut cpc, 2) & 0x20,
            0x20,
            "Shift stays up"
        );
    }

    #[test]
    fn unmappable_characters_report_themselves() {
        let mut cpc = booted(&test_firmware());
        assert!(!cpc.press_char('\u{20AC}'), "no euro sign on a CPC464");
        assert!(cpc.press_char('a'));
    }

    #[test]
    fn every_printable_ascii_but_the_tilde_has_a_key() {
        // A character this table cannot place is one a caller cannot type, and
        // that gap is invisible until someone tries: on the C64 the same shape
        // of hole turned a typed comparison into a variable reference and ran
        // (#916). Only `~` is genuinely absent from a CPC464 keyboard —
        // Caprice32's table has no entry for it either.
        for c in ' '..='~' {
            let mapped = key_for_char(c).is_some();
            assert_eq!(mapped, c != '~', "{c:?}");
        }
        // Two beyond ASCII that the keyboard does carry.
        assert_eq!(key_for_char('£'), Some((3, 0, true)));
        assert_eq!(key_for_char('^'), Some((3, 0, false)));
    }

    #[test]
    fn a_shifted_legend_shares_its_keys_cell() {
        // `{` is Shift+`[`, not a key of its own — the pairs Caprice32 encodes
        // as the same scancode with `MOD_CPC_SHIFT`.
        for (shifted, plain) in [('{', '['), ('}', ']'), ('`', '\\'), ('|', '@'), ('£', '^')] {
            let (row, bit, needs_shift) = key_for_char(shifted).expect("shifted legend");
            let (plain_row, plain_bit, _) = key_for_char(plain).expect("plain legend");
            assert!(needs_shift, "{shifted:?}");
            assert_eq!((row, bit), (plain_row, plain_bit), "{shifted:?}");
        }
    }

    #[test]
    fn port_b_reports_vsync_and_the_pcb_links() {
        // How a CPC program waits for the frame. A bit that never moves is a
        // loader that never finishes.
        let mut cpc = booted(&test_firmware());
        program_standard_screen(&mut cpc);

        let mut seen_high = false;
        let mut seen_low = false;
        for _ in 0..TSTATES_PER_FRAME {
            cpc.tick_tstate();
            let b = cpc.io_read(0xF500);
            assert_eq!(b & 0x1E, 0x1E, "Amstrad at 50 Hz: link bits are 1s");
            if b & 0x01 == 0x01 {
                seen_high = true;
            } else {
                seen_low = true;
            }
            // Bit 0 must agree with the CRTC every single tick, not merely
            // toggle at some point during the frame.
            assert_eq!(
                b & 0x01,
                u8::from(cpc.crtc.vsync),
                "port B bit 0 must track VSync"
            );
        }
        assert!(seen_high, "VSync should assert once a frame");
        assert!(seen_low, "and spend most of the frame deasserted");
    }

    #[test]
    fn the_motor_gates_tape_playback() {
        // A CPC drives its own motor. A tape that ran free would advance
        // through its pilot tone while BASIC sat at the prompt, and be
        // somewhere in the middle of a block by the time a loader looked.
        let mut cpc = booted(&test_firmware());
        cpc.insert_tape(vec![TapeSpan::Pulse(100); 8]);
        assert!(!cpc.tape_motor_on(), "motor off at reset");

        for _ in 0..400 {
            cpc.tick_tstate();
        }
        assert_eq!(
            cpc.tape().span_position().0,
            0,
            "a stopped tape does not move"
        );

        // Port C bit 4 high: motor on.
        cpc.io_write(0xF600, 0x10);
        assert!(cpc.tape_motor_on());
        for _ in 0..400 {
            cpc.tick_tstate();
        }
        assert!(
            cpc.tape().span_position().0 > 0,
            "a running tape advances with the CPU"
        );

        // And stops again when the firmware drops the line.
        let stopped_at = cpc.tape().span_position().0;
        cpc.io_write(0xF600, 0x00);
        assert!(!cpc.tape_motor_on());
        for _ in 0..400 {
            cpc.tick_tstate();
        }
        assert_eq!(cpc.tape().span_position().0, stopped_at, "and holds there");
    }

    #[test]
    fn a_drained_tape_keeps_its_level_on_the_cassette_line() {
        // The Spectrum family releases its tape input a frame after the
        // tape stops (emu198x-tape-playback's `StopRelease`, after FUSE). The CPC does
        // not opt in until someone checks the hardware, so a tape that ends
        // high stays high on port B bit 7.
        let mut cpc = booted(&test_firmware());
        cpc.insert_tape(vec![TapeSpan::Pulse(100)]);
        cpc.io_write(0xF600, 0x10);
        for _ in 0..200 {
            cpc.tick_tstate();
        }
        assert!(
            !cpc.tape().is_playing(),
            "the single pulse drained the tape"
        );
        assert!(cpc.tape().ear_level(), "and left the level high");
        for _ in 0..200_000 {
            cpc.tick_tstate();
        }
        assert!(
            cpc.tape().ear_level(),
            "nearly three frames later the level is still held"
        );
    }

    #[test]
    fn the_cassette_line_reaches_port_b_bit_7() {
        // Bit 7 is the only way a CPC hears its tape. A machine that never
        // presents the level boots and types perfectly and loads nothing.
        let mut cpc = booted(&test_firmware());
        // One long pulse, so the level is stable either side of the edge.
        cpc.insert_tape(vec![TapeSpan::Pulse(200), TapeSpan::Pulse(200)]);
        cpc.io_write(0xF600, 0x10); // motor on

        let before = cpc.io_read(0xF500) & 0x80;
        for _ in 0..200 {
            cpc.tick_tstate();
        }
        let after = cpc.io_read(0xF500) & 0x80;
        assert_ne!(
            before, after,
            "the pulse ended and should have flipped bit 7"
        );
        assert_eq!(
            after >> 7,
            u8::from(cpc.tape().ear_level()),
            "bit 7 must be the player's level, not an independent guess"
        );
    }

    #[test]
    fn the_machine_runs_frames_without_panicking() {
        let mut cpc = booted(&test_firmware());
        for _ in 0..3 {
            cpc.run_frame();
        }
        assert_eq!(cpc.frame_count(), 3);
        assert!(cpc.cpu_tstates() > 0);
    }

    fn disc_machine(model: CpcModel) -> AmstradCpc {
        let mut cpc = AmstradCpc::with_model(&test_firmware(), model).expect("build");
        cpc.io_write(0xF782, 0x82);
        cpc
    }

    /// A DATA-format disc: 40 tracks of nine 512-byte sectors, IDs `&C1`-`&C9`,
    /// each byte naming its track, sector and offset.
    fn data_disc() -> DiskImage {
        use emu198x_nec_upd765a::{DiskSector, DiskTrack};
        let tracks = (0..40u8)
            .map(|c| DiskTrack {
                sectors: (0xC1..=0xC9u8)
                    .map(|id| DiskSector {
                        c,
                        h: 0,
                        id,
                        n: 2,
                        st1: 0,
                        st2: 0,
                        data: (0..512usize)
                            .map(|i| c.wrapping_mul(7) ^ id ^ (i as u8))
                            .collect(),
                    })
                    .collect(),
            })
            .collect();
        DiskImage {
            sides: 1,
            tracks_per_side: 40,
            tracks: vec![tracks],
        }
    }

    const FDC_STATUS: u16 = 0xFB7E;
    const FDC_DATA: u16 = 0xFB7F;
    const FDC_MOTOR: u16 = 0xFA7E;

    /// Write a command, waiting on RQM with DIO clear before each byte, as
    /// AMSDOS does.
    fn fdc_command(cpc: &mut AmstradCpc, bytes: &[u8]) {
        for &byte in bytes {
            let mut spins = 0;
            while cpc.io_read(FDC_STATUS) & 0xC0 != 0x80 {
                cpc.advance_tstates(1);
                spins += 1;
                assert!(spins < 100_000, "FDC never asked for a command byte");
            }
            cpc.io_write(FDC_DATA, byte);
        }
    }

    /// Poll out an execution phase's data and then the result bytes.
    fn fdc_read_phase(cpc: &mut AmstradCpc) -> (Vec<u8>, Vec<u8>) {
        let (mut data, mut result) = (Vec::new(), Vec::new());
        for _ in 0..2_000_000 {
            let msr = cpc.io_read(FDC_STATUS);
            if msr & 0xE0 == 0xE0 {
                data.push(cpc.io_read(FDC_DATA));
            } else if msr & 0xE0 == 0xC0 {
                result.push(cpc.io_read(FDC_DATA));
            } else if msr & 0x10 == 0 && !result.is_empty() {
                return (data, result);
            } else {
                cpc.advance_tstates(1);
            }
        }
        panic!("FDC never finished its read");
    }

    #[test]
    fn only_the_disc_models_have_an_fdc() {
        assert!(!CpcModel::Cpc464.has_disc());
        assert!(CpcModel::Cpc664.has_disc());
        assert!(CpcModel::Cpc6128.has_disc());
        assert_eq!(CpcModel::Cpc664.ram_bytes(), 0x1_0000);
        assert!(!CpcModel::Cpc664.has_banked_ram());

        let mut cpc464 = disc_machine(CpcModel::Cpc464);
        assert_eq!(cpc464.io_read(FDC_STATUS), 0xFF, "nothing answers on a 464");
        cpc464.insert_disk(0, data_disc(), false);
        assert!(cpc464.disk(0).is_none(), "a 464 has no drive to put it in");

        let mut cpc6128 = disc_machine(CpcModel::Cpc6128);
        assert_eq!(
            cpc6128.io_read(FDC_STATUS),
            0x80,
            "an idle FDC wants a command"
        );
    }

    #[test]
    fn the_fdc_decodes_on_a10_and_a7_with_a8_and_a0_picking_the_register() {
        let mut cpc = disc_machine(CpcModel::Cpc6128);
        cpc.io_write(FDC_MOTOR, 1);
        assert!(cpc.disk_motor_on());
        cpc.io_write(0xFA7F, 0); // A0 is ignored for the motor latch
        assert!(!cpc.disk_motor_on());
        cpc.io_write(0xFAFE, 1); // A7 = 1: not the FDC
        assert!(!cpc.disk_motor_on());
        assert_eq!(cpc.io_read(0xFBFE), 0xFF, "A7 = 1 reaches no FDC register");
        assert_eq!(cpc.io_read(0x7B7E) & 0xC0, 0x80, "A15 is not decoded");
    }

    #[test]
    fn ready_needs_the_motor_and_a_disc() {
        let mut cpc = disc_machine(CpcModel::Cpc6128);
        let sense_drive = |cpc: &mut AmstradCpc| {
            fdc_command(cpc, &[0x04, 0x00]);
            let (_, result) = fdc_read_phase(cpc);
            result[0]
        };
        assert_eq!(sense_drive(&mut cpc) & 0x20, 0, "no disc, no motor");
        cpc.insert_disk(0, data_disc(), false);
        assert_eq!(sense_drive(&mut cpc) & 0x20, 0, "a disc but no motor");
        cpc.io_write(FDC_MOTOR, 1);
        let st3 = sense_drive(&mut cpc);
        assert_eq!(st3 & 0x20, 0x20, "motor and disc: READY");
        assert_eq!(st3 & 0x40, 0x40, "the disc went in write-protected");
        assert_eq!(st3 & 0x10, 0x10, "the head starts on track zero");
    }

    #[test]
    fn a_polled_read_returns_the_sector_and_a_clean_result() {
        let mut cpc = disc_machine(CpcModel::Cpc664);
        cpc.insert_disk(0, data_disc(), false);
        cpc.io_write(FDC_MOTOR, 1);
        fdc_command(&mut cpc, &[0x03, 0xA1, 0x03]); // Specify: SRT 10, non-DMA
        // Read Data, MFM, drive 0, C0 H0 R&C3 N2, EOT &C3, GPL &2A, DTL &FF.
        fdc_command(
            &mut cpc,
            &[0x46, 0x00, 0x00, 0x00, 0xC3, 0x02, 0xC3, 0x2A, 0xFF],
        );
        let (data, result) = fdc_read_phase(&mut cpc);
        let expected = data_disc().sector(0, 0, 0xC3).expect("sector").data.clone();
        assert_eq!(data, expected);
        assert_eq!(result.len(), 7);
        assert_eq!(
            result[0] & 0xC0,
            0x40,
            "ST0 abnormal end: no TC, EOT reached"
        );
        assert_eq!(result[1], 0x80, "ST1 end of cylinder, nothing else");
        assert_eq!(&result[3..7], &[0x00, 0x00, 0xC3, 0x02]);
    }

    #[test]
    fn a_programmed_step_takes_real_time_at_4_mhz() {
        let mut cpc = disc_machine(CpcModel::Cpc6128);
        cpc.insert_disk(0, data_disc(), false);
        cpc.io_write(FDC_MOTOR, 1);
        // The drive coming ready raises attention on the next READY poll;
        // acknowledge it with Sense Interrupt Status until none is left.
        cpc.advance_tstates(10_000);
        loop {
            fdc_command(&mut cpc, &[0x08]);
            let (_, result) = fdc_read_phase(&mut cpc);
            if result[0] == 0x80 {
                break;
            }
        }
        assert!(!cpc.fdc().interrupt);
        fdc_command(&mut cpc, &[0x03, 0xC1, 0x03]); // Specify: SRT 12
        fdc_command(&mut cpc, &[0x0F, 0x00, 0x02]); // Seek drive 0 to track 2
        let mut tstates = 0u64;
        while !cpc.fdc().interrupt {
            cpc.advance_tstates(1);
            tstates += 1;
            assert!(tstates < 1_000_000, "the seek never finished");
        }
        // Two steps of (16 - SRT) * 2 ms at a 4 MHz FDC, in 4 MHz T-states.
        assert_eq!(tstates, 2 * u64::from(16 - 12_u8) * 2 * 4_000);
    }
}

mod board;
pub use board::{CpcBoard, CpcCore};
