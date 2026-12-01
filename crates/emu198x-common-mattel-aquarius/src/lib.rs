//! Mattel Aquarius machine wiring.
//!
//! Fresh-write against the workspace pin-driven bus pattern (RULES.md
//! rule 6). The donor at `Emu198x-Oldest/crates/emu198x-machine-mattel-aquarius`
//! used the deprecated `emu_core::Bus` callback and could not port
//! directly; this file uses it as a system spec — memory map, TEA1002
//! palette, 8-row keyboard via port `$FF` with row select on the high
//! address byte, NMI on VBlank — but the wiring is written against
//! [`emu198x_zilog_z80::Z80`]'s public pin fields and `bus_request()` collapse.
//!
//! # The Mattel Aquarius
//!
//! The Aquarius (1983) is a Z80A-based home computer designed by
//! Radofin for Mattel Electronics. Famous (mostly notorious) for its
//! tiny chiclet keyboard. Character-only display — 40×25 cells with a
//! TEA1002 colour encoder producing a 16-colour palette. The character
//! generator is a separate 2 KB ROM (supplied via `set_char_rom`), not part
//! of the BASIC ROM.
//!
//! - **CPU:** Z80A @ 3.579545 MHz (7.15909 MHz crystal ÷ 2)
//! - **ROM:** 8 KB Microsoft BASIC at `$0000-$1FFF`; separate 2 KB
//!   character-generator ROM
//! - **RAM:** 1 KB char + 1 KB colour + 2 KB spare at `$3000-$3FFF`
//! - **Expansion RAM:** up to 16 KB at `$4000-$7FFF`
//! - **Cart ROM:** up to 8 KB at `$E000-$FFFF`
//! - **Display:** 352×232 (40×25 8×8 characters plus a two-cell border), TEA1002 16-colour
//!   palette
//! - **Sound:** 1-bit internal speaker (port `$FC` bit 0, the pin it
//!   shares with cassette output)
//!
//! # Memory map
//!
//! | Range         | Contents                                  |
//! |---------------|-------------------------------------------|
//! | `$0000-$1FFF` | 8 KB Microsoft BASIC ROM                   |
//! | `$2000-$2FFF` | Unmapped (`$FF`)                          |
//! | `$3000-$33FF` | 1 KB character RAM                        |
//! | `$3400-$37FF` | 1 KB colour RAM                           |
//! | `$3800-$3FFF` | 2 KB spare RAM                            |
//! | `$4000-$7FFF` | Up to 16 KB expansion RAM                 |
//! | `$8000-$DFFF` | Unmapped                                  |
//! | `$C000-$FFFF` | Cart ROM (8 KB at $E000, or 16 KB at $C000) |
//!
//! # I/O map
//!
//! | Port  | R/W   | Function                                            |
//! |-------|-------|-----------------------------------------------------|
//! | `$F6` | r/w   | Mini Expander AY-3-8910 data (controllers on R14/R15)|
//! | `$F7` | write | Mini Expander AY-3-8910 register select              |
//! | `$FC` | write | Cassette out + 1-bit speaker on bit 0 (common pin)  |
//! | `$FC` | read  | Cassette in (stub)                                  |
//! | `$FE` | r/w   | Printer status (read) / data (write) — stub         |
//! | `$FF` | read  | Keyboard column read; rows selected by addr A8-A15  |
//! | `$FF` | write | Software-lock (scrambler) latch                     |
//!
//! # Keyboard
//!
//! 8 rows × 6 columns matrix, active-low. The CPU writes to `$FF` with
//! the high address byte (A8-A15) selecting which rows to scan
//! (active-low; a bit set to 0 enables that row), and the resulting
//! AND of all selected rows' column bytes appears on the read.
//!
//! # Controllers (Mini Expander)
//!
//! The hand controllers are part of the Mini Expander peripheral, which
//! carries an AY-3-8910 reached at `$F7` (register select) / `$F6` (data).
//! Each controller is an Intellivision-style 16-position rotary disc plus
//! six side buttons; a press ANDs a position/button code into the player's
//! 8-bit byte, which the game reads through the AY's I/O ports: port A
//! (register 14) is player 2, port B (register 15) is player 1. Codes are
//! transcribed from MAME `bus/aquarius/mini.cpp`.

pub use emu198x_gi_ay_3_8910::AyWriteRecord;
use emu198x_gi_ay_3_8910::{Ay3_8910, AyWriteWatch};
use emu198x_z80_cadence::Z80Machine;
use emu198x_zilog_z80::{BusOp, Z80};
use serde::{Deserialize, Serialize};
use serde_big_array::BigArray;

/// Mini Expander AY-3-8910 clock: the Z80 clock divided by two
/// (MAME `DERIVED_CLOCK(1, 2)`).
const AY_CLOCK_HZ: u32 = (CPU_CLOCK_HZ / 2) as u32;
/// AY audio configuration. The controllers only use the chip's I/O ports, so
/// these feed the (unconsumed) tone generator and are not load-bearing.
const AY_SAMPLE_RATE: u32 = 44_100;
/// AY samples per frame by region (44.1 kHz ÷ frame rate). The AY tone
/// generators are unconsumed (controllers use only its I/O ports), so
/// this is non-load-bearing, but kept region-correct for consistency.
const NTSC_AY_SAMPLES_PER_FRAME: usize = 735; // 44100 / 60
const PAL_AY_SAMPLES_PER_FRAME: usize = 882; // 44100 / 50

/// The 16 rotary-disc position codes, in clock order from 12:00 — each value
/// is ANDed into the controller byte when the disc rests at that position.
/// (MAME `mini.cpp` `input_changed` masks.)
const DISC_CODES: [u8; 16] = [
    0xFB, // 12:00 (up)
    0xEB, // 01:00
    0xE9, // 01:30 (up+right)
    0xF9, // 02:00
    0xFD, // 03:00 (right)
    0xED, // 04:00
    0xEC, // 04:30 (down+right)
    0xFC, // 05:00
    0xFE, // 06:00 (down)
    0xEE, // 06:30
    0xE6, // 07:00 (down+left)
    0xF6, // 08:00
    0xF7, // 09:00 (left)
    0xE7, // 09:30
    0xE3, // 10:00 (up+left)
    0xF3, // 11:00
];

/// The six side-button codes, ANDed into the controller byte when held.
const BUTTON_CODES: [u8; 6] = [0xBF, 0x7B, 0x5F, 0xDF, 0x7D, 0x7E];

