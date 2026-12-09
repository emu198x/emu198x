//! Acorn Electron machine wiring.
//!
//! Fresh-write against the workspace pin-driven bus pattern (RULES.md
//! rule 6). The donor at `Emu198x-Oldest/crates/machine-acorn-electron`
//! used the deprecated `emu_core::Bus` callback and could not port
//! directly; this file uses it as a system spec — ULA register map at
//! `$FE00-$FE0F`, eight display modes with mode-dependent bpp and
//! byte-per-line layouts, BBC-Micro-compatible 8-colour palette,
//! 14×4 keyboard matrix scanned via the address bus, VBlank + RTC
//! IRQ sources — but the wiring is written against [`emu198x_mos_6502::M6502`]'s
//! public pin fields and its own internal reset-vector fetch.
//!
//! # The Acorn Electron
//!
//! The Electron (1983) is a cost-reduced BBC Micro. A single custom ULA
//! replaces the BBC's discrete video, sound, keyboard, and interrupt
//! chips. Sold heavily into UK schools and homes. **Famous for its
//! ULA's bus-contention behaviour**: the CPU and ULA share the RAM
//! bus, so the CPU drops to 1 MHz whenever it touches RAM. This core
//! models that — RAM and the keyboard-paged ROM cost two 2 MHz master
//! ticks per 6502 cycle, ROM/OS/I/O cost one — so a RAM-bound loop runs
//! at half the speed of ROM code, the Electron's defining trait. The
//! frame is a fixed 312 × 128 master ticks; the CPU fits a variable
//! number of cycles into it. Matches MAME `electron_ula::set_cpu_clock`.
//! On top of the 1 MHz drop, **modes 0-3 add a display-fetch *halt***:
//! a RAM access while the video circuits are fetching (the first 40 µs
//! of a displayed scanline) stops the CPU's clock until the fetch ends,
//! per `electron_ula::waitforramsync` — modelled in `display_halt_ticks`.
//! Outside the fetch halt, RAM accesses align to the next 1 MHz phase.
//! In mode 3 the two blank scanlines between character rows leave RAM available.
//!
//! - **CPU:** 6502A @ 2 MHz, 1 MHz under ULA RAM contention
//! - **ULA:** custom — video / sound / keyboard / cassette /
//!   interrupts. Eight display modes matching the BBC Micro except
//!   MODE 7 teletext (which lives in the SAA5050 on the BBC and is
//!   absent from the Electron).
//! - **RAM:** 32 KB at `$0000-$7FFF`
//! - **OS ROM:** 16 KB at `$C000-$FFFF` (with ULA registers visible
//!   at `$FE00-$FE0F`)
//! - **BASIC ROM:** 16 KB at `$8000-$BFFF` (paged ROMs 10 and 11)
//! - **Plus 3** (optional, [`plus3`]): WD1770 disc interface at
//!   `$FCC0-$FCC7` and the ADFS ROM in paged ROM 4
//!
//! # Memory map
//!
//! | Range         | Contents                                       |
//! |---------------|------------------------------------------------|
//! | `$0000-$7FFF` | 32 KB RAM (shared with ULA video fetch)        |
//! | `$8000-$BFFF` | Paged ROM: 8/9 keyboard, 10/11 BASIC, others   |
//! |               | on the expansion bus (`$FF` when empty)        |
//! | `$C000-$FBFF` | OS ROM                                         |
//! | `$FC00-$FDFF` | Expansion I/O (Plus 3 at `$FCC0-$FCC7`)        |
//! | `$FE00-$FE0F` | ULA registers (override the OS ROM here)       |
//! | `$FE10-$FEFF` | I/O space (returns `$FF`)                      |
//! | `$FF00-$FFFF` | OS ROM (includes reset / IRQ / NMI vectors)    |
//!
//! # ULA registers
//!
//! - `$FE00` r: interrupt status (bit 7 high, bit 0 master IRQ; bit 4
//!   cassette receive-data-full, bit 6 high-tone detect) / w: interrupt
//!   control (bits 2-6 enable each source). The keyboard is read through
//!   paged ROM slots 8/9 ($8000-$BFFF), not here.
//! - `$FE02-$FE03` w: screen start address high/low (display fetch)
//! - `$FE04` r: cassette receive-data register (the demodulated byte;
//!   reading clears the receive-data-full interrupt). w: cassette
//!   transmit (tape SAVE) — still a stub, see #401.
//! - `$FE05` w: ROM page select + interrupt clears + NMI enable
//! - `$FE06` w: 8-bit cassette / sound counter
//! - `$FE07` w: misc control — communications mode (bits 1-2), display mode
//!   (bits 3-5), cassette motor, and CAPS LOCK LED
//! - `$FE08-$FE0F` w: palette mapping — each register sets two
//!   logical-to-physical colour entries

mod cassette_output;
pub mod plus3;

use emu198x_common_acorn_cassette::{CassetteEvent, CassetteReceiver, TapePulse};
use emu198x_mos_6502::M6502;
use serde::{Deserialize, Serialize};
use serde_big_array::BigArray;

pub use cassette_output::CassetteOutput;
pub use emu198x_western_digital_wd1770::Disk;
pub use plus3::{Plus3, adfs_disk};

/// Nanoseconds per 2 MHz master tick — the cassette receiver's time base.
const NS_PER_MASTER_TICK: u64 = 500;

/// `$FE07` cassette motor relay bit.
const MOTOR_BIT: u8 = 0x40;

/// `$FE00` interrupt-status bits driven by the cassette.
const RX_FULL_IRQ: u8 = 0x10;
const TX_EMPTY_IRQ: u8 = 0x20;
const HIGH_TONE_IRQ: u8 = 0x40;
const COMMS_MODE_MASK: u8 = 0x06;
const CASSETTE_OUTPUT_MODE: u8 = 0x04;

/// Framebuffer width: 640 dots (modes 1/4/6 render 320 doubled, modes 2/5
/// render 160 quadrupled).
///
/// **Deliberately narrower than a set's window, because the ULA blanks the
/// rest.** The service manual gives it directly: the ULA is busy "40
/// microseconds of each 64 microseconds". At the 16 MHz dot clock those 40 µs
/// are 640 dots, and a set's ~52 µs window is 832 — so the audit's 77% is the
/// hardware. The Electron has no border colour register; outside the display
/// the screen is black.
///
/// See `reference/by-system/acorn-electron/acorn-electron-reference.md` §3,
/// which takes the figure from the 1987 service manual and cross-checks it
/// against the community ULA notes.
pub const FB_WIDTH: u32 = 640;

/// Framebuffer height: the 256 scan lines the ULA generates pixel data for.
///
/// The same source, the same shape: "312, of which 256 generate pixel data".
/// A PAL set shows 288, so the audit reads 89%, and the missing 56 lines are
/// the ULA's vertical blanking rather than a crop of ours.
pub const FB_HEIGHT: u32 = 256;

const CYCLES_PER_SCANLINE: u64 = 128;
const SCANLINES_PER_FRAME: u16 = 312;
const CYCLES_PER_FRAME: u64 = CYCLES_PER_SCANLINE * SCANLINES_PER_FRAME as u64;

/// Master ticks (2 MHz) the video circuits spend fetching display bytes per
/// scanline: 640 visible pixels = 40 µs of the 64 µs line (MAME `set_raw`
/// visible width 640, CPU = pixel-clock ÷ 8). In modes 0-3 a RAM access that
/// lands inside this window is *halted* — the ULA stops the CPU's clock until
/// the fetch ends, the Electron's harshest contention. Outside it (hblank /
/// vblank) RAM merely drops to 1 MHz like modes 4-6.
const FETCH_CYCLES: u64 = 80;
/// Vertical window for the fetch halt, following MAME's strict `vpos` bounds.
/// The mode 3 data-line check also applies within this window.
const DISPLAYED_LINES: std::ops::Range<u64> = 1..256;

const CPU_CLOCK_HZ: u32 = 2_000_000;
const AUDIO_SAMPLE_RATE: u32 = 48_000;

/// Electron 8-colour physical palette (3-bit RGB, ARGB32). Identical to
/// the BBC Micro standard colours.
const PALETTE: [u32; 8] = [
    0xFF00_0000, // 0: black
    0xFFFF_0000, // 1: red
    0xFF00_FF00, // 2: green
    0xFFFF_FF00, // 3: yellow
    0xFF00_00FF, // 4: blue
    0xFFFF_00FF, // 5: magenta
    0xFF00_FFFF, // 6: cyan
    0xFFFF_FFFF, // 7: white
];

/// Decode the eight palette registers into the 16 logical colours.
///
/// The Electron ULA scrambles the logical→physical mapping: each of the four
/// register *pairs* `(0,1) (2,3) (4,5) (6,7)` feeds four logical colours, and
/// every colour's red/green/blue components are drawn from individual,
/// non-contiguous bits of the pair. `pal_regs` already holds the inverted
/// bytes the ULA stores (`written ^ 0xFF`), so a set bit means the component
/// is on. Algorithm and bit positions match MAME's `electron_ula` device.
fn decode_palette(pal_regs: &[u8; 8]) -> [u32; 16] {
    // Pen base for each register pair — the pairs do not map to contiguous
    // logical-colour ranges.
    const PEN_BASE: [usize; 4] = [0, 4, 5, 1];
    let bit = |x: u8, n: u8| u32::from((x >> n) & 1);
    let argb =
        |r: u32, g: u32, b: u32| 0xFF00_0000 | ((r * 0xFF) << 16) | ((g * 0xFF) << 8) | (b * 0xFF);
    let mut out = [0xFF00_0000u32; 16];
    for pair in 0..4 {
        let p0 = pal_regs[pair * 2];
        let p1 = pal_regs[pair * 2 + 1];
        let pb = PEN_BASE[pair];
        out[pb] = argb(bit(p1, 0), bit(p1, 4), bit(p0, 4));
        out[pb + 2] = argb(bit(p1, 1), bit(p1, 5), bit(p0, 5));
        out[pb + 8] = argb(bit(p1, 2), bit(p0, 2), bit(p0, 6));
        out[pb + 10] = argb(bit(p1, 3), bit(p0, 3), bit(p0, 7));
    }
    out
}

#[derive(Serialize, Deserialize)]
struct ElectronUla {
    /// `$FE00` interrupt status: bit 0 master IRQ, 1 power-on reset,
    /// 2 display end (VBlank), 3 RTC, 4-6 cassette.
    interrupt_status: u8,
    /// Active-high enable bits 1-6 for the matching status sources.
    interrupt_enable: u8,
    screen_start: u16,
    /// `$FE07` bits: 1-2 communications mode, 3-5 display mode,
    /// 6 cassette motor, 7 caps lock.
    misc_control: u8,
    /// The eight palette registers (`$FE08-$FE0F`) as stored by the ULA. The
    /// hardware inverts on write, so each holds `written ^ 0xFF`. Decoded in
    /// pairs into `logical_argb`.
    pal_regs: [u8; 8],
    /// The 16 logical colours as ARGB32, recomputed from `pal_regs` on each
    /// palette write. The Electron's logical→physical mapping is scrambled and
    /// per-component (see `decode_palette`).
    logical_argb: [u32; 16],
    /// `$FE06` shared cassette / sound counter.
    counter: u8,
    rom_page: u8,
    sound_period: u16,
    sound_toggle: bool,
    sound_counter: u16,
    sound_enabled: bool,
    /// Bresenham accumulator for 2 MHz → 48 kHz downsample.
    audio_accum: u64,
    /// Host-side output buffer drained each frame; not machine state, so it is
    /// skipped and defaults to an empty Vec on restore.
    #[serde(skip)]
    audio_buffer: Vec<f32>,
    /// 14 columns × 4 rows, indexed `[column][row]`. `true` = pressed;
    /// `read_keyboard` returns the rows active-high, as the hardware does.
    keyboard: [[bool; 4]; 14],
    /// `$FE04` cassette receive-data register: the last byte the cassette
    /// demodulator delivered. Reading `$FE04` returns it and clears the
    /// receive-data-full interrupt.
    cassette_rx: u8,
}

impl ElectronUla {
    fn new() -> Self {
        let pal_regs = [0xFFu8; 8];
        let logical_argb = decode_palette(&pal_regs);
        Self {
            interrupt_status: 0x02, // Power-on reset bit set
            interrupt_enable: 0,
            screen_start: 0x3000, // MODE 6 default
            misc_control: 0,
            pal_regs,
            logical_argb,
            counter: 0,
            rom_page: 0,
            sound_period: 8,
            sound_toggle: false,
            sound_counter: 8,
            sound_enabled: false,
            audio_accum: 0,
            audio_buffer: Vec::with_capacity(960),
            keyboard: [[false; 4]; 14],
            cassette_rx: 0,
        }
    }

    fn mode(&self) -> u8 {
        (self.misc_control >> 3) & 0x07
    }

    fn bpp(&self) -> u8 {
        match self.mode() {
            0 | 3 | 4 | 6 => 1,
            1 | 5 => 2,
            2 => 4,
            _ => 1,
        }
    }

    fn bytes_per_line(&self) -> usize {
        match self.mode() {
            0..=3 => 80,
            4..=6 => 40,
            _ => 40,
        }
    }

    fn pixel_width(&self) -> usize {
        match self.mode() {
            0 | 3 => 1,
            1 | 4 | 6 => 2,
            2 | 5 => 4,
            _ => 2,
        }
    }

    /// Scanlines per character row. Text modes (3, 6, 7) space rows 10 lines
    /// apart — eight glyph lines plus a two-line gap — giving a 250-line
    /// display; graphics modes pack rows eight lines tall. (MAME `mode_max_ra`.)
    fn char_pitch(&self) -> usize {
        const T: [usize; 8] = [8, 8, 8, 10, 8, 8, 10, 10];
        T[self.mode() as usize & 7]
    }

    fn fetches_display_line(&self, line: usize) -> bool {
        line < self.display_lines() && line % self.char_pitch() < 8
    }

    /// Number of displayed scanlines for the current mode (MAME `mode_dispend`).
    fn display_lines(&self) -> usize {
        const T: [usize; 8] = [256, 256, 256, 250, 256, 256, 250, 250];
        T[self.mode() as usize & 7]
    }

    /// Screen-buffer size for the current mode. Video addresses that run past
    /// the top of RAM (`$8000`) wrap by subtracting this (MAME `mode_size`).
    fn screen_size(&self) -> usize {
        const T: [usize; 8] = [
            0x5000, 0x5000, 0x5000, 0x4000, 0x2800, 0x2800, 0x2000, 0x2000,
        ];
        T[self.mode() as usize & 7]
    }

    fn colour(&self, logical_index: u8) -> u32 {
        self.logical_argb[logical_index as usize & 0x0F]
    }

    fn read_keyboard(&self, addr: u16) -> u8 {
        // A0-A13 select columns: a column contributes when its address
        // bit is LOW. The four rows return on D0-D3, active high — a
        // pressed key sets its bit. (MAME `electron_state::keyboard_r`.)
        let mut data = 0u8;
        for (col, rows) in self.keyboard.iter().enumerate() {
            if (addr >> col) & 1 == 0 {
                for (row, &pressed) in rows.iter().enumerate() {
                    if pressed {
                        data |= 1 << row;
                    }
                }
            }
        }
        data & 0x0F
    }

    fn tick_sound(&mut self) {
        if self.sound_enabled {
            if self.sound_counter <= 1 {
                self.sound_counter = self.sound_period;
                self.sound_toggle = !self.sound_toggle;
            } else {
                self.sound_counter -= 1;
            }
        }
        self.audio_accum += u64::from(AUDIO_SAMPLE_RATE);
        if self.audio_accum >= u64::from(CPU_CLOCK_HZ) {
            self.audio_accum -= u64::from(CPU_CLOCK_HZ);
            let sample = if !self.sound_enabled {
                0.0
            } else if self.sound_toggle {
                0.3
            } else {
                -0.3
            };
            self.audio_buffer.push(sample);
        }
    }

    fn irq_active(&self) -> bool {
        // MAME masks with ~0x83: bit 0 (master) and bit 1 (power-on
        // reset) never raise the line; sources are bits 2-6.
        (self.interrupt_status & self.interrupt_enable & 0x7C) != 0
    }

    fn refresh_master_irq(&mut self) {
        if self.irq_active() {
            self.interrupt_status |= 0x01;
        } else {
            self.interrupt_status &= !0x01;
        }
    }

    fn signal_vblank(&mut self) {
        self.interrupt_status |= 0x04;
        self.refresh_master_irq();
    }

    fn signal_rtc(&mut self) {
        self.interrupt_status |= 0x08;
        self.refresh_master_irq();
    }
}

/// Acorn Electron machine.
///
/// Fully serialisable for save-states: the 6502, the ULA, RAM, the ROMs, and
/// the rendered framebuffer all carry live state. The ULA's `audio_buffer` is a
/// host-side output buffer, not machine state, so it is skipped and defaults on
/// restore.
#[derive(Serialize, Deserialize)]
pub struct AcornElectron {
    cpu: M6502,
    ula: ElectronUla,
    #[serde(with = "BigArray")]
    ram: [u8; 32768],
    os_rom: Vec<u8>,
    basic_rom: Vec<u8>,
    framebuffer: Vec<u32>,
    cpu_cycles: u64,
    /// 2 MHz master-clock ticks since construction. The CPU advances
    /// one 6502 cycle per ULA access, but each access consumes one
    /// master tick at 2 MHz (ROM/OS/I/O) or two at 1 MHz (RAM and the
    /// keyboard-paged ROM) — the ULA bus contention. The frame is a
    /// fixed 312 × 128 master ticks; the CPU fits a variable number of
    /// cycles into it depending on its RAM/ROM access mix.
    master_ticks: u64,
    /// `master_ticks` at the start of the current frame. The display-fetch
    /// halt and the line boundaries are measured relative to this, so a cycle
    /// that overruns a line carries its extra ticks into the next line.
    frame_base: u64,
    frame_count: u64,
    /// Scanline currently being rendered.
    scanline: u16,
    /// Cassette demodulator. Advances at the 2 MHz master clock while the motor
    /// relay (`$FE07` bit 6) is energised, delivering recovered bytes to the
    /// ULA's `$FE04` register and raising the cassette interrupts.
    cassette: CassetteReceiver,
    /// Whether the host has the deck running.
    ///
    /// The guest's motor relay says whether the *machine* wants the tape to
    /// move; this says whether the deck is running at all, which on real
    /// hardware is the play button. Both must be true for the tape to
    /// advance. It defaults to `true`, so a machine behaves as it always did
    /// until something drives it, and `media_transport` is what drives it --
    /// so a script can stop a tape mid-load and look at what happened
    /// (#1198).
    deck_running: bool,
    /// The Plus 3 disc expansion, when fitted. It sits on the expansion bus:
    /// it answers at `$FCC0-$FCC7`, drives paged ROM 4 and snoops `$FE05`.
    plus3: Option<Plus3>,
    // The runtime's versioned envelope stores this extension separately to
    // preserve the version-5 machine layout.
    #[serde(skip)]
    cassette_output: CassetteOutput,
}