/// Map the eight host directions onto a disc-position index (into
/// [`DISC_CODES`]). Opposing presses cancel; a pure diagonal picks the disc's
/// half-hour position, and the two diagonals with no exact 16-way slot snap to
/// the nearest (07:00 for down-left, 10:00 for up-left). Returns `None` when
/// the stick is centred.
fn disc_position(up: bool, down: bool, left: bool, right: bool) -> Option<usize> {
    let vertical = i8::from(down) - i8::from(up); // -1 up, +1 down
    let horizontal = i8::from(right) - i8::from(left); // -1 left, +1 right
    Some(match (vertical, horizontal) {
        (-1, 0) => 0,   // 12:00 up
        (-1, 1) => 2,   // 01:30 up+right
        (0, 1) => 4,    // 03:00 right
        (1, 1) => 6,    // 04:30 down+right
        (1, 0) => 8,    // 06:00 down
        (1, -1) => 10,  // 07:00 down+left
        (0, -1) => 12,  // 09:00 left
        (-1, -1) => 14, // 10:00 up+left
        _ => return None,
    })
}

const CHAR_COLS: u32 = 40;

/// Character rows the video hardware scans — **25**, not the 24 of BASIC's
/// text area.
///
/// Screen RAM is 1 KB at `$3000`, and 25 rows of 40 is 1000 of it. BASIC uses
/// rows 1 to 24: its screen clear walks `$3028` to `$33E8` (960 bytes, one row
/// in) and its scroll copies 920 bytes from `$3050` to `$3028` and then blanks
/// the row at `$33C0`. Row 0 is never touched by either.
///
/// Drawing 24 rows from `$3000` therefore drew row 0, which BASIC never
/// writes, and clipped `$33C0`-`$33E7`, which is BASIC's **last line**. Poking
/// both proves it: `$3000` appeared on screen and `$33C0` did not.
///
/// MAME scans the same 25 (`mame/mattel/aquarius_v.cpp` maps its display grid
/// rows 2..26 onto `m_videoram[(row - 2) * 40 + ...]`), and its `set_raw`
/// visible height of 232 is those 25 rows plus two of border either side.
const CHAR_ROWS: u32 = 25;
const CHAR_WIDTH: u32 = 8;
const CHAR_HEIGHT: u32 = 8;

/// Border cells on each side of the display.
///
/// The Aquarius has no border colour register. Its video hardware scans a
/// character grid larger than the display and fills the surround from **screen
/// cell 0** — the same character code and colour attribute as the top-left
/// cell of the picture, which is why writing `$3000` recolours the whole
/// border. MAME models it as a 44 x 29 tilemap whose rows 0, 1, 27, 28 and
/// columns 0, 1, 42, 43 all read `m_videoram[0]` / `m_colorram[0]`
/// (`mame/mattel/aquarius_v.cpp`, `get_tile_info`), and its `set_raw` visible
/// area of 352 x 232 agrees with that grid.
///
/// Without this the framebuffer was the bare 320 x 192 display, which the
/// #1054 audit read as 87% of a set's window across and 67% down — the worst
/// figure in the fleet, and ours rather than the chip's.
const BORDER_CELLS: u32 = 2;

/// Framebuffer pixel width: the display plus its border.
pub const FB_WIDTH: u32 = (CHAR_COLS + 2 * BORDER_CELLS) * CHAR_WIDTH;
/// Framebuffer pixel height: the display plus its border.
pub const FB_HEIGHT: u32 = (CHAR_ROWS + 2 * BORDER_CELLS) * CHAR_HEIGHT;

/// Master dot clock: a single 7.15909 MHz crystal (MAME `aquarius.cpp`
/// `7.15909_MHz_XTAL`). The Z80 and the TEA1002 derive from it.
pub const DOT_CLOCK_HZ: u64 = 7_159_090;
/// Z80A clock — the crystal ÷ 2 = 3.579545 MHz (MAME `maincpu` =
/// `7.15909_MHz_XTAL / 2`). The earlier 3.5 MHz value was wrong; the
/// runtime profile already declared 3.579545 MHz.
pub const CPU_CLOCK_HZ: u64 = DOT_CLOCK_HZ / 2;
/// Host audio output rate for the 1-bit speaker, matching the runtime's
/// declared `AudioPacket` sample rate.
const AUDIO_SAMPLE_RATE: u64 = 48_000;
/// Dot clocks per scanline (MAME `set_raw` htotal = 458).
const DOTS_PER_LINE: u64 = 458;
/// Scanlines per frame by region (MAME `set_raw` vtotal): NTSC 262
/// (~59.7 Hz), PAL 312 (~50.1 Hz).
const NTSC_LINES_PER_FRAME: u64 = 262;
const PAL_LINES_PER_FRAME: u64 = 313;
/// Z80 T-states per frame = dot clocks per frame ÷ 2.
const NTSC_TSTATES_PER_FRAME: u64 = DOTS_PER_LINE * NTSC_LINES_PER_FRAME / 2;
const PAL_TSTATES_PER_FRAME: u64 = DOTS_PER_LINE * PAL_LINES_PER_FRAME / 2;

/// Video region: the Mattel US Aquarius is NTSC (~60 Hz); the European
/// Radofin machine is PAL (~50 Hz). Same 3.579545 MHz CPU either way —
/// only the scanline count and frame rate differ.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Default, Serialize, Deserialize)]
pub enum AquariusRegion {
    /// NTSC, 262 lines, ~59.7 Hz — the Mattel US machine.
    #[default]
    Ntsc,
    /// PAL, 313 lines, ~50.1 Hz — the European Radofin machine.
    Pal,
}

impl AquariusRegion {
    /// Z80 T-states in one video frame: the budget a host must give
    /// `run_frame` so one budgeted frame is exactly one machine frame.
    #[must_use]
    pub const fn tstates_per_frame(self) -> u64 {
        match self {
            Self::Ntsc => NTSC_TSTATES_PER_FRAME,
            Self::Pal => PAL_TSTATES_PER_FRAME,
        }
    }

    /// Frames per second: the dot clock over the dots in one frame.
    #[must_use]
    pub const fn frame_hz(self) -> f64 {
        let lines = match self {
            Self::Ntsc => NTSC_LINES_PER_FRAME,
            Self::Pal => PAL_LINES_PER_FRAME,
        };
        DOT_CLOCK_HZ as f64 / (DOTS_PER_LINE * lines) as f64
    }
}

const CHAR_ROM_OFFSET: usize = 0x1800;
const NUM_KEY_ROWS: usize = 8;

/// TEA1002 / Aquarius 16-colour palette (ARGB32).
const PALETTE: [u32; 16] = [
    0xFF00_0000, // 0: Black
    0xFFFF_0000, // 1: Red
    0xFF00_0000, // 2: Dark blue (rendered as black on most TVs)
    0xFFFF_00FF, // 3: Magenta
    0xFF00_8000, // 4: Dark green
    0xFF80_8080, // 5: Dark grey
    0xFF00_00FF, // 6: Blue
    0xFF80_80FF, // 7: Light blue
    0xFF00_FF00, // 8: Bright green
    0xFFFF_FF00, // 9: Yellow
    0xFFC0_C0C0, // 10: Light grey
    0xFFFF_C0C0, // 11: Light red / pink
    0xFF00_FF80, // 12: Cyan-green
    0xFFFF_FF80, // 13: Light yellow
    0xFF80_FFFF, // 14: Light cyan
    0xFFFF_FFFF, // 15: White
];