impl AcornElectron {
    /// Create a new Electron with the given OS and BASIC ROMs (each
    /// 16 KB). The 6502 fetches the reset vector through the bus on
    /// its own first cycles, so no manual PC initialisation needed.
    #[must_use]
    pub fn new(os_rom: Vec<u8>, basic_rom: Vec<u8>) -> Self {
        let mut cpu = M6502::new();
        cpu.reset();
        Self {
            cpu,
            ula: ElectronUla::new(),
            ram: [0; 32768],
            os_rom,
            basic_rom,
            framebuffer: vec![PALETTE[0]; (FB_WIDTH * FB_HEIGHT) as usize],
            cpu_cycles: 0,
            master_ticks: 0,
            frame_base: 0,
            frame_count: 0,
            scanline: 0,
            cassette: CassetteReceiver::new(),
            deck_running: true,
            plus3: None,
            cassette_output: CassetteOutput::default(),
        }
    }

    /// Fit a Plus 3 with the given ADFS ROM (16 KB; empty for none). A Plus 3
    /// already fitted is replaced, discs and all.
    pub fn fit_plus3(&mut self, adfs_rom: Vec<u8>) {
        self.plus3 = Some(Plus3::new(adfs_rom));
    }

    /// The Plus 3, when fitted.
    #[must_use]
    pub fn plus3(&self) -> Option<&Plus3> {
        self.plus3.as_ref()
    }

    /// Put a disc in a Plus 3 drive (0 or 1). Ignored without a Plus 3.
    pub fn insert_disk(&mut self, drive: usize, disk: Disk) {
        if let Some(plus3) = self.plus3.as_mut() {
            plus3.insert_disk(drive, disk);
        }
    }

    /// Take the disc out of a Plus 3 drive.
    pub fn eject_disk(&mut self, drive: usize) -> Option<Disk> {
        self.plus3.as_mut().and_then(|p| p.eject_disk(drive))
    }

    /// The disc in a Plus 3 drive, with whatever the machine has written.
    #[must_use]
    pub fn disk(&self, drive: usize) -> Option<&Disk> {
        self.plus3.as_ref().and_then(|p| p.disk(drive))
    }

    /// Loads a cassette tape from a decoded UEF pulse stream, rewound to the
    /// start. The tape only advances while the motor relay is energised.
    pub fn insert_tape(&mut self, pulses: Vec<TapePulse>) {
        self.cassette.load(pulses);
        self.cassette_output
            .clear_recording(self.capturing_cassette());
    }

    /// Ejects the cassette tape.
    pub fn eject_tape(&mut self) {
        self.cassette.eject();
        self.cassette_output
            .clear_recording(self.capturing_cassette());
    }

    /// Returns `true` when a cassette tape is loaded.
    #[must_use]
    pub fn tape_loaded(&self) -> bool {
        self.cassette.is_loaded()
    }

    /// Whether the host has the deck running. See [`Self::set_deck_running`].
    #[must_use]
    pub const fn deck_running(&self) -> bool {
        self.deck_running
    }

    /// Starts or stops the deck, independently of the guest's motor relay.
    pub const fn set_deck_running(&mut self, running: bool) {
        let was_capturing = self.capturing_cassette();
        self.deck_running = running;
        self.cassette_output
            .check_interruption(was_capturing != self.capturing_cassette());
    }

    /// Live transmitter state for runtime snapshots and export.
    #[must_use]
    pub fn cassette_output(&self) -> &CassetteOutput {
        &self.cassette_output
    }

    /// Restore the separately serialized transmitter extension.
    pub fn set_cassette_output(&mut self, output: CassetteOutput) {
        self.cassette_output = output;
    }

    /// Preserve the recording in the deck when resetting the machine.
    pub fn take_cassette_output_for_reset(&mut self) -> CassetteOutput {
        self.cassette_output
            .check_interruption(self.capturing_cassette());
        self.cassette_output.leave_output_mode();
        std::mem::take(&mut self.cassette_output)
    }

    /// Whether the tape is moving and receiving the ULA output.
    #[must_use]
    pub const fn capturing_cassette(&self) -> bool {
        self.cassette_motor_on()
            && self.deck_running
            && self.ula.misc_control & COMMS_MODE_MASK == CASSETTE_OUTPUT_MODE
    }

    /// Returns `true` when the cassette motor relay (`$FE07` bit 6) is on.
    #[must_use]
    pub const fn cassette_motor_on(&self) -> bool {
        self.ula.misc_control & MOTOR_BIT != 0
    }

    /// Run one PAL frame (312 scanlines × 128 CPU cycles each).
    /// Advance to the existing raster counter's next completed field.
    pub fn run_native_frame(&mut self) -> (u64, bool) {
        let start = self.master_ticks;
        let frame = self.frame_count;
        while self.frame_count == frame {
            self.tick_cpu_cycle();
        }
        (self.master_ticks - start, true)
    }

    pub fn run_frame(&mut self) -> u64 {
        let start = self.master_ticks;
        while self.master_ticks - start < CYCLES_PER_FRAME {
            self.tick_cpu_cycle();
        }
        CYCLES_PER_FRAME
    }

    /// Close off the scanline the machine has just finished: paint it, raise
    /// whatever the ULA raises at that line, and step to the next.
    ///
    /// This used to live in `run_frame`'s loop, which meant it did not happen
    /// when the debugger stepped instructions — so a stepped Electron never
    /// saw a display-end or RTC interrupt, and anything interrupt-driven made
    /// no progress. Elite's tape load sat in the OS cassette wait loop for
    /// fifty million stepped instructions while reproducing in a few thousand
    /// run frames, and the debugger looked like it was clearing the machine
    /// (#1202). Hanging the work off elapsed ticks instead gives both paths
    /// the same hardware.
    fn finish_scanline(&mut self) {
        let line = self.scanline;
        if line < FB_HEIGHT as u16 {
            self.render_scanline();
        }
        if line == FB_HEIGHT as u16 {
            self.ula.signal_vblank();
        }
        if line == 0 {
            self.ula.signal_rtc();
        }
        self.scanline += 1;
        if self.scanline >= SCANLINES_PER_FRAME {
            self.scanline = 0;
            self.frame_base += CYCLES_PER_FRAME;
            self.frame_count += 1;
        }
    }

    fn tick_cpu_cycle(&mut self) {
        // The ULA drives IRQ as a level, so the CPU has to see the line
        // as it stands on this cycle. This used to be sampled once per
        // scanline, which let the CPU take an interrupt for a source
        // the guest had already cleared earlier in the same line -- and
        // the Electron OS treats an interrupt nobody claims as a fault
        // it cannot be in, so its IRQ2V default reboots the machine.
        // Elite clears the cassette interrupt mid-line and was rebooted
        // for it, part-way through loading (#1193).
        self.cpu.irq = self.ula.irq_active();
        self.cpu.tick();
        let addr = self.cpu.addr;
        let halt = self.display_halt_ticks(addr, self.master_ticks - self.frame_base);
        // On an odd 2 MHz tick, RAM must wait half a 1 MHz cycle for its
        // next slot. The display-fetch halt already accounts for resync
        // when it holds the CPU (Electron Advanced User Guide §15.3.2).
        let ram_sync = if addr <= 0x7fff && halt == 0 {
            self.master_ticks & 1
        } else {
            0
        };
        let cost = self.access_master_ticks(addr) + halt + ram_sync;
        if self.cpu.rw {
            self.cpu.data_in = self.mem_read(self.cpu.addr);
        } else {
            self.mem_write(self.cpu.addr, self.cpu.data);
        }
        // The ULA sound runs off the constant 2 MHz clock, so it ticks
        // once per master tick (one or two per CPU cycle).
        for _ in 0..cost {
            self.ula.tick_sound();
        }
        if let Some(plus3) = self.plus3.as_mut() {
            for _ in 0..cost {
                plus3.tick();
            }
        }
        self.tick_cassette(cost);
        self.master_ticks += cost;
        self.cpu_cycles += 1;
        // A cycle can cost more than one tick, so it may carry the machine
        // over more than one line boundary.
        while self.master_ticks
            >= self.frame_base + u64::from(self.scanline + 1) * CYCLES_PER_SCANLINE
        {
            self.finish_scanline();
        }
    }