/// Mattel Aquarius machine.
///
/// Fully serialisable for save-states: the CPU (Z80), AY PSG, all RAM/ROM
/// (including the separate character-generator ROM, the cause of #308), and the
/// framebuffer carry live state. `io_trace` and `ay_watch` are host-side debug
/// buffers, not machine state, so they are skipped and default on restore.
#[derive(Serialize, Deserialize)]
pub struct AquariusState {
    cpu: Z80,
    rom: Vec<u8>,
    /// 2 KB character-generator ROM (256 glyphs × 8 rows). Empty until supplied
    /// via [`AquariusState::set_char_rom`]; the renderer falls back to the system
    /// ROM's upper 2 KB when absent (wrong, but keeps headless tests building
    /// without the separate char ROM).
    char_rom: Vec<u8>,
    #[serde(with = "BigArray")]
    char_ram: [u8; 1024],
    #[serde(with = "BigArray")]
    colour_ram: [u8; 1024],
    #[serde(with = "BigArray")]
    spare_ram: [u8; 2048],
    expansion_ram: Vec<u8>,
    cart_rom: Vec<u8>,
    /// 8 rows × 6 columns matrix; active-low (1 = released).
    key_matrix: [u8; NUM_KEY_ROWS],
    /// Level on the shared sound/cassette pin, latched by a write to `$FC`.
    speaker_bit: bool,
    /// 1-bit speaker waveform, sampled from the port `$FC` bit 0 latch at the
    /// audio output rate. Drained each frame by
    /// [`AquariusState::take_audio_buffer`]; regenerated live, so it is not part of
    /// the snapshot.
    #[serde(skip)]
    audio_buffer: Vec<f32>,
    /// Fractional accumulator converting the 3.579545 MHz CPU clock to the
    /// 48 kHz output rate: one sample is emitted each time it crosses
    /// [`CPU_CLOCK_HZ`].
    #[serde(default)]
    audio_accum: u64,
    scrambler: u8,
    framebuffer: Vec<u32>,
    region: AquariusRegion,
    cpu_tstates: u64,
    /// The cadence driver's half-cycle phase; a restore lands on a T-state
    /// boundary, so it is not part of the snapshot.
    #[serde(skip)]
    cadence_hc: u64,
    /// Z80 T-states per frame for the active region.
    tstates_per_frame: u64,
    frame_count: u64,
    /// When `Some`, every I/O port access is appended here (debug trace).
    #[serde(skip)]
    io_trace: Option<Vec<IoEvent>>,
    /// Mini Expander AY-3-8910. The controllers are read through its I/O
    /// ports; the tone generators are present but unconsumed.
    psg: Ay3_8910,
    /// Controller bytes presented on the AY I/O ports, active low. Index 0 is
    /// AY port A (player 2), index 1 is AY port B (player 1). Idle is `0xFF`.
    ctrl_input: [u8; 2],
    /// When `Some`, every write to the PSG data port ($F6) is captured
    /// for the shared `watch_ay_*` tools. Host-side debug only, not
    /// part of the snapshot.
    #[serde(skip)]
    ay_watch: Option<AyWriteWatch>,
}

impl AquariusState {
    /// Create a new Aquarius with the given 8 KB BASIC ROM, optional
    /// expansion RAM in kilobytes (up to 16), and video region.
    #[must_use]
    pub fn new(rom: Vec<u8>, expansion_kb: usize, region: AquariusRegion) -> Self {
        let expansion_ram = if expansion_kb > 0 {
            vec![0u8; expansion_kb.min(16) * 1024]
        } else {
            Vec::new()
        };
        let (tstates_per_frame, ay_samples_per_frame) = match region {
            AquariusRegion::Ntsc => (NTSC_TSTATES_PER_FRAME, NTSC_AY_SAMPLES_PER_FRAME),
            AquariusRegion::Pal => (PAL_TSTATES_PER_FRAME, PAL_AY_SAMPLES_PER_FRAME),
        };
        Self {
            cpu: Z80::new(),
            rom,
            char_rom: Vec::new(),
            char_ram: [0x20; 1024],   // Spaces
            colour_ram: [0x70; 1024], // White-on-black default
            // (high nibble = fg = 7, low nibble = bg = 0).
            spare_ram: [0; 2048],
            expansion_ram,
            cart_rom: Vec::new(),
            key_matrix: [0xFF; NUM_KEY_ROWS],
            speaker_bit: false,
            audio_buffer: Vec::new(),
            audio_accum: 0,
            scrambler: 0,
            framebuffer: vec![PALETTE[0]; (FB_WIDTH * FB_HEIGHT) as usize],
            region,
            cpu_tstates: 0,
            cadence_hc: 0,
            tstates_per_frame,
            frame_count: 0,
            io_trace: None,
            psg: Ay3_8910::new(AY_CLOCK_HZ, AY_SAMPLE_RATE, ay_samples_per_frame),
            ctrl_input: [0xFF; 2],
            ay_watch: None,
        }
    }

    /// Insert a cart ROM. It sits at the top of memory by size: an 8 KB
    /// cart at `$E000-$FFFF`, a 16 KB game cart at `$C000-$FFFF`.
    pub fn insert_cart(&mut self, rom: Vec<u8>) {
        self.cart_rom = rom;
    }

    /// Supply the 2 KB character-generator ROM (256 glyphs × 8 rows). Without
    /// it the display renders garbage, since the Aquarius font lives in a
    /// separate chip — not in the BASIC ROM.
    pub fn set_char_rom(&mut self, char_rom: Vec<u8>) {
        self.char_rom = char_rom;
    }

    /// Run one frame and return T-states consumed.
    /// Complete the current fixed raster, anchored to the master clock.
    pub fn run_native_frame(&mut self) -> (u64, bool) {
        let start = self.cpu_tstates;
        loop {
            self.tick_tstate();
            if self.cpu_tstates.is_multiple_of(self.tstates_per_frame) {
                break;
            }
        }
        self.render_display();
        self.frame_count += 1;
        (self.cpu_tstates - start, true)
    }

    pub fn run_frame(&mut self) -> u64 {
        let target = self.cpu_tstates + self.tstates_per_frame;
        // The base Aquarius wires no periodic CPU interrupt. Per MAME
        // `aquarius.cpp`, IRQ0 and NMI are driven only by the expansion port
        // (a disk interface, etc.) — video/VBlank asserts neither. An earlier
        // per-frame NMI pulse here was fictitious and actively harmful: the
        // BIOS cart-detect loop ($0062-$006A) overlaps the Z80 NMI vector
        // ($0066), so a stray NMI mid-detect corrupted it and inserted carts
        // fell through to BASIC instead of auto-starting.
        while self.cpu_tstates < target {
            self.tick_tstate();
        }

        self.render_display();
        self.frame_count += 1;
        self.tstates_per_frame
    }

    /// The configured video region.
    #[must_use]
    pub fn region(&self) -> AquariusRegion {
        self.region
    }

    /// Advance one Z80 T-state. The cadence — two CPU half-cycles, the
    /// interrupt pins fed before each — is `emu198x-z80-cadence`'s; the
    /// T-state counter and speaker below tick once per T-state after the
    /// CPU, as the hand-rolled loop always had them.
    fn tick_tstate(&mut self) {
        self.advance_tstates(1);
    }

    /// Sample the 1-bit speaker (port `$FC` bit 0) into the audio buffer,
    /// downsampling the CPU clock to the 48 kHz output rate with a fractional
    /// accumulator. A high bit drives the cone one way, low the other, so a
    /// program toggling the latch makes a square-wave tone.
    fn tick_audio(&mut self) {
        self.audio_accum += AUDIO_SAMPLE_RATE;
        if self.audio_accum >= CPU_CLOCK_HZ {
            self.audio_accum -= CPU_CLOCK_HZ;
            let sample = if self.speaker_bit { 0.5 } else { -0.5 };
            self.audio_buffer.push(sample);
        }
    }

    /// Drain the speaker waveform accumulated since the last call (the runtime
    /// pushes it into an `AudioPacket` each frame).
    pub fn take_audio_buffer(&mut self) -> Vec<f32> {
        core::mem::take(&mut self.audio_buffer)
    }

    /// Run T-states until the CPU's `PC` equals `target` (returning `true`) or
    /// `max_tstates` elapse (returning `false`). A debug aid for tracing boot
    /// paths such as the cartridge-detect routine.
    pub fn run_until_pc(&mut self, target: u16, max_tstates: u64) -> bool {
        let deadline = self.cpu_tstates + max_tstates;
        // Check at instruction-retirement boundaries, not every raw tick. After
        // an instruction retires, PC holds the address of the next instruction
        // to fetch. A per-tick `pc == target` compare misses the target because
        // PC is set to the fetch address and incremented within the same tick at
        // the M1 cycle — the same between-tick hazard that makes
        // `instruction_complete` unreliable (see `Z80Stepper`).
        if self.cpu.regs.pc == target {
            return true;
        }
        let mut retired = self.cpu.instructions_retired();
        while self.cpu_tstates < deadline {
            self.tick_tstate();
            let now = self.cpu.instructions_retired();
            if now != retired {
                retired = now;
                if self.cpu.regs.pc == target {
                    return true;
                }
            }
        }
        false
    }

    fn handle_bus(&mut self) {
        match self.cpu.bus_request() {
            Some(BusOp::MemRead) => {
                self.cpu.data_in = self.mem_read(self.cpu.addr);
            }
            Some(BusOp::MemWrite) => {
                self.mem_write(self.cpu.addr, self.cpu.data);
            }
            Some(BusOp::IoRead) => {
                let io_port = (self.cpu.addr & 0xFF) as u8;
                let io_pc = self.cpu.regs.pc;
                let io_val = self.io_read(self.cpu.addr);
                self.cpu.data_in = io_val;
                if let Some(trace) = &mut self.io_trace {
                    trace.push(IoEvent {
                        pc: io_pc,
                        port: io_port,
                        value: io_val,
                        write: false,
                    });
                }
            }
            Some(BusOp::IoWrite) => {
                if let Some(trace) = &mut self.io_trace {
                    trace.push(IoEvent {
                        pc: self.cpu.regs.pc,
                        port: (self.cpu.addr & 0xFF) as u8,
                        value: self.cpu.data,
                        write: true,
                    });
                }
                self.io_write(self.cpu.addr, self.cpu.data);
            }
            Some(BusOp::IntAck) => {
                // Aquarius BASIC sets IM 1; INT line is not externally
                // wired — only NMI on VBlank.
                self.cpu.data_in = 0xFF;
            }
            None => {}
        }
    }

    fn mem_read(&self, addr: u16) -> u8 {
        let raw = match addr {
            0x0000..=0x1FFF => self.rom.get(addr as usize).copied().unwrap_or(0xFF),
            0x2000..=0x2FFF => 0xFF,
            0x3000..=0x33FF => self.char_ram[(addr & 0x03FF) as usize],
            0x3400..=0x37FF => self.colour_ram[(addr & 0x03FF) as usize],
            0x3800..=0x3FFF => self.spare_ram[(addr & 0x07FF) as usize],
            0x4000..=0x7FFF => self
                .expansion_ram
                .get((addr - 0x4000) as usize)
                .copied()
                .unwrap_or(0xFF),
            // Cartridge sits at the top of memory, sized by the image: an 8 KB
            // cart at $E000-$FFFF, a 16 KB game cart at $C000-$FFFF. Everything
            // below it in $8000-$BFFF reads as open bus.
            0x8000..=0xFFFF => {
                let base = 0x1_0000usize.saturating_sub(self.cart_rom.len());
                let idx = addr as usize;
                if !self.cart_rom.is_empty() && idx >= base {
                    self.cart_rom[idx - base]
                } else {
                    0xFF
                }
            }
        };
        self.descramble(addr, raw)
    }

    fn mem_write(&mut self, addr: u16, value: u8) {
        let value = self.descramble(addr, value);
        match addr {
            0x3000..=0x33FF => self.char_ram[(addr & 0x03FF) as usize] = value,
            0x3400..=0x37FF => self.colour_ram[(addr & 0x03FF) as usize] = value,
            0x3800..=0x3FFF => self.spare_ram[(addr & 0x07FF) as usize] = value,
            0x4000..=0x7FFF => {
                let idx = (addr - 0x4000) as usize;
                if let Some(slot) = self.expansion_ram.get_mut(idx) {
                    *slot = value;
                }
            }
            _ => {}
        }
    }

    /// Apply the Aquarius "software lock" XOR. Every byte crossing the external
    /// bus ($4000-$FFFF — expansion RAM and the cartridge) is XORed with the
    /// scrambler pattern set via port $FF; internal RAM/ROM and I/O are
    /// untouched. The BIOS derives the pattern from the cartridge's own checksum
    /// just before `JP $E010`, so a game cart's ROM only descrambles into real
    /// code once the lock is set. For expansion RAM the XOR is transparent
    /// (write-scramble and read-descramble cancel while the pattern is fixed).
    /// Per MAME `aquarius.cpp` `scrambler_w` and the $4000-$FFFF bus handlers.
    fn descramble(&self, addr: u16, value: u8) -> u8 {
        if addr >= 0x4000 {
            value ^ self.scrambler
        } else {
            value
        }
    }