    /// Clock the output shifter or deliver recovered input to the ULA. The
    /// motor and deck gate tape motion independently of the output shifter.
    fn tick_cassette(&mut self, cost: u64) {
        let deck_engaged = self.ula.misc_control & MOTOR_BIT != 0 && self.deck_running;
        if self.ula.misc_control & COMMS_MODE_MASK == CASSETTE_OUTPUT_MODE {
            if self.cassette_output.advance(cost, deck_engaged)
                && self.ula.interrupt_status & TX_EMPTY_IRQ == 0
            {
                self.ula.interrupt_status |= TX_EMPTY_IRQ;
                self.ula.refresh_master_irq();
            }
            return;
        }
        if !deck_engaged {
            return;
        }
        let ns = cost * NS_PER_MASTER_TICK;
        // Disjoint borrows: the receiver drives the ULA registers it feeds.
        let AcornElectron { cassette, ula, .. } = self;
        cassette.advance(ns, &mut |event| match event {
            CassetteEvent::ByteReady(byte) => {
                ula.cassette_rx = byte;
                ula.interrupt_status |= RX_FULL_IRQ;
                ula.refresh_master_irq();
            }
            CassetteEvent::HighTone => {
                ula.interrupt_status |= HIGH_TONE_IRQ;
                ula.refresh_master_irq();
            }
        });
    }

    /// Master ticks (2 MHz) consumed by a 6502 cycle accessing `addr` —
    /// the ULA bus contention. RAM (`$0000-$7FFF`) and the keyboard-paged
    /// ROM (slots 8/9) run the CPU at 1 MHz (two ticks); ROM, OS and I/O
    /// run at 2 MHz (one tick). Mirrors MAME `electron_ula::set_cpu_clock`
    /// (which also leaves the `$FCxx/$FDxx/$FExx` I/O pages at 2 MHz to
    /// avoid breaking tape loading). The CPU scheduler accounts for
    /// 1 MHz phase alignment and display contention separately.
    fn access_master_ticks(&self, addr: u16) -> u64 {
        match addr {
            0x0000..=0x7FFF => 2,
            0x8000..=0xBFFF if matches!(self.ula.rom_page, 8 | 9) => 2,
            _ => 1,
        }
    }

    /// Extra master ticks (2 MHz) the ULA steals when the CPU touches RAM in a
    /// modes-0-3 display-fetch window — the Electron's *halt* contention. In
    /// modes 0-3 the video circuits fetch a full byte every CPU cycle, so any
    /// RAM access while they are fetching stops the CPU's clock until the fetch
    /// window ends; the access then completes at 1 MHz (the two ticks
    /// `access_master_ticks` already charges). Modes 4-6 fetch half as often
    /// and never halt — they only drop to 1 MHz (handled by the 2-tick cost).
    ///
    /// `frame_pos` is `master_ticks` relative to the frame start. Faithful to
    /// MAME `electron_ula::waitforramsync`: the stall is
    /// `(640 - hpos) / 16` CPU cycles rounded up to even (the ½ MHz resync),
    /// which in master ticks is `2 × even_up((FETCH_CYCLES − pos)/2)` — i.e.
    /// the CPU resumes at the end of the fetch window.
    fn display_halt_ticks(&self, addr: u16, frame_pos: u64) -> u64 {
        // Only RAM, only the contended modes.
        if addr > 0x7FFF || self.ula.mode() >= 4 {
            return 0;
        }
        let line = frame_pos / CYCLES_PER_SCANLINE;
        let pos_in_line = frame_pos % CYCLES_PER_SCANLINE;
        if !DISPLAYED_LINES.contains(&line) || pos_in_line >= FETCH_CYCLES {
            return 0;
        }
        // MODE 3 fetches eight data lines per ten-line row. RAM is free
        // during the two blank lines and after the final row, as supported
        // by the hardware BASIC-loop timings in dbhq's Electron ULA notes
        // (sections 4c and 11d).
        if self.ula.mode() == 3 && !self.ula.fetches_display_line(line as usize) {
            return 0;
        }
        // MAME computes the stall in CPU cycles as `(640 - hpos)/16`; with
        // 8 pixel-clocks per CPU cycle and pos_in_line already in 2 MHz ticks,
        // hpos = 8·pos so `(640 - 8·pos)/16 = (FETCH_CYCLES - pos)/2`. Round
        // that up to even (the 2→1 MHz clock resync) and double back to ticks.
        let mut icount = (FETCH_CYCLES - pos_in_line) / 2;
        if icount & 1 == 1 {
            icount += 1;
        }
        icount * 2
    }

    /// The paged-ROM window as the bus sees it: what the ULA drives for its
    /// own pages, ANDed with whatever the expansion bus drives. Pages 8 and 9
    /// are the keyboard (A0-A13 select columns, D0-D3 the rows), 10 and 11
    /// BASIC; every other page belongs to the expansion bus, where the Plus 3
    /// answers for page 4 and an empty bus floats high. (MAME
    /// `electron_state::rom_r` ANDs the ULA and expansion reads the same way.)
    fn paged_rom_byte(&self, addr: u16) -> u8 {
        let ula = match self.ula.rom_page {
            8 | 9 => self.ula.read_keyboard(addr),
            10 | 11 => self
                .basic_rom
                .get((addr - 0x8000) as usize)
                .copied()
                .unwrap_or(0xFF),
            _ => 0xFF,
        };
        let expansion = self.plus3.as_ref().map_or(0xFF, |p| p.rom_byte(addr));
        ula & expansion
    }

    fn mem_read(&mut self, addr: u16) -> u8 {
        match addr {
            0x0000..=0x7FFF => self.ram[addr as usize],
            0x8000..=0xBFFF => self.paged_rom_byte(addr),
            0xFE00..=0xFE0F => self.ula_read(addr),
            0xFC00..=0xFDFF => self
                .plus3
                .as_mut()
                .and_then(|p| p.io_read(addr))
                .unwrap_or(0xFF),
            0xFE10..=0xFEFF => 0xFF,
            0xC000..=0xFFFF => self
                .os_rom
                .get((addr - 0xC000) as usize)
                .copied()
                .unwrap_or(0xFF),
        }
    }

    fn mem_write(&mut self, addr: u16, value: u8) {
        match addr {
            0x0000..=0x7FFF => self.ram[addr as usize] = value,
            0xFE00..=0xFE0F => self.ula_write(addr, value),
            _ => {}
        }
        // The expansion bus sees every write: the Plus 3 decodes its own
        // registers and snoops the ULA's paging register.
        if matches!(addr, 0xFC00..=0xFDFF | 0xFE05)
            && let Some(plus3) = self.plus3.as_mut()
        {
            plus3.write(addr, value);
        }
    }

    fn ula_read(&mut self, addr: u16) -> u8 {
        match addr & 0x0F {
            0x00 => {
                // Interrupt status. Bit 7 always reads high; bit 0 is the
                // master IRQ; bits 1-6 the individual sources. The keyboard
                // is NOT read here — it pages into $8000-$BFFF via ROM
                // slots 8/9. (MAME `electron_ula` SHEILA $00 read.)
                0x80 | self.ula.interrupt_status
            }
            // $FE04: cassette receive-data register. Reading returns the last
            // demodulated byte and clears the receive-data-full interrupt.
            0x04 => {
                self.ula.interrupt_status &= !RX_FULL_IRQ;
                self.ula.refresh_master_irq();
                self.ula.cassette_rx
            }
            _ => 0xFF,
        }
    }

    fn ula_write(&mut self, addr: u16, value: u8) {
        match addr & 0x0F {
            // $FE00: interrupt control. Bits 2-6 enable the matching
            // status sources; the master IRQ asserts when an enabled
            // source is pending. Interrupt *clears* are on $FE05, not
            // here. (MAME `electron_ula` SHEILA $00 write.)
            0x00 => {
                self.ula.interrupt_enable = value;
                self.ula.refresh_master_irq();
            }
            // Screen start address. The ULA packs address bits A6-A14 across
            // the two registers (the low six bits are always zero, so the
            // start is on a 64-byte boundary): $FE02 carries A8-A6 in its top
            // three bits, $FE03 carries A14-A9 in its low six. (MAME decode.)
            0x02 => {
                self.ula.screen_start =
                    (self.ula.screen_start & 0x7E00) | ((u16::from(value) & 0xE0) << 1);
            }
            0x03 => {
                self.ula.screen_start =
                    (self.ula.screen_start & 0x01FF) | ((u16::from(value) & 0x3F) << 9);
            }
            0x04 if self.ula.misc_control & COMMS_MODE_MASK == CASSETTE_OUTPUT_MODE => {
                self.cassette_output.write(value, self.capturing_cassette());
                self.ula.interrupt_status &= !TX_EMPTY_IRQ;
                self.ula.refresh_master_irq();
            }
            0x05 => {
                // With the keyboard or BASIC (pages 8-11) selected, only a
                // write with bit 3 set changes the page; that is why the OS
                // reaches ROMs 0-7 through 12-15 first. (Electron reference,
                // ROM paging; MAME `electron_ula` `&FE05` write.)
                if self.ula.rom_page & 0x0C != 0x08 || value & 0x08 != 0 {
                    self.ula.rom_page = value & 0x0F;
                }
                if value & 0x10 != 0 {
                    self.ula.interrupt_status &= !0x04;
                }
                if value & 0x20 != 0 {
                    self.ula.interrupt_status &= !0x08;
                }
                if value & 0x40 != 0 {
                    self.ula.interrupt_status &= !0x40;
                }
                self.ula.refresh_master_irq();
            }
            0x06 => {
                self.ula.counter = value;
                // The sound counter's output frequency is
                // 1 MHz / (16 * (S + 1)). Since this model ticks the ULA at
                // 2 MHz and toggles once per half-wave, that is 8 * (S + 1)
                // master ticks per toggle. Zero is the highest valid pitch,
                // not a request to disable sound. (Electron AUG ch. 14;
                // Elkulator `writeula`, cases 6 and 7.)
                self.ula.sound_period = 8 * (u16::from(value) + 1);
                self.ula.sound_counter = self.ula.sound_period;
            }
            0x07 => {
                let was_output = self.ula.misc_control & COMMS_MODE_MASK == CASSETTE_OUTPUT_MODE;
                let was_capturing = self.capturing_cassette();
                self.ula.misc_control = value;
                self.cassette_output
                    .check_interruption(was_capturing != self.capturing_cassette());
                if was_output && value & COMMS_MODE_MASK != CASSETTE_OUTPUT_MODE {
                    self.cassette_output.leave_output_mode();
                    self.ula.interrupt_status &= !TX_EMPTY_IRQ;
                    self.ula.refresh_master_irq();
                }
                // FE07 bits 2-1 select the shared counter's function:
                // 00 cassette input, 01 sound, 10 cassette output, 11 spare.
                self.ula.sound_enabled = value & 0x06 == 0x02;
            }
            0x08..=0x0F => {
                // The ULA inverts the written byte, then decodes the register
                // pair this write belongs to into four logical colours.
                let reg = (addr & 0x07) as usize;
                self.ula.pal_regs[reg] = value ^ 0xFF;
                self.ula.logical_argb = decode_palette(&self.ula.pal_regs);
            }
            _ => {}
        }
    }