    fn io_read(&mut self, port: u16) -> u8 {
        let low = port as u8;
        if low == 0xFF {
            // Address lines A8-A15 select rows: a 0 bit enables the
            // row's column data to be AND'd into the result.
            let row_select = (port >> 8) as u8;
            let mut result = 0xFF_u8;
            for (row, &keys) in self.key_matrix.iter().enumerate() {
                if row_select & (1 << row) == 0 {
                    result &= keys;
                }
            }
            return result;
        }
        // Printer status read at $FE — always not-busy.
        if low == 0xFE {
            return 0xFF;
        }
        // Mini Expander AY-3-8910 data read ($F6). When the program selects
        // register 14/15 (the I/O ports) in input mode, the controllers read
        // back here: port A = player 2, port B = player 1.
        if low == 0xF6 {
            self.psg.set_port_a_input_mask(self.ctrl_input[0]);
            self.psg.set_port_b_input(self.ctrl_input[1]);
            return self.psg.read_data();
        }
        0xFF
    }

    fn io_write(&mut self, port: u16, value: u8) {
        let low = port as u8;
        match low {
            // Mini Expander AY-3-8910: $F7 selects the register, $F6 writes data.
            0xF6 => {
                if let Some(w) = &mut self.ay_watch {
                    w.record(self.cpu.regs.pc, self.psg.selected_register(), value);
                }
                self.psg.write_data(value);
            }
            0xF7 => self.psg.select_register(value),
            // Sound and cassette share one physical pin, so a write here is
            // both: the level the tape sees is the level the speaker hears.
            // Only the speaker side is modelled; cassette output is a stub.
            0xFC => self.speaker_bit = value & 0x01 != 0,
            0xFE => {} // Printer data stub.
            0xFF => self.scrambler = value,
            _ => {}
        }
    }

    fn render_display(&mut self) {
        // 40x24 cells of 8x8 pixels, with two cells of border on every side.
        // The character generator lives in the upper 2 KB of the BASIC ROM.
        //
        // Border and display go through the same path because on this machine
        // they are the same thing: a border cell is screen cell 0, drawn with
        // cell 0's colour attribute. Painting it separately would be modelling
        // a border register the Aquarius does not have.
        let rows = CHAR_ROWS + 2 * BORDER_CELLS;
        let cols = CHAR_COLS + 2 * BORDER_CELLS;
        for grid_row in 0..rows {
            for grid_col in 0..cols {
                let inside = (BORDER_CELLS..BORDER_CELLS + CHAR_ROWS).contains(&grid_row)
                    && (BORDER_CELLS..BORDER_CELLS + CHAR_COLS).contains(&grid_col);
                let screen_off = if inside {
                    ((grid_row - BORDER_CELLS) * CHAR_COLS + (grid_col - BORDER_CELLS)) as usize
                } else {
                    0
                };
                let (row, col) = (grid_row, grid_col);
                let char_code = self.char_ram[screen_off % 1024] as usize;
                let colour_byte = self.colour_ram[screen_off % 1024];
                // Aquarius colour byte: high nibble = foreground,
                // low nibble = background. (The donor's source comment
                // claimed the opposite; the BIOS writes confirm fg is
                // the high nibble.)
                let fg = PALETTE[((colour_byte >> 4) & 0x0F) as usize];
                let bg = PALETTE[(colour_byte & 0x0F) as usize];
                // Glyphs come from the dedicated 2 KB character ROM (one 8-byte
                // bitmap per code). When it hasn't been supplied, fall back to
                // the system ROM's upper 2 KB — wrong (that region is code), but
                // it keeps headless tests rendering *something* without the ROM.
                let (glyph, base) = if self.char_rom.len() >= 2048 {
                    (self.char_rom.as_slice(), char_code * 8)
                } else {
                    (self.rom.as_slice(), CHAR_ROM_OFFSET + char_code * 8)
                };
                for py in 0..CHAR_HEIGHT {
                    let pattern = glyph.get(base + py as usize).copied().unwrap_or(0);
                    let fb_y = row * CHAR_HEIGHT + py;
                    let fb_row_start = (fb_y * FB_WIDTH) as usize;
                    for px in 0..CHAR_WIDTH {
                        let fb_x = (col * CHAR_WIDTH + px) as usize;
                        let pixel = if pattern & (0x80 >> px) != 0 { fg } else { bg };
                        self.framebuffer[fb_row_start + fb_x] = pixel;
                    }
                }
            }
        }
    }

    /// Framebuffer (320×192 ARGB32).
    #[must_use]
    pub fn framebuffer(&self) -> &[u32] {
        &self.framebuffer
    }

    /// Framebuffer width.
    #[must_use]
    pub fn framebuffer_width(&self) -> u32 {
        FB_WIDTH
    }

    /// Framebuffer height.
    #[must_use]
    pub fn framebuffer_height(&self) -> u32 {
        FB_HEIGHT
    }

    /// Observe one byte on the Z80 bus without side effects.
    /// Resolves ROM / character RAM / colour RAM / spare RAM /
    /// expansion RAM / cart ROM via the standard Aquarius memory map.
    #[must_use]
    pub fn peek(&self, addr: u16) -> u8 {
        self.mem_read(addr)
    }

    /// Press / release a key at the given (row, column).
    pub fn set_key(&mut self, row: usize, col: u8, pressed: bool) {
        if row < self.key_matrix.len() && col < 6 {
            if pressed {
                self.key_matrix[row] &= !(1 << col);
            } else {
                self.key_matrix[row] |= 1 << col;
            }
        }
    }

    /// Set the hand-controller state for `port` (1 or 2). The directions choose
    /// one of the disc's 16 positions (the eight host directions map to the
    /// nearest position); `fire` is the first side button. The composed code is
    /// presented on the AY I/O port the game reads — port B for player 1, port
    /// A for player 2. Out-of-range ports clamp to the valid pair.
    #[allow(clippy::fn_params_excessive_bools)]
    pub fn set_joystick(
        &mut self,
        port: u8,
        up: bool,
        down: bool,
        left: bool,
        right: bool,
        fire: bool,
    ) {
        // Player 1 reads on AY port B (`ctrl_input[1]`), player 2 on port A
        // (`ctrl_input[0]`).
        let idx = if port.clamp(1, 2) == 1 { 1 } else { 0 };
        let mut code = 0xFFu8;
        if let Some(pos) = disc_position(up, down, left, right) {
            code &= DISC_CODES[pos];
        }
        if fire {
            code &= BUTTON_CODES[0];
        }
        self.ctrl_input[idx] = code;
    }

    /// The controller byte currently presented on AY port A (player 2) and
    /// port B (player 1). For inspection and host-side input wiring.
    #[must_use]
    pub fn controller_bytes(&self) -> [u8; 2] {
        self.ctrl_input
    }

    /// CPU reference.
    #[must_use]
    pub fn cpu(&self) -> &Z80 {
        &self.cpu
    }