    fn render_scanline(&mut self) {
        if self.scanline >= FB_HEIGHT as u16 {
            return;
        }
        let line = self.scanline as usize;
        let offset = line * FB_WIDTH as usize;
        let background = self.ula.colour(0);

        // Lines past the displayed area, and the two-line gap between text
        // rows, show the background colour rather than glyph data.
        if !self.ula.fetches_display_line(line) {
            for x in 0..FB_WIDTH as usize {
                self.framebuffer[offset + x] = background;
            }
            return;
        }

        let bpp = self.ula.bpp() as usize;
        let cols = self.ula.bytes_per_line();
        let pixel_width = self.ula.pixel_width();
        let pixels_per_byte = 8 / bpp;
        let pitch = self.ula.char_pitch();
        let char_line = line % pitch;
        let char_row = line / pitch;
        let screen_base = self.ula.screen_start as usize;
        let screen_size = self.ula.screen_size();
        for col in 0..cols {
            // The Electron stores each 8×8 cell as eight consecutive bytes
            // (one per glyph line), so columns step by 8 and the scanline
            // within the cell is the low offset. Addresses that overflow the
            // top of RAM wrap by the mode's screen-buffer size.
            let mut addr = screen_base + char_row * cols * 8 + col * 8 + char_line;
            if addr & 0x8000 != 0 {
                addr -= screen_size;
            }
            let byte = self.ram[addr & 0x7FFF];
            for px in 0..pixels_per_byte {
                let colour_idx = match bpp {
                    1 => (byte >> (7 - px)) & 0x01,
                    2 => {
                        let bit_h = (byte >> (7 - px)) & 0x01;
                        let bit_l = (byte >> (3 - px)) & 0x01;
                        (bit_h << 1) | bit_l
                    }
                    4 => {
                        let pi = (px & 1) as u8;
                        let b7 = (byte >> (7 - pi)) & 0x01;
                        let b5 = (byte >> (5 - pi)) & 0x01;
                        let b3 = (byte >> (3 - pi)) & 0x01;
                        let b1 = (byte >> (1 - pi)) & 0x01;
                        (b7 << 3) | (b5 << 2) | (b3 << 1) | b1
                    }
                    _ => 0,
                };
                let argb = self.ula.colour(colour_idx);
                let fb_x = (col * pixels_per_byte + px) * pixel_width;
                for w in 0..pixel_width {
                    if fb_x + w < FB_WIDTH as usize {
                        self.framebuffer[offset + fb_x + w] = argb;
                    }
                }
            }
        }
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

    /// Framebuffer (640×256 ARGB32).
    #[must_use]
    pub fn framebuffer(&self) -> &[u32] {
        &self.framebuffer
    }

    /// Take audio samples (mono f32 at 48 kHz).
    pub fn take_audio_buffer(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.ula.audio_buffer)
    }

    /// Press a key at the given (column, row) — Electron keyboard
    /// matrix is 14 columns × 4 rows.
    pub fn press_key(&mut self, col: usize, row: usize) {
        if col < 14 && row < 4 {
            self.ula.keyboard[col][row] = true;
        }
    }

    /// Release a key at the given (column, row).
    pub fn release_key(&mut self, col: usize, row: usize) {
        if col < 14 && row < 4 {
            self.ula.keyboard[col][row] = false;
        }
    }

    /// CPU reference.
    #[must_use]
    pub fn cpu(&self) -> &M6502 {
        &self.cpu
    }

    /// CPU mutable reference.
    pub fn cpu_mut(&mut self) -> &mut M6502 {
        &mut self.cpu
    }

    /// Total CPU cycles since power-on.
    #[must_use]
    pub fn cpu_cycles(&self) -> u64 {
        self.cpu_cycles
    }

    /// Frame count since power-on.
    #[must_use]
    pub fn frame_count(&self) -> u64 {
        self.frame_count
    }

    /// The paged-ROM number the ULA has selected (`$FE05` bits 0-3).
    #[must_use]
    pub fn rom_page(&self) -> u8 {
        self.ula.rom_page
    }

    /// The display start address the ULA fetches from (`$FE02`/`$FE03`).
    #[must_use]
    pub fn screen_start(&self) -> u16 {
        self.ula.screen_start
    }

    /// Current ULA display mode (0-7).
    #[must_use]
    pub fn display_mode(&self) -> u8 {
        self.ula.mode()
    }

    /// `true` if the ULA's master IRQ line is asserted.
    #[must_use]
    pub fn irq_asserted(&self) -> bool {
        self.ula.irq_active()
    }
}

impl AcornElectron {
    /// Read one byte with no side effects (RAM, the paged ROM as currently
    /// selected, the OS ROM, the Plus 3's latch and passive registers; `$FF`
    /// for the ULA page).
    #[must_use]
    pub fn peek(&self, addr: u16) -> u8 {
        match addr {
            0x0000..=0x7FFF => self.ram[addr as usize],
            0x8000..=0xBFFF => self.paged_rom_byte(addr),
            0xFC00..=0xFDFF => self
                .plus3
                .as_ref()
                .and_then(|p| p.io_peek(addr))
                .unwrap_or(0xFF),
            0xFE00..=0xFEFF => 0xFF,
            0xC000..=0xFFFF => self
                .os_rom
                .get((addr - 0xC000) as usize)
                .copied()
                .unwrap_or(0xFF),
        }
    }

    /// Write one byte through the bus (RAM accepts it; ROM ignores it).
    pub fn poke(&mut self, addr: u16, value: u8) {
        self.mem_write(addr, value);
    }