    /// CPU mutable reference.
    pub fn cpu_mut(&mut self) -> &mut Z80 {
        &mut self.cpu
    }

    /// Frame count.
    #[must_use]
    pub fn frame_count(&self) -> u64 {
        self.frame_count
    }

    /// CPU T-states executed since power-on.
    #[must_use]
    pub fn cpu_tstates(&self) -> u64 {
        self.cpu_tstates
    }

    /// Current level on the shared sound/cassette pin (`$FC` bit 0).
    #[must_use]
    pub fn speaker_bit(&self) -> bool {
        self.speaker_bit
    }

    /// Start (or restart) capturing PSG register writes for `watch_ay_*`.
    /// Returns the log capacity (max records before writes are dropped).
    pub fn start_ay_write_watch(&mut self) -> u32 {
        let watch = AyWriteWatch::new();
        let cap = watch.cap() as u32;
        self.ay_watch = Some(watch);
        cap
    }

    /// Stop capturing PSG writes and drop the log.
    pub fn stop_ay_write_watch(&mut self) {
        self.ay_watch = None;
    }

    /// Captured PSG writes since the last `start_ay_write_watch`, or
    /// `None` when the watch is disarmed.
    #[must_use]
    pub fn ay_write_watch_records(&self) -> Option<&[AyWriteRecord]> {
        self.ay_watch.as_ref().map(AyWriteWatch::records)
    }

    /// Drop captured PSG writes while leaving the watch armed.
    pub fn clear_ay_write_watch_records(&mut self) {
        if let Some(w) = &mut self.ay_watch {
            w.clear();
        }
    }
}

impl Z80Machine for AquariusState {
    fn hc(&self) -> u64 {
        self.cadence_hc
    }

    fn hc_mut(&mut self) -> &mut u64 {
        &mut self.cadence_hc
    }

    // The Aquarius has no chip on the CPU clock and no interrupt source
    // wired here (IRQ0 and NMI are the expansion port's, and nothing on
    // it is modelled), so the CPU tick is all there is to interleave.
    fn feed_interrupt_pins(&mut self) {}

    fn tick_cpu_and_bus(&mut self) {
        self.cpu.tick();
        self.handle_bus();
    }

    fn tick_chips(&mut self) {
        self.cpu_tstates += 1;
        self.tick_audio();
    }
}

impl emu198x_zilog_z80::Z80Stepper for AquariusState {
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

    #[test]
    fn native_frame_finishes_the_current_raster_after_partial_steps() {
        for region in [AquariusRegion::Ntsc, AquariusRegion::Pal] {
            let mut machine = AquariusState::new(trap_rom(), 0, region);
            for _ in 0..37 {
                machine.tick_tstate();
            }
            let before = machine.cpu_tstates;
            let frames = machine.frame_count();
            let (ticks, completed) = machine.run_native_frame();
            assert!(completed);
            assert_eq!(
                ticks,
                machine.tstates_per_frame - before % machine.tstates_per_frame
            );
            assert_eq!(machine.cpu_tstates % machine.tstates_per_frame, 0);
            assert_eq!(machine.frame_count(), frames + 1);
        }
    }

    /// Save-state must capture LIVE machine state, not cold-boot from ROM.
    /// Serialise, advance (so the state differs), then deserialise the first
    /// snapshot and confirm re-serialising it is byte-identical — every stateful
    /// field (incl. the big RAM arrays and the char-gen ROM, #308) round-trips.
    #[test]
    fn snapshot_round_trips_live_state() {
        let mut sys = AquariusState::new(trap_rom(), 16, AquariusRegion::Ntsc);
        sys.set_char_rom(vec![0xA5; 2048]); // the separate char ROM must survive
        sys.run_frame();
        let s1 = postcard::to_allocvec(&sys).expect("encode snapshot");

        sys.run_frame(); // advance past the snapshot point
        let s2 = postcard::to_allocvec(&sys).expect("encode again");
        assert_ne!(s1, s2, "running a frame should change the serialised state");

        let restored: AquariusState = postcard::from_bytes(&s1).expect("decode snapshot");
        let s3 = postcard::to_allocvec(&restored).expect("re-encode restored");
        assert_eq!(
            s1, s3,
            "restore should reproduce the snapshot state exactly"
        );
    }

    fn trap_rom() -> Vec<u8> {
        // 8 KB ROM with NOPs, JR -2 trap at $0008, and a simple
        // character set (every char = $FF pattern) at $1800-$1FFF for
        // the render tests.
        let mut rom = vec![0u8; 0x2000];
        rom[0x0008] = 0x18;
        rom[0x0009] = 0xFE;
        // Solid-block character pattern at $1800 onwards (8 bytes of
        // $FF per character — fills the cell).
        for byte in rom.iter_mut().skip(CHAR_ROM_OFFSET).take(2048) {
            *byte = 0xFF;
        }
        rom
    }

    #[test]
    fn frame_returns_expected_tstates() {
        // NTSC: 458 dots × 262 lines ÷ 2 = 59 998 T-states (~59.7 Hz at the
        // 3.579545 MHz CPU). PAL: 458 × 313 ÷ 2 = 71 677 (~50.1 Hz).
        let mut ntsc = AquariusState::new(trap_rom(), 0, AquariusRegion::Ntsc);
        assert_eq!(ntsc.run_frame(), NTSC_TSTATES_PER_FRAME);
        assert_eq!(ntsc.frame_count(), 1);
        assert_eq!(NTSC_TSTATES_PER_FRAME, 59_998);

        let mut pal = AquariusState::new(trap_rom(), 0, AquariusRegion::Pal);
        assert_eq!(pal.run_frame(), PAL_TSTATES_PER_FRAME);
        const _: () = assert!(PAL_TSTATES_PER_FRAME > NTSC_TSTATES_PER_FRAME);
    }

    #[test]
    fn many_frames_complete_without_panic() {
        let mut sys = AquariusState::new(trap_rom(), 0, AquariusRegion::Ntsc);
        for _ in 0..60 {
            sys.run_frame();
        }
        assert_eq!(sys.frame_count(), 60);
    }

    #[test]
    fn rom_visible_at_low_window() {
        let sys = AquariusState::new(trap_rom(), 0, AquariusRegion::Ntsc);
        assert_eq!(sys.mem_read(0x0008), 0x18);
        // Character ROM byte.
        assert_eq!(sys.mem_read(0x1800), 0xFF);
    }

    #[test]
    fn char_and_colour_ram_round_trip() {
        let mut sys = AquariusState::new(trap_rom(), 0, AquariusRegion::Ntsc);
        sys.mem_write(0x3000, b'A');
        sys.mem_write(0x3400, 0xF0);
        assert_eq!(sys.mem_read(0x3000), b'A');
        assert_eq!(sys.mem_read(0x3400), 0xF0);
    }

    #[test]
    fn expansion_ram_round_trip_when_present() {
        let mut sys = AquariusState::new(trap_rom(), 16, AquariusRegion::Ntsc);
        sys.mem_write(0x4000, 0x42);
        sys.mem_write(0x7FFF, 0x77);
        assert_eq!(sys.mem_read(0x4000), 0x42);
        assert_eq!(sys.mem_read(0x7FFF), 0x77);
    }

    #[test]
    fn expansion_ram_returns_ff_without_expansion() {
        let mut sys = AquariusState::new(trap_rom(), 0, AquariusRegion::Ntsc);
        sys.mem_write(0x4000, 0x42);
        assert_eq!(sys.mem_read(0x4000), 0xFF);
    }

    #[test]
    fn keyboard_high_byte_selects_row() {
        let mut sys = AquariusState::new(trap_rom(), 0, AquariusRegion::Ntsc);
        sys.key_matrix[3] = 0x0F; // Row 3 has columns 4-7 pressed.
        // Selecting row 3 means clearing bit 3 of the high address byte.
        let port = ((!(1u16 << 3)) << 8) | 0xFF;
        assert_eq!(sys.io_read(port), 0x0F);
    }

    /// 8 KB ROM whose reset vector runs the canonical Aquarius beeper loop:
    /// write bit 0 of port `$FF`, wait out a `DJNZ` delay, flip the bit, repeat.
    /// The delay puts the tone near 1 kHz, well under the 48 kHz sample rate,
    /// so each half-cycle spans many samples.
    fn beeper_rom() -> Vec<u8> {
        let mut rom = vec![0u8; 0x2000];
        rom[0x0000..0x000B].copy_from_slice(&[
            0xAF, // XOR A          ; speaker level starts low
            0xD3, 0xFC, // OUT ($FC),A   ; drive the sound/cassette pin
            0x06, 0x00, // LD B,0        ; 256 delay iterations
            0x10, 0xFE, // DJNZ -2
            0xEE, 0x01, // XOR $01       ; flip the level
            0x18, 0xF6, // JR -10        ; back to the OUT
        ]);
        rom
    }

    #[test]
    fn toggling_the_speaker_produces_a_waveform() {
        let mut sys = AquariusState::new(beeper_rom(), 0, AquariusRegion::Ntsc);
        sys.run_frame();

        let audio = sys.take_audio_buffer();
        assert!(!audio.is_empty(), "a frame yields audio samples");
        assert!(
            audio.iter().any(|&s| s > 0.0),
            "speaker-high samples are present"
        );
        assert!(
            audio.iter().any(|&s| s < 0.0),
            "speaker-low samples are present"
        );
    }

    #[test]
    fn a_silent_machine_emits_a_constant_level() {
        let mut sys = AquariusState::new(trap_rom(), 0, AquariusRegion::Ntsc);
        sys.run_frame();
        let audio = sys.take_audio_buffer();
        assert!(!audio.is_empty(), "samples are emitted even when silent");
        assert!(
            audio.iter().all(|&s| (s - audio[0]).abs() < f32::EPSILON),
            "an idle speaker produces no waveform"
        );
    }

    #[test]
    fn a_frame_yields_close_to_the_declared_sample_rate() {
        // The packet is one frame of mono audio at AUDIO_SAMPLE_RATE, so the
        // count must track the region's frame rate rather than the CPU clock.
        for (region, tstates) in [
            (AquariusRegion::Ntsc, NTSC_TSTATES_PER_FRAME),
            (AquariusRegion::Pal, PAL_TSTATES_PER_FRAME),
        ] {
            let mut sys = AquariusState::new(trap_rom(), 0, region);
            sys.run_frame();
            let expected = tstates * AUDIO_SAMPLE_RATE / CPU_CLOCK_HZ;
            let got = sys.take_audio_buffer().len() as u64;
            assert!(
                got.abs_diff(expected) <= 1,
                "{region:?}: {got} samples, expected about {expected}"
            );
        }
    }

    #[test]
    fn the_audio_buffer_drains() {
        let mut sys = AquariusState::new(trap_rom(), 0, AquariusRegion::Ntsc);
        sys.run_frame();
        assert!(!sys.take_audio_buffer().is_empty());
        assert!(
            sys.take_audio_buffer().is_empty(),
            "a second take returns nothing without another frame"
        );
    }

    #[test]
    fn writing_fc_drives_the_sound_pin() {
        let mut sys = AquariusState::new(trap_rom(), 0, AquariusRegion::Ntsc);
        sys.io_write(0x00FC, 0x01);
        assert!(sys.speaker_bit());
        sys.io_write(0x00FC, 0x00);
        assert!(!sys.speaker_bit());
    }

    #[test]
    fn writing_ff_latches_the_software_lock_and_leaves_the_speaker_alone() {
        // $FF is the software-lock (scrambler) pattern and the keyboard port.
        // An earlier model also drove the speaker from it, which is why the
        // machine stayed silent through its own boot beep.
        let mut sys = AquariusState::new(trap_rom(), 0, AquariusRegion::Ntsc);
        sys.io_write(0x00FC, 0x01);
        sys.io_write(0x00FF, 0x00);
        assert!(sys.speaker_bit(), "$FF must not touch the sound pin");
    }

    #[test]
    fn render_paints_framebuffer_with_default_colour_ram() {
        let mut sys = AquariusState::new(trap_rom(), 0, AquariusRegion::Ntsc);
        // Default char RAM = $20 (space). With solid $FF character
        // pattern this would render all cells as the fg colour for
        // space — but space is char $20 so the pattern would be
        // whatever the BASIC font says. Our trap ROM puts $FF
        // patterns in EVERY character, so cells should render to fg.
        sys.run_frame();
        let fb = sys.framebuffer();
        assert_eq!(fb.len(), (FB_WIDTH * FB_HEIGHT) as usize);
        let unique: std::collections::HashSet<u32> = fb.iter().copied().collect();
        assert!(
            !unique.is_empty(),
            "framebuffer should have rendered at least one colour"
        );
    }

    #[test]
    fn the_last_line_basic_writes_reaches_the_screen() {
        // BASIC's text area is rows 1 to 24 of screen RAM: its clear walks
        // $3028 to $33E8 and its scroll blanks the row at $33C0. Drawing 24
        // rows from $3000 clipped that last row, so the bottom line of every
        // Aquarius screen was invisible — and drew $3000, which BASIC never
        // writes, in its place.
        let mut sys = AquariusState::new(trap_rom(), 0, AquariusRegion::Ntsc);
        for i in 0..CHAR_COLS as u16 {
            sys.mem_write(0x33C0 + i, b'#');
            sys.mem_write(0x3400 + 0x3C0 + i, 0xF0);
        }
        sys.run_frame();

        // Rows 23 and 24 of the display grid, inside the two-cell border. Only
        // 24 was written, so the two must differ — which they cannot if the
        // grid stops at 24 rows and never reaches $33C0.
        let pixels = |grid_row: u32| {
            let y = (BORDER_CELLS * CHAR_HEIGHT + grid_row * CHAR_HEIGHT) as usize;
            let start = y * FB_WIDTH as usize + (BORDER_CELLS * CHAR_WIDTH) as usize;
            sys.framebuffer()[start..start + (CHAR_COLS * CHAR_WIDTH) as usize].to_vec()
        };

        assert_ne!(
            pixels(24),
            pixels(23),
            "the row at $33C0 — BASIC's last line — is not being drawn"
        );
    }