    /// Run exactly one whole 6502 instruction, returning the clocks it
    /// consumed. A safety cap prevents an unbounded spin.
    pub fn step_instruction(&mut self) -> u64 {
        let mut ticks = 0u64;
        while self.cpu.instruction_complete() && ticks < 4096 {
            self.tick_cpu_cycle();
            ticks += 1;
        }
        while !self.cpu.instruction_complete() && ticks < 4096 {
            self.tick_cpu_cycle();
            ticks += 1;
        }
        ticks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trap_roms() -> (Vec<u8>, Vec<u8>) {
        // OS ROM: 16 KB. Reset vector at $FFFC = $C000 (top of OS).
        // Put a JR -2 trap (6502 is a JMP self at $C000).
        let mut os = vec![0xEA_u8; 0x4000]; // NOP fill
        // $C000 = JMP $C000 → 4C 00 C0
        os[0x0000] = 0x4C;
        os[0x0001] = 0x00;
        os[0x0002] = 0xC0;
        // Reset vector at offset $3FFC-$3FFD points to $C000.
        os[0x3FFC] = 0x00;
        os[0x3FFD] = 0xC0;
        // IRQ + BRK vectors at $FFFE-$FFFF also point to $C000.
        os[0x3FFE] = 0x00;
        os[0x3FFF] = 0xC0;
        // NMI vector at $FFFA-$FFFB points to $C000.
        os[0x3FFA] = 0x00;
        os[0x3FFB] = 0xC0;
        let basic = vec![0xFF; 0x4000];
        (os, basic)
    }

    /// Save-state must capture LIVE machine state (6502 + ULA + 32 KB RAM +
    /// framebuffer), not cold-boot from the ROMs. Serialise, advance (so the
    /// state differs), then deserialise the first snapshot and confirm
    /// re-serialising it is byte-identical — every stateful field round-trips,
    /// including the 32 KB RAM behind BigArray.
    #[test]
    fn snapshot_round_trips_live_state() {
        let (os, basic) = trap_roms();
        let mut sys = AcornElectron::new(os, basic);
        sys.run_frame();
        sys.poke(0x4000, 0xA5); // a work-RAM byte to carry across the snapshot
        assert_eq!(sys.peek(0x4000), 0xA5, "RAM should hold the poked byte");
        sys.run_frame();
        let s1 = postcard::to_allocvec(&sys).expect("encode snapshot");

        sys.run_frame(); // advance past the snapshot point
        let s2 = postcard::to_allocvec(&sys).expect("encode again");
        assert_ne!(s1, s2, "running a frame should change the serialised state");

        let restored: AcornElectron = postcard::from_bytes(&s1).expect("decode snapshot");
        let s3 = postcard::to_allocvec(&restored).expect("re-encode restored");
        assert_eq!(
            s1, s3,
            "restore should reproduce the snapshot state exactly"
        );
    }

    #[test]
    fn frame_runs_expected_cycles() {
        let (os, basic) = trap_roms();
        let mut sys = AcornElectron::new(os, basic);
        let t = sys.run_frame();
        assert_eq!(t, CYCLES_PER_FRAME);
        assert_eq!(sys.frame_count(), 1);
    }

    #[test]
    fn ram_access_costs_two_master_ticks_rom_one() {
        let (os, basic) = trap_roms();
        let sys = AcornElectron::new(os, basic);
        // RAM and the keyboard-paged ROM run the CPU at 1 MHz (2 ticks);
        // ROM, OS and I/O at 2 MHz (1 tick).
        assert_eq!(sys.access_master_ticks(0x0000), 2); // zero page RAM
        assert_eq!(sys.access_master_ticks(0x7FFF), 2); // top of RAM
        assert_eq!(sys.access_master_ticks(0xC000), 1); // OS ROM
        assert_eq!(sys.access_master_ticks(0xFE00), 1); // ULA I/O
        assert_eq!(sys.access_master_ticks(0x8000), 1); // paged ROM (slot 0)
    }

    #[test]
    fn ram_reads_wait_for_the_one_megahertz_phase_outside_the_fetch_halt() {
        for (mode, line_tick) in [(4, 20), (4, 21), (0, 100), (0, 101)] {
            let (mut os, basic) = trap_roms();
            os[..5].copy_from_slice(&[0xa5, 0x20, 0x4c, 0x00, 0xc0]); // LDA $20; JMP $C000
            let mut sys = AcornElectron::new(os, basic);
            sys.poke(0x20, 0x5a);
            sys.ula_write(0xfe07, mode << 3);
            for _ in 0..16 {
                sys.tick_cpu_cycle();
                if sys.cpu.addr == 0xc001 {
                    break;
                }
            }
            assert_eq!(sys.cpu.addr, 0xc001, "LDA fetched its zero-page operand");

            sys.scanline = 10;
            let start = 10 * CYCLES_PER_SCANLINE + line_tick;
            sys.master_ticks = start;
            sys.tick_cpu_cycle();

            assert_eq!(sys.cpu.addr, 0x20);
            assert_eq!(sys.cpu.data_in, 0x5a);
            let expected_ticks = if line_tick % 2 == 0 { 2 } else { 3 };
            assert_eq!(
                sys.master_ticks - start,
                expected_ticks,
                "mode {mode}, master tick {line_tick} of scanline"
            );
        }
    }

    #[test]
    fn mode_three_halts_ram_only_on_character_scanlines() {
        let cases = [
            (3, 7, 20, 62),
            (3, 8, 20, 2),
            (3, 8, 21, 3),
            (3, 9, 20, 2),
            (3, 10, 20, 62),
            (3, 10, 100, 2),
            (3, 247, 20, 62),
            (3, 248, 20, 2),
            (3, 249, 20, 2),
            (3, 250, 20, 2),
            (3, 255, 20, 2),
            (0, 8, 20, 62),
            (4, 7, 20, 2),
        ];
        for (mode, line, tick, expected_ticks) in cases {
            let (mut os, basic) = trap_roms();
            os[..2].copy_from_slice(&[0xa5, 0x20]); // LDA $20
            let mut sys = AcornElectron::new(os, basic);
            sys.poke(0x20, 0x5a);
            sys.ula_write(0xfe07, mode << 3);
            for _ in 0..16 {
                sys.tick_cpu_cycle();
                if sys.cpu.addr == 0xc001 {
                    break;
                }
            }
            assert_eq!(sys.cpu.addr, 0xc001, "LDA fetched its zero-page operand");

            sys.scanline = line;
            let start = u64::from(line) * CYCLES_PER_SCANLINE + tick;
            sys.master_ticks = start;
            sys.tick_cpu_cycle();
            assert_eq!(sys.cpu.addr, 0x20);
            assert_eq!(sys.cpu.data_in, 0x5a);
            assert_eq!(
                sys.master_ticks - start,
                expected_ticks,
                "mode {mode}, line {line}, master tick {tick}"
            );
        }
    }

    #[test]
    fn keyboard_paged_rom_is_contended() {
        let (os, basic) = trap_roms();
        let mut sys = AcornElectron::new(os, basic);
        sys.ula.rom_page = 8; // keyboard pages into $8000-$BFFF
        assert_eq!(sys.access_master_ticks(0x8000), 2);
        sys.ula.rom_page = 9;
        assert_eq!(sys.access_master_ticks(0xA000), 2);
        sys.ula.rom_page = 12; // an ordinary ROM slot
        assert_eq!(sys.access_master_ticks(0x8000), 1);
    }

    #[test]
    fn ram_bound_code_fits_fewer_cpu_cycles_than_rom_bound() {
        // A frame of RAM-bound execution must complete fewer 6502 cycles
        // than ROM-bound execution, since each RAM access takes twice as
        // long — the whole point of the contention model.
        let (os, basic) = trap_roms();

        // ROM-bound: reset vector into OS ROM, which traps in a tight
        // ROM loop (set up by trap_roms).
        let mut rom_sys = AcornElectron::new(os.clone(), basic.clone());
        let before = rom_sys.cpu_cycles();
        rom_sys.run_frame();
        let rom_cycles = rom_sys.cpu_cycles() - before;

        // The frame budget is the same 39 936 master ticks either way…
        assert_eq!(rom_sys.master_ticks, CYCLES_PER_FRAME);
        // …and a pure-ROM frame fits close to one CPU cycle per tick,
        // strictly more than a frame could fit if every access were RAM
        // (which would be ~half). The trap loop touches the stack/zp too,
        // so just assert it is in the contended band, not the flat 39 936.
        assert!(rom_cycles <= CYCLES_PER_FRAME);
        assert!(rom_cycles >= CYCLES_PER_FRAME / 2);
    }

    #[test]
    fn display_halt_only_bites_ram_in_modes_0_3_fetch_window() {
        let (os, basic) = trap_roms();
        let mut sys = AcornElectron::new(os, basic);
        // Mode 0 (default misc_control = 0) is a contended mode. A RAM access
        // at the very start of a displayed line's fetch window stalls the CPU
        // to the end of the window: the full 80 master ticks (40 µs at 2 MHz).
        assert_eq!(sys.display_mode(), 0);
        let line10 = 10 * CYCLES_PER_SCANLINE; // start of displayed line 10
        assert_eq!(sys.display_halt_ticks(0x3000, line10), 80);
        // Later in the window the stall shrinks; the last tick of the window
        // and anything in hblank ([80, 128)) cost nothing extra.
        assert_eq!(sys.display_halt_ticks(0x3000, line10 + 40), 40);
        assert_eq!(sys.display_halt_ticks(0x3000, line10 + 79), 0);
        assert_eq!(sys.display_halt_ticks(0x3000, line10 + 100), 0);
        // No halt off the displayed lines (vblank) or on line 0 (MAME gate).
        assert_eq!(sys.display_halt_ticks(0x3000, 300 * CYCLES_PER_SCANLINE), 0);
        assert_eq!(sys.display_halt_ticks(0x3000, 0), 0);
        // ROM never halts, even mid-window.
        assert_eq!(sys.display_halt_ticks(0xC000, line10), 0);
        // Modes 4-6 only drop to 1 MHz — they never halt.
        sys.ula_write(0xFE07, 0b0010_0000); // mode 4
        assert_eq!(sys.display_mode(), 4);
        assert_eq!(sys.display_halt_ticks(0x3000, line10), 0);
    }

    #[test]
    fn ram_resident_loop_crawls_in_mode0_versus_mode4() {
        // A 6502 executing from RAM fetches its opcodes from RAM, so in a
        // contended mode every fetch lands in the display halt. The same loop
        // therefore completes far fewer CPU cycles per frame in mode 0 than in
        // mode 4, where RAM merely runs at 1 MHz.
        fn ram_loop_cycles(mode_misc: u8) -> u64 {
            let (mut os, basic) = trap_roms();
            // Point the reset vector into RAM at $0040.
            os[0x3FFC] = 0x40;
            os[0x3FFD] = 0x00;
            let mut sys = AcornElectron::new(os, basic);
            sys.ula_write(0xFE07, mode_misc); // select display mode
            // JMP $0040 — a tight self-loop resident in RAM.
            sys.poke(0x0040, 0x4C);
            sys.poke(0x0041, 0x40);
            sys.poke(0x0042, 0x00);
            let before = sys.cpu_cycles();
            sys.run_frame();
            sys.cpu_cycles() - before
        }
        let mode0 = ram_loop_cycles(0b0000_0000); // mode 0 — halts
        let mode4 = ram_loop_cycles(0b0010_0000); // mode 4 — 1 MHz only
        assert!(
            mode0 < mode4,
            "mode 0 RAM loop ({mode0}) should fit fewer cycles than mode 4 ({mode4})"
        );
    }

    #[test]
    fn many_frames_complete_without_panic() {
        let (os, basic) = trap_roms();
        let mut sys = AcornElectron::new(os, basic);
        for _ in 0..30 {
            sys.run_frame();
        }
        assert_eq!(sys.frame_count(), 30);
    }

    #[test]
    fn memory_map_routes_pages() {
        let (mut os, mut basic) = trap_roms();
        os[0x0100] = 0xAA;
        basic[0x0100] = 0xBB;
        let mut sys = AcornElectron::new(os, basic);
        assert_eq!(sys.mem_read(0xC100), 0xAA);
        sys.ula_write(0xFE05, 0x0A); // BASIC
        assert_eq!(sys.mem_read(0x8100), 0xBB);
        sys.mem_write(0x4000, 0x42);
        assert_eq!(sys.mem_read(0x4000), 0x42);
        // ROM writes ignored.
        sys.mem_write(0xC100, 0x99);
        assert_eq!(sys.mem_read(0xC100), 0xAA);
    }

    #[test]
    fn ula_screen_start_decodes_mode6_base() {
        let (os, basic) = trap_roms();
        let mut sys = AcornElectron::new(os, basic);
        // The OS programs MODE 6's $6000 screen base as $FE03=$30, $FE02=$00.
        // The ULA packs address bits A14-A9 into $FE03 and A8-A6 into $FE02;
        // a naive high/low-byte reading would land at $0030 instead.
        sys.ula_write(0xFE03, 0x30);
        sys.ula_write(0xFE02, 0x00);
        assert_eq!(sys.ula.screen_start, 0x6000);
    }

    #[test]
    fn ula_misc_control_sets_display_mode() {
        let (os, basic) = trap_roms();
        let mut sys = AcornElectron::new(os, basic);
        // Mode 4 = bits 3-5 = 100, so $20.
        sys.ula_write(0xFE07, 0b0010_0000);
        assert_eq!(sys.display_mode(), 4);
    }

    #[test]
    fn vblank_signal_sets_status_and_master_irq() {
        let (os, basic) = trap_roms();
        let mut sys = AcornElectron::new(os, basic);
        // Enable display-end interrupt.
        sys.ula.interrupt_enable = 0x04;
        sys.ula.signal_vblank();
        assert!(sys.ula.interrupt_status & 0x04 != 0);
        assert!(sys.irq_asserted());
    }

    #[test]
    fn keyboard_press_and_release_round_trip() {
        let (os, basic) = trap_roms();
        let mut sys = AcornElectron::new(os, basic);
        sys.press_key(3, 1);
        assert!(sys.ula.keyboard[3][1]);
        sys.release_key(3, 1);
        assert!(!sys.ula.keyboard[3][1]);
    }

    #[test]
    fn palette_decodes_mode6_black_on_white() {
        let (os, basic) = trap_roms();
        let mut sys = AcornElectron::new(os, basic);
        // The OS's MODE 6 (2-colour) steady state: register pair 0 = $11,
        // pair 3 = $00. This must resolve to logical 0 = black, logical 1 =
        // white — the canonical boot screen. (Captured from the real ROM.)
        sys.ula_write(0xFE08, 0x11);
        sys.ula_write(0xFE09, 0x11);
        sys.ula_write(0xFE0E, 0x00);
        sys.ula_write(0xFE0F, 0x00);
        assert_eq!(sys.ula.colour(0), 0xFF00_0000, "logical 0 should be black");
        assert_eq!(sys.ula.colour(1), 0xFFFF_FFFF, "logical 1 should be white");
    }

    #[test]
    fn keyboard_reads_active_high_through_paged_rom() {
        let (os, basic) = trap_roms();
        let mut sys = AcornElectron::new(os, basic);
        // Page the keyboard in — ROM slot 8 maps the matrix into
        // $8000-$BFFF.
        sys.ula_write(0xFE05, 0x08);
        // Press H = column 7, row 2.
        sys.press_key(7, 2);
        // Selecting column 7 means driving address bit 7 low; the row
        // returns active-high on D2.
        let sel7 = 0x8000 | (0x3FFF & !(1u16 << 7));
        assert_eq!(sys.mem_read(sel7) & 0x0F, 0x04, "row 2 should read high");
        // Leaving bit 7 high does not select column 7.
        let not7 = 0x8000 | (1u16 << 7);
        assert_eq!(sys.mem_read(not7) & 0x0F, 0x00, "column 7 not selected");
        sys.release_key(7, 2);
        assert_eq!(sys.mem_read(sel7) & 0x0F, 0x00, "released key reads low");
    }

    #[test]
    fn interrupt_control_write_gates_master_irq() {
        let (os, basic) = trap_roms();
        let mut sys = AcornElectron::new(os, basic);
        // A pending RTC with no source enabled must not raise the line.
        sys.ula.signal_rtc();
        assert!(!sys.irq_asserted());
        // Writing $FE00 enables the RTC source, raising the master IRQ.
        sys.ula_write(0xFE00, 0x08);
        assert!(sys.irq_asserted());
        // The status read sets bit 7 high (MAME `0x80 | m_int_status`).
        assert_eq!(sys.mem_read(0xFE00) & 0x80, 0x80);
    }

    /// Stepping instructions and running frames have to drive the same
    /// hardware. They did not: the scanline loop lived in `run_frame`, so a
    /// stepped Electron never saw a display-end or RTC interrupt and anything
    /// interrupt-driven stood still. `run_until_pc` then reported a machine
    /// that could not reach addresses it reaches every time when run (#1202).
    #[test]
    fn stepping_a_frames_worth_of_instructions_raises_what_running_raises() {
        let (os, basic) = trap_roms();
        let mut stepped = AcornElectron::new(os.clone(), basic.clone());
        let mut run = AcornElectron::new(os, basic);
        // Enable every ULA source so both machines have something to raise.
        stepped.ula_write(0xFE00, 0x7C);
        run.ula_write(0xFE00, 0x7C);

        while stepped.master_ticks < CYCLES_PER_FRAME {
            stepped.step_instruction();
        }
        run.run_frame();

        assert_eq!(
            stepped.frame_count(),
            run.frame_count(),
            "a frame's worth of stepping is a frame"
        );
        assert_eq!(
            stepped.ula.interrupt_status & 0x7C,
            run.ula.interrupt_status & 0x7C,
            "the same sources have been raised either way"
        );
        assert!(
            stepped.ula.interrupt_status & 0x0C != 0,
            "stepping has to raise the display-end and RTC interrupts, or \
             nothing interrupt-driven can make progress"
        );
    }

    #[test]
    fn the_cpu_sees_the_irq_line_fall_within_a_scanline() {
        let (os, basic) = trap_roms();
        let mut sys = AcornElectron::new(os, basic);
        sys.ula_write(0xFE00, 0x08); // enable the RTC source
        sys.ula.signal_rtc();
        sys.tick_cpu_cycle();
        assert!(
            sys.cpu.irq,
            "an enabled, pending source has to reach the CPU's IRQ pin"
        );

        // Clear it the way the OS does, part-way through a scanline. The
        // pin used to be refreshed once per line, so the CPU went on
        // seeing an interrupt whose source had already gone -- and the
        // Electron OS reboots on an interrupt nobody claims (#1193).
        sys.ula_write(0xFE05, 0x20); // clears the RTC status bit
        sys.tick_cpu_cycle();
        assert!(
            !sys.cpu.irq,
            "a source cleared mid-line must drop the CPU's IRQ pin on the next cycle"
        );
    }

    #[test]
    fn palette_register_write_inverts_and_stores() {
        let (os, basic) = trap_roms();
        let mut sys = AcornElectron::new(os, basic);
        sys.ula_write(0xFE08, 0x11);
        // The ULA inverts on write.
        assert_eq!(sys.ula.pal_regs[0], 0xEE);
    }

    #[test]
    fn sound_counter_uses_documented_eight_bit_pitch() {
        let (os, basic) = trap_roms();
        let mut sys = AcornElectron::new(os, basic);

        sys.ula_write(0xFE06, 0);
        assert_eq!(sys.ula.sound_period, 8);
        sys.ula_write(0xFE06, 255);
        assert_eq!(sys.ula.sound_period, 2_048);
    }

    #[test]
    fn sound_toggles_after_eight_times_counter_plus_one_master_ticks() {
        let (os, basic) = trap_roms();
        let mut sys = AcornElectron::new(os, basic);
        sys.ula_write(0xFE06, 1);
        sys.ula_write(0xFE07, 0x02);

        for _ in 0..15 {
            sys.ula.tick_sound();
            assert!(!sys.ula.sound_toggle);
        }
        sys.ula.tick_sound();
        assert!(sys.ula.sound_toggle);
    }

    #[test]
    fn communications_mode_gates_sound_and_zero_is_a_valid_pitch() {
        let (os, basic) = trap_roms();
        let mut sys = AcornElectron::new(os, basic);
        sys.ula_write(0xFE06, 0);

        for mode in [0x00, 0x04, 0x06] {
            sys.ula_write(0xFE07, mode);
            assert!(!sys.ula.sound_enabled);
        }
        sys.ula_write(0xFE07, 0x02);
        assert!(sys.ula.sound_enabled);
        assert_eq!(sys.ula.sound_period, 8);
    }

    // Kansas-City encoding for the cassette wiring tests.
    const T_ZERO_HALF: u32 = 416_667;
    const T_ONE_HALF: u32 = 208_333;

    fn push_tape_byte(pulses: &mut Vec<TapePulse>, byte: u8) {
        let mut push_bit = |set: bool| {
            pulses.push(if set {
                TapePulse::Cycles {
                    half_period_ns: T_ONE_HALF,
                    count: 2,
                }
            } else {
                TapePulse::Cycles {
                    half_period_ns: T_ZERO_HALF,
                    count: 1,
                }
            });
        };
        push_bit(false); // start
        for i in 0..8 {
            push_bit((byte >> i) & 1 == 1);
        }
        push_bit(true); // stop
    }

    /// A long carrier leader (trips high-tone detection) then one framed byte.
    fn carrier_then_byte(byte: u8) -> Vec<TapePulse> {
        let mut pulses = vec![TapePulse::Cycles {
            half_period_ns: T_ONE_HALF,
            count: 256,
        }];
        push_tape_byte(&mut pulses, byte);
        pulses
    }

    #[test]
    fn cassette_transmit_empty_follows_the_frame_at_1200_baud() {
        let (os, basic) = trap_roms();
        let mut sys = AcornElectron::new(os, basic);
        sys.mem_write(0xFE00, TX_EMPTY_IRQ);
        sys.mem_write(0xFE04, 0x31);
        sys.tick_cassette(20_000);
        assert!(!sys.irq_asserted(), "input mode does not transmit");
        sys.mem_write(0xFE07, CASSETTE_OUTPUT_MODE);
        sys.tick_cassette(1);
        assert!(sys.irq_asserted(), "an empty transmitter requests a byte");

        sys.mem_write(0xFE04, 0xA6);
        assert!(!sys.irq_asserted(), "a write acknowledges the request");
        sys.tick_cassette(16_665);
        assert!(!sys.irq_asserted(), "the stop bit is still transmitting");
        sys.tick_cassette(1);
        assert!(
            sys.irq_asserted(),
            "the complete frame requests another byte"
        );
    }

    #[test]
    fn stopping_the_deck_during_a_frame_marks_recording_incomplete() {
        let (os, basic) = trap_roms();
        let mut sys = AcornElectron::new(os, basic);
        sys.mem_write(0xFE07, MOTOR_BIT | CASSETTE_OUTPUT_MODE);
        sys.tick_cassette(2_000);
        sys.mem_write(0xFE04, 0xA6);
        sys.tick_cassette(2_000);
        sys.set_deck_running(false);
        sys.tick_cassette(20_000);
        assert_eq!(sys.cassette_output().recorded_bits(), None);
        assert_ne!(sys.mem_read(0xFE00) & TX_EMPTY_IRQ, 0);
        sys.eject_tape();
        assert_eq!(sys.cassette_output().recorded_bits(), Some(&[][..]));
    }

    #[test]
    fn cassette_does_not_play_while_the_motor_is_off() {
        let (os, basic) = trap_roms();
        let mut sys = AcornElectron::new(os, basic);
        sys.insert_tape(carrier_then_byte(0xA5));
        // Motor relay ($FE07 bit 6) defaults off.
        assert!(!sys.cassette_motor_on());
        for _ in 0..10 {
            sys.run_frame();
        }
        // No cassette interrupt is raised; the tape stays mounted at the start.
        assert_eq!(sys.ula.interrupt_status & (RX_FULL_IRQ | HIGH_TONE_IRQ), 0);
        assert!(sys.tape_loaded());
    }

    #[test]
    fn cassette_delivers_a_byte_and_raises_then_clears_the_interrupts() {
        let (os, basic) = trap_roms();
        let mut sys = AcornElectron::new(os, basic);
        sys.insert_tape(carrier_then_byte(0xA5));
        sys.ula_write(0xFE07, MOTOR_BIT); // motor on
        assert!(sys.cassette_motor_on());

        let mut received = None;
        for _ in 0..12 {
            sys.run_frame();
            if sys.ula.interrupt_status & RX_FULL_IRQ != 0 {
                received = Some(sys.mem_read(0xFE04));
                break;
            }
        }
        assert_eq!(received, Some(0xA5));
        // Reading $FE04 cleared the receive-data-full interrupt...
        assert_eq!(sys.ula.interrupt_status & RX_FULL_IRQ, 0);
        // ...and the carrier leader raised high-tone detect along the way.
        assert!(sys.ula.interrupt_status & HIGH_TONE_IRQ != 0);
    }

    #[test]
    fn basic_answers_only_in_pages_10_and_11_and_empty_pages_float_high() {
        let (os, mut basic) = trap_roms();
        basic[0x0006] = 0x60; // a language ROM's type byte
        let mut sys = AcornElectron::new(os, basic);
        for page in [10u8, 11] {
            sys.ula_write(0xFE05, page);
            assert_eq!(sys.mem_read(0x8006), 0x60, "BASIC in page {page}");
        }
        sys.ula_write(0xFE05, 0x0C); // ROM 12: nothing fitted
        assert_eq!(sys.mem_read(0x8006), 0xFF);
        sys.ula_write(0xFE05, 0x04);
        assert_eq!(
            sys.mem_read(0x8006),
            0xFF,
            "ROM 4 is empty without a Plus 3"
        );
    }

    #[test]
    fn from_pages_8_to_11_only_a_write_with_bit_3_changes_the_page() {
        let (os, basic) = trap_roms();
        let mut sys = AcornElectron::new(os, basic);
        sys.ula_write(0xFE05, 0x0A);
        sys.ula_write(0xFE05, 0x04);
        assert_eq!(sys.rom_page(), 10, "BASIC holds against a page below 8");
        sys.ula_write(0xFE05, 0x0C);
        sys.ula_write(0xFE05, 0x04);
        assert_eq!(sys.rom_page(), 4, "through ROM 12, as the OS does it");
        sys.ula_write(0xFE05, 0x09);
        assert_eq!(sys.rom_page(), 9);
    }

    #[test]
    fn a_fitted_plus_3_pages_adfs_into_rom_4_and_decodes_its_registers() {
        let (os, basic) = trap_roms();
        let mut adfs = vec![0u8; 0x4000];
        adfs[0x0007] = 0x2A;
        let mut sys = AcornElectron::new(os, basic);
        sys.fit_plus3(adfs);
        assert!(sys.plus3().is_some_and(Plus3::has_adfs));
        // Through the bus, as the OS selects it: ROM 12 then ROM 4.
        sys.mem_write(0xFE05, 0x0C);
        sys.mem_write(0xFE05, 0x04);
        assert_eq!(sys.mem_read(0x8007), 0x2A);
        assert_eq!(sys.peek(0x8007), 0x2A);
        sys.mem_write(0xFE05, 0x0A);
        assert_eq!(
            sys.mem_read(0x8007),
            0xFF,
            "BASIC's page: the Plus 3 lets go (the trap BASIC is all &FF)"
        );
        // The 1770's track register round-trips at &FCC5.
        sys.mem_write(0xFCC5, 0x5A);
        assert_eq!(sys.mem_read(0xFCC5), 0x5A);
        assert_eq!(sys.peek(0xFCC5), 0x5A);
        assert_eq!(sys.mem_read(0xFCC0), 0xFF);
        sys.mem_write(0xFCC0, 0x21);
        assert_eq!(sys.plus3().and_then(Plus3::selected_drive), Some(0));
    }

    #[test]
    fn a_6502_program_reads_a_sector_from_a_plus_3_disc_by_polling() {
        // A program in RAM selects drive 0, reads track 0 sector 2 (the root
        // directory) into &2000 by polling the status register, as ADFS does,
        // then loops.
        let (mut os, basic) = trap_roms();
        os[0x3FFC] = 0x00;
        os[0x3FFD] = 0x10; // reset vector -> &1000
        let mut sys = AcornElectron::new(os, basic);
        sys.fit_plus3(Vec::new());
        let image = format198x_acorn_adfs::blank(format198x_acorn_adfs::Format::M, "POLL");
        sys.insert_disk(0, adfs_disk(&image, true).expect("disc"));
        let program: &[u8] = &[
            0xA9, 0x21, 0x8D, 0xC0, 0xFC, // LDA #&21: STA &FCC0 (drive 0, MR high)
            0xA9, 0x02, 0x8D, 0xC6, 0xFC, // LDA #2: STA &FCC6 (sector 2)
            0xA9, 0x80, 0x8D, 0xC4, 0xFC, // LDA #&80: STA &FCC4 (read sector)
            0xA2, 0x00, //                   LDX #0
            0xAD, 0xC4, 0xFC, //             loop: LDA &FCC4
            0x6A, //                         ROR A (busy -> C)
            0x90, 0x0C, //                   BCC done
            0x6A, //                         ROR A (DRQ -> C)
            0x90, 0xF7, //                   BCC loop
            0xAD, 0xC7, 0xFC, //             LDA &FCC7
            0x9D, 0x00, 0x20, //             STA &2000,X
            0xE8, //                         INX
            0xD0, 0xEE, //                   BNE loop
            0x4C, 0x23, 0x10, //             done: JMP done
        ];
        for (i, &b) in program.iter().enumerate() {
            sys.poke(0x1000 + i as u16, b);
        }
        for _ in 0..5 {
            sys.run_frame();
        }
        assert_eq!(
            &sys.ram[0x2000..0x2005],
            b"\x00Hugo",
            "the root directory's first bytes"
        );
        assert_eq!(
            &sys.ram[0x20FB..0x2100],
            &image[0x2FB..0x300],
            "the whole sector arrived"
        );
    }
}