    #[test]
    fn the_display_grid_is_the_25_rows_the_hardware_scans() {
        // 25 rows of 40 is 1000 of the 1 KB screen RAM, and matches MAME's
        // display grid. Two cells of border either side gives 352 x 232, which
        // is MAME's `set_raw` visible area to the pixel.
        assert_eq!(CHAR_ROWS, 25);
        assert_eq!(FB_WIDTH, 352);
        assert_eq!(FB_HEIGHT, 232);
    }

    #[test]
    fn key_press_and_release() {
        let mut sys = AquariusState::new(trap_rom(), 0, AquariusRegion::Ntsc);
        sys.set_key(2, 4, true);
        assert_eq!(sys.key_matrix[2] & (1 << 4), 0);
        sys.set_key(2, 4, false);
        assert_eq!(sys.key_matrix[2] & (1 << 4), 1 << 4);
    }

    /// Select an AY register through the expander and read its data back.
    fn read_ay(sys: &mut AquariusState, reg: u8) -> u8 {
        sys.io_write(0xF7, reg); // register select at $F7
        sys.io_read(0xF6) // data read at $F6
    }

    #[test]
    fn controllers_read_through_the_expander_ay_ports() {
        let mut sys = AquariusState::new(trap_rom(), 0, AquariusRegion::Ntsc);
        // Idle: both ports read all-high (input mode on reset).
        assert_eq!(read_ay(&mut sys, 14), 0xFF);
        assert_eq!(read_ay(&mut sys, 15), 0xFF);

        // Player 1 reads on port B (register 15). Up = disc 12:00 (0xFB),
        // with fire = side button 1 (0xBF): the byte is the AND of both.
        sys.set_joystick(1, true, false, false, false, true);
        assert_eq!(read_ay(&mut sys, 15), 0xFB & 0xBF, "P1 up + fire on port B");
        // Port A (player 2) is untouched.
        assert_eq!(read_ay(&mut sys, 14), 0xFF);

        // Player 2 reads on port A (register 14). Down+right = disc 04:30.
        sys.set_joystick(2, false, true, false, true, false);
        assert_eq!(
            read_ay(&mut sys, 14),
            0xEC,
            "P2 down+right (04:30) on port A"
        );

        // Centre (no direction, no fire) returns to all-high.
        sys.set_joystick(1, false, false, false, false, false);
        assert_eq!(read_ay(&mut sys, 15), 0xFF, "P1 centred");
    }

    #[test]
    fn opposing_directions_cancel_to_centre() {
        assert_eq!(super::disc_position(true, true, false, false), None);
        assert_eq!(super::disc_position(false, false, true, true), None);
        assert_eq!(super::disc_position(true, false, true, false), Some(14)); // up+left
    }

    #[test]
    fn controller_contacts_remain_visible_with_ay_ports_in_output_mode() {
        let mut sys = AquariusState::new(trap_rom(), 0, AquariusRegion::Ntsc);
        sys.io_write(0xF7, 7);
        sys.io_write(0xF6, 0xC0); // Both I/O ports output.
        for reg in [14, 15] {
            sys.io_write(0xF7, reg);
            sys.io_write(0xF6, 0xFF);
        }
        for player in [1, 2] {
            sys.set_joystick(player, true, false, false, false, true);
        }
        for reg in [14, 15] {
            assert_eq!(read_ay(&mut sys, reg), 0xBB, "up + fire grounds pins");
        }
        for player in [1, 2] {
            sys.set_joystick(player, false, false, false, false, false);
        }
        for reg in [14, 15] {
            assert_eq!(read_ay(&mut sys, reg), 0xFF, "contacts released");
        }
    }

    #[test]
    fn ay_watch_captures_psg_data_writes() {
        let mut sys = AquariusState::new(trap_rom(), 0, AquariusRegion::Ntsc);
        assert!(sys.ay_write_watch_records().is_none());
        let cap = sys.start_ay_write_watch();
        assert!(cap > 0);
        sys.io_write(0xF7, 7); // select R7
        sys.io_write(0xF6, 0x38); // data
        sys.io_write(0xF7, 8); // select R8
        sys.io_write(0xF6, 0x0F); // data
        let records = sys.ay_write_watch_records().expect("armed");
        assert_eq!(records.len(), 2);
        assert_eq!((records[0].register, records[0].value), (7, 0x38));
        assert_eq!((records[1].register, records[1].value), (8, 0x0F));
        sys.clear_ay_write_watch_records();
        assert_eq!(sys.ay_write_watch_records().expect("armed").len(), 0);
        sys.stop_ay_write_watch();
        assert!(sys.ay_write_watch_records().is_none());
    }
}

/// One captured I/O port access, for the debug trace.
#[derive(Debug, Clone, Copy)]
pub struct IoEvent {
    /// CPU program counter at the time of the access.
    pub pc: u16,
    /// I/O port (low 8 bits of the address bus).
    pub port: u8,
    /// Byte written, or byte returned on a read.
    pub value: u8,
    /// `true` for `OUT`, `false` for `IN`.
    pub write: bool,
}

impl AquariusState {
    /// Write one byte through the bus (RAM accepts it; ROM ignores it).
    pub fn poke(&mut self, addr: u16, value: u8) {
        self.mem_write(addr, value);
    }

    /// Start (or restart) the I/O port-access trace.
    pub fn start_io_trace(&mut self) {
        self.io_trace = Some(Vec::new());
    }

    /// Stop tracing and return the captured I/O events.
    pub fn take_io_trace(&mut self) -> Vec<IoEvent> {
        self.io_trace.take().unwrap_or_default()
    }
}

impl AquariusState {
    /// Firmware retained in the live save payload.
    pub fn bios(&self) -> &[u8] {
        &self.rom
    }
    /// Character generator retained in the live save payload.
    pub fn character_rom(&self) -> &[u8] {
        &self.char_rom
    }
    /// Cartridge retained in the live save payload.
    pub fn cartridge(&self) -> &[u8] {
        &self.cart_rom
    }
    /// Installed expansion; the board itself is unchanged.
    pub fn expansion_kb(&self) -> usize {
        self.expansion_ram.len() / 1024
    }
}
mod board;
pub use board::{AquariusBoard, AquariusCore};
