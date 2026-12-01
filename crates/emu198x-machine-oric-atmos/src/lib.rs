//! Oric-1 / Oric Atmos machine wiring.
//!
//! Fresh-write against the workspace pin-driven bus pattern (RULES.md
//! rule 6). The donor at `Emu198x-Oldest/crates/emu198x-machine-oric-atmos`
//! used the deprecated `emu_core::Bus` callback and could not port
//! directly; this file uses it as a system spec — VIA at `$0300-$03FF`,
//! AY-via-VIA routing through CA2 (BC1) and CB2 (BDIR), 8×8 keyboard
//! scan via VIA row selection / PB3 sense and AY column drive, TEXT + HIRES
//! ULA video modes with serial attributes — but the wiring is written
//! against [`emu198x_mos_6502::M6502`]'s public pin fields and the
//! `emu198x-mos-via-6522` chip crate's pin-truth surface.
//!
//! # The Oric
//!
//! The Oric-1 (1983) and Atmos (1984) are 6502-based home computers
//! from Tangerine / Oric Products International. Particularly strong
//! in France, where Loriciels and ESAT made the Atmos the de-facto
//! French home-computer machine in the mid-1980s. Famous for the
//! distinctive **AY-via-VIA wiring**: the AY-3-8912 isn't directly
//! addressable — VIA port A carries the AY data bus, CA2 is wired
//! to AY's BC1 pin, and CB2 to AY's BDIR pin. Software sets PCR
//! into one of four (BDIR, BC1) modes to drive the AY.
//!
//! - **CPU:** 6502A @ 1 MHz
//! - **VIA:** MOS 6522 at `$0300-$030F` (mirrored across `$0300-$03FF`)
//! - **PSG:** AY-3-8912 @ 1 MHz — via our `emu198x-gi-ay-3-8912` crate
//! - **ULA:** custom — TEXT (40×28) + HIRES (200 lines + 3 text rows)
//! - **RAM:** 64 KB of DRAM on the 48K Oric-1 and the Atmos alike, 48 KB of
//!   it below the ROM
//! - **ROM:** 16 KB BASIC + OS at `$C000-$FFFF`
//!
//! # Memory map
//!
//! | Range         | Contents                                       |
//! |---------------|------------------------------------------------|
//! | `$0000-$02FF` | Zero page + system + stack                     |
//! | `$0300-$03FF` | VIA 6522 (every 16 bytes mirror the registers) |
//! | `$0400-$BFFF` | RAM (47.75 KB; 16 KB further under the ROM)    |
//! | `$A000-$BFFF` | HIRES bitmap (top of RAM, doubles as RAM)      |
//! | `$BB80-$BFFF` | TEXT screen + HIRES top 3 text rows ($BF68)    |
//! | `$B400-$BBFF` | Character generator (read by ULA)              |
//! | `$C000-$FFFF` | 16 KB BASIC + OS ROM                           |
//!
//! On both models the last 16 KB of RAM lives beneath. The ROM is the visible
//! image at `$C000-$FFFF` until an expansion peripheral drives the port's
//! ROMDIS and MAP lines; `expansion_port.rs` says what each one does.
//!
//! # AY-via-VIA scheme
//!
//! VIA port A = AY data bus. CA2 → AY BC1; CB2 → AY BDIR.
//!
//! The original Oric-1 48K schematic connects IC6 CA2 (pin 39) to IC4
//! BC1 (pin 20), and IC6 CB2 (pin 19) to IC4 BDIR (pin 18). The Oric
//! Products International service manual (1984), p. 53, identifies IC4
//! as AY-3-8912; pp. 16–20 describe sound, keyboard, tape and printer I/O.
//! See the [original schematic](https://homepages.uni-regensburg.de/~hep09515/oric1/oric1-1p.gif).
//!
//! | BDIR | BC1 | Operation                              |
//! |------|-----|----------------------------------------|
//! | 0    | 0   | inactive                               |
//! | 0    | 1   | read selected AY register              |
//! | 1    | 0   | write to selected AY register          |
//! | 1    | 1   | latch register address (port A)        |
//!
//! Software programs PCR to put CA2 / CB2 into "fixed high" output
//! mode (PCR & 0x0E == 0x0E for CA2; PCR & 0xE0 == 0xE0 for CB2),
//! and uses port A for the selected register address or data byte.
//!
//! # Keyboard
//!
//! The AY's I/O port drives the keyboard column mask. VIA port B bits 0–2
//! select the row; PB3 senses whether that row has a pressed key in a
//! column driven low by the AY. The VIA port-A data latch remains distinct
//! from the AY's I/O latch.
//!
//! # Cassette and printer connections
//!
//! PB6 drives the cassette motor relay and CB1 receives tape playback.
//! Tape recording is on PB7, including its timer-1 output function.
//! Printer data shares VIA port A; PB4 supplies strobe and CA1 receives ACK.
//!
//! # Display rendering
//!
//! **Per-scanline**: `run_frame` runs the CPU a raster line at a time and
//! renders each visible display line from RAM ($BB80 TEXT, $A000 HIRES,
//! $B400 / $9800 charset) at the moment the beam scans it — so mid-frame
//! changes (raster splits, per-line serial-attribute and TEXT/HIRES mode
//! changes) land on the right rows. `raster` is the ULA's vertical counter:
//! the 224 display lines are counts 0..224 and blanking and sync follow, so
//! the frame ends when the counter resets.
//!
//! **Serial attributes**: bytes `$00-$1F` in the screen image update one of
//! the ULA's four 3-bit registers instead of rendering a glyph — ink, style
//! (charset, double height, flash), paper, and mode. Ink, style and paper
//! reset at the start of each line; **the mode register does not**. Codes
//! 24-31 set it: bit 2 selects HIRES, bit 1 selects 50 Hz (clear = 60 Hz).
//! The BASIC ROM's `HIRES` and `TEXT` write `$1E` / `$1A` into the last
//! screen cell (`$BFDF`) for the ULA to scan, then overwrite it; the mode
//! persists in the ULA, not in RAM.
//!
//! **Frame length** follows the mode register's 50/60 Hz bit: the vertical
//! counter resets after 312 lines at 50 Hz and 264 at 60 Hz, 64 µs a line.
//! A program that leaves a 60 Hz attribute on screen therefore runs
//! 16 896-cycle frames instead of 19 968 — on a 50 Hz set that is the
//! "unstable display" the Atmos Handbook warns about.
//!
//! **No CPU contention.** The ULA interleaves DRAM access within each 1 µs
//! cycle — one half for the 6502, the other for the ULA's two video fetches,
//! made in TEXT and HIRES alike — so the 6502 never waits and runs exactly
//! 64 cycles a line in every mode (Mike Brown, *The Oric 1/Atmos Unofficial ULA Guide* v1.02,
//! "Memory Multiplex"). Same 8-colour 3-bit RGB palette as the Acorn / BBC
//! family.

use emu198x_gi_ay_3_8912::{Ay3_8912, AyWriteRecord, AyWriteWatch};
use emu198x_mos_6502::M6502;
use emu198x_mos_acia_6551::Acia6551;
use emu198x_mos_via_6522::Via6522;
use serde::{Deserialize, Serialize};
use serde_big_array::BigArray;

mod expansion_port;
mod serial;
mod tape;
use expansion_port::{BusTarget, ExpansionLines};
use tape::TapeDeck;

/// Framebuffer width: 240 pixels, 40 columns of 6.
///
/// **Deliberately narrower than a set's window, because the ULA blanks the
/// rest.** MAME states the whole raster in one line
/// (`mame/tangerine/oric.cpp`):
///
/// ```text
/// screen.set_raw(12_MHz_XTAL / 2, 64*6, 0, 40*6, 312, 0, 28*8);
/// ```
///
/// A 6 MHz dot clock, a 384-dot line of which the visible window is dots
/// 0 to 240, and 312 lines of which the visible window is lines 0 to 224.
/// Everything outside that is blanking, not border: the Oric has no border
/// colour register, and MAME's visible area is the display and nothing else.
///
/// 240 dots is 40 µs of a 64 µs line, so a set's ~52 µs window holds the
/// picture and 12 µs of black. The #1054 audit reads that as 77%, and it is
/// the hardware — see
/// `knowledge/decisions/the-framebuffer-is-the-sets-window.md`, which allows a
/// core to hold less exactly where the chip blanks, provided it says so.
pub const FB_WIDTH: u32 = 240;

/// Framebuffer height: 224 lines, 28 rows of 8.
///
/// Blanked for the same reason, and from the same `set_raw` — 224 of the
/// frame's 312 lines carry picture. A PAL set shows 288, so the audit reads
/// 78%, and the missing 64 lines are the ULA's vertical blanking.
pub const FB_HEIGHT: u32 = 224;

const CPU_CLOCK_HZ: u32 = 1_000_000;
/// One line is one pass of the ULA's 6-bit horizontal counter, clocked at
/// 1 MHz. The 6502 is never held off the bus (see the module docs), so this
/// holds in TEXT and HIRES alike.
const CYCLES_PER_LINE: u32 = 64;
/// Lines per frame with the mode register's 50 Hz bit set. Brown's ULA guide
/// decodes the frame end as `V8 AND V5 AND V4 AND V3` — count 312 — and the
/// 19 966-cycle VIA T1 period Oric software calibrates against real hardware
/// is 312 × 64 less T1's two-cycle reload.
const LINES_50HZ: u32 = 312;
/// Lines per frame with the 50 Hz bit clear. Oricutron (`vid_maxrast =
/// 260 + 4`) and Clock Signal (`PAL60Period = 264*64`) agree on 264. Brown's
/// guide says 260 and prints no 60 Hz decode; no hardware measurement of the
/// 60 Hz count is known, so 264 is the emulator consensus, not a verified
/// fact.
const LINES_60HZ: u32 = 264;
#[cfg(test)]
const TICKS_PER_FRAME: u64 = (LINES_50HZ * CYCLES_PER_LINE) as u64;
/// Display lines at the top of the vertical count. Brown's guide decodes
/// vertical blank as `V5 AND V6 AND V7` — count 224.
const DISPLAY_LINES: u32 = FB_HEIGHT;
/// HIRES bitmap lines; the rest of a HIRES display is the text window.
const HIRES_LINES: usize = 200;

/// Mode register (r3) bit: 50 Hz frame when set, 60 Hz when clear.
const MODE_50HZ: u8 = 0x02;
/// Mode register (r3) bit: HIRES when set, TEXT when clear.
const MODE_HIRES: u8 = 0x04;
/// Mode register at power-on: TEXT, 50 Hz. No source states the reset
/// value; this is Oricutron's (`ula_powerup_default` decodes `$1A`), and the
/// ROM writes `$1A` itself during cold start.
const MODE_POWER_ON: u8 = MODE_50HZ;

const AY_SAMPLE_RATE: u32 = 48_000;
const AY_SAMPLES_PER_FRAME: usize = 1024;

const ORIC_PALETTE: [u32; 8] = [
    0xFF00_0000, // 0: Black
    0xFFFF_0000, // 1: Red
    0xFF00_FF00, // 2: Green
    0xFFFF_FF00, // 3: Yellow
    0xFF00_00FF, // 4: Blue
    0xFFFF_00FF, // 5: Magenta
    0xFF00_FFFF, // 6: Cyan
    0xFFFF_FFFF, // 7: White
];

/// Serial ULA state rebuilt from the start of every raster line.
struct SerialAttributes {
    ink: u32,
    paper: u32,
    alternate_charset: bool,
    double_height: bool,
    flash: bool,
}

impl Default for SerialAttributes {
    fn default() -> Self {
        Self {
            ink: ORIC_PALETTE[7],
            paper: ORIC_PALETTE[0],
            alternate_charset: false,
            double_height: false,
            flash: false,
        }
    }
}

/// Oric model variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OricModel {
    /// Oric-1 (1983): 48 KB of RAM below the ROM and 16 KB more under it.
    Oric1,
    /// Oric Atmos (1984): the same 64 KB of RAM, improved keyboard.
    Atmos,
}

/// One IJK joystick's switch state (active-high here; inverted into the
/// active-low port-A mask when read).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
struct JoyState {
    up: bool,
    down: bool,
    left: bool,
    right: bool,
    fire: bool,
}

/// Oric machine.
///
/// Fully serialisable for save-states: the 6502, the VIA 6522, the AY-3-8910
/// PSG, RAM, and the framebuffer all carry live state. `ay_watch` is a
/// host-side debug capture, not machine state, so it is skipped and defaults
/// to `None` on restore.
#[derive(Serialize, Deserialize)]
pub struct OricAtmos {
    cpu: M6502,
    via: Via6522,
    psg: Ay3_8912,
    #[serde(with = "BigArray")]
    ram: [u8; 65536],
    rom: Vec<u8>,
    /// 8×8 keyboard matrix, active-low.
    keyboard: [u8; 8],
    /// IJK joystick interface state, `[left port, right port]`. The IJK is the
    /// de-facto Oric joystick: both sticks are read on VIA port A, selected by
    /// port A bits 6-7 and gated by PB4. See [`OricAtmos::update_ijk_joystick`].
    joystick: [JoyState; 2],
    framebuffer: Vec<u32>,
    ram_size: usize,
    model: OricModel,
    cpu_cycles: u64,
    frame_count: u64,
    /// Cycle at which the current frame started, and the raster line within
    /// it. Line boundaries used to be local to `run_frame`, so nothing was
    /// painted while the debugger stepped instructions (#1202).
    frame_start: u64,
    raster: u32,
    /// The ULA's mode register (r3): bit 2 HIRES, bit 1 50 Hz. Set by serial
    /// attributes 24-31 as the ULA scans them, and — unlike ink, style and
    /// paper — never reset at the start of a line or frame.
    ula_mode: u8,
    /// The expansion port's ROMDIS and MAP inputs, as the peripheral drives
    /// them. See [`expansion_port`].
    expansion: ExpansionLines,
    /// When `Some`, every write to the AY data register (via the VIA's
    /// BDIR/BC1 handshake) is captured for the shared `watch_ay_*` tools.
    /// Host-side debug only, not part of the snapshot.
    #[serde(skip)]
    ay_watch: Option<AyWriteWatch>,
    tape: Option<TapeDeck>,
    /// An optional 6551 ACIA serial card at `$031C-$031F`. See [`serial`].
    acia: Option<Acia6551>,
    /// Crystal ticks owed to the ACIA, carried between CPU cycles: its
    /// 1.8432 MHz crystal does not divide the 1 MHz CPU clock.
    acia_xtal_remainder: u64,
}

impl OricAtmos {
    /// Create a new Oric with the given 16 KB BASIC + OS ROM and
    /// model variant.
    #[must_use]
    pub fn new(rom: Vec<u8>, model: OricModel) -> Self {
        // Both models carry 64 KB of DRAM. "A 48K Oric-1 actually has 64K of
        // RAM, 16K of which is overlaid by the ROM" (*The Oric-1 Companion*,
        // p. 111), the same as the Atmos; MAP on the expansion port reaches
        // it. The 16K Oric-1 is not modelled.
        let ram_size = 64 * 1024;
        let mut cpu = M6502::new();
        cpu.reset();
        Self {
            cpu,
            via: Via6522::new(),
            psg: Ay3_8912::new(CPU_CLOCK_HZ, AY_SAMPLE_RATE, AY_SAMPLES_PER_FRAME),
            ram: [0; 65536],
            rom,
            keyboard: [0xFF; 8],
            joystick: [JoyState::default(); 2],
            framebuffer: vec![ORIC_PALETTE[0]; (FB_WIDTH * FB_HEIGHT) as usize],
            ram_size,
            model,
            cpu_cycles: 0,
            frame_count: 0,
            frame_start: 0,
            raster: 0,
            ula_mode: MODE_POWER_ON,
            expansion: ExpansionLines::default(),
            ay_watch: None,
            tape: None,
            acia: None,
            acia_xtal_remainder: 0,
        }
    }

    /// Start (or restart) capturing AY register writes for `watch_ay_*`.
    /// Returns the log capacity (max records before writes are dropped).
    pub fn start_ay_write_watch(&mut self) -> u32 {
        let watch = AyWriteWatch::new();
        let cap = watch.cap() as u32;
        self.ay_watch = Some(watch);
        cap
    }

    /// Stop capturing AY writes and drop the log.
    pub fn stop_ay_write_watch(&mut self) {
        self.ay_watch = None;
    }

    /// Captured AY writes since the last `start_ay_write_watch`, or
    /// `None` when the watch is disarmed.
    #[must_use]
    pub fn ay_write_watch_records(&self) -> Option<&[AyWriteRecord]> {
        self.ay_watch.as_ref().map(AyWriteWatch::records)
    }

    /// Drop captured AY writes while leaving the watch armed.
    pub fn clear_ay_write_watch_records(&mut self) {
        if let Some(w) = &mut self.ay_watch {
            w.clear();
        }
    }

    /// Run to the end of the current frame and return the CPU cycles that
    /// took: 19 968 for a whole 50 Hz frame, 16 896 for a 60 Hz one.
    pub fn run_frame(&mut self) -> u64 {
        let start = self.cpu_cycles;
        let frame = self.frame_count;
        while self.frame_count == frame {
            self.tick_cpu_cycle();
        }
        self.cpu_cycles - start
    }

    /// The ULA's mode register: bit 2 HIRES, bit 1 50 Hz.
    #[must_use]
    pub fn ula_mode(&self) -> u8 {
        self.ula_mode
    }

    /// Lines in the frame the mode register currently selects.
    #[must_use]
    pub fn frame_lines(&self) -> u32 {
        if self.ula_mode & MODE_50HZ != 0 {
            LINES_50HZ
        } else {
            LINES_60HZ
        }
    }

    /// Paint the raster line the machine has just finished and step to the
    /// next.
    ///
    /// Lines are rendered as the beam scans them, reading display RAM at the
    /// moment each is scanned out, so mid-frame changes -- raster splits,
    /// serial-attribute and TEXT/HIRES mode changes per line -- land on the
    /// right rows. The 224-line display is the first 224 counts of the
    /// vertical counter.
    ///
    /// The frame ends when the counter reaches the length the mode register
    /// selects *now*: the ULA decodes the frame end combinationally from the
    /// counter and the mode (Brown's guide, "VFRAME"), so a 60 Hz attribute
    /// scanned during the display shortens that same frame.
    ///
    /// This used to live in `run_frame`'s loop, so a machine driven by the
    /// debugger's instruction stepping painted nothing and handed back a
    /// stale framebuffer (#1202).
    fn finish_scanline(&mut self) {
        if self.raster < DISPLAY_LINES {
            self.render_scanline(self.raster as usize);
        }
        self.raster += 1;
        if self.raster >= self.frame_lines() {
            self.frame_start += u64::from(self.raster * CYCLES_PER_LINE);
            self.raster = 0;
            self.frame_count += 1;
        }
    }

    fn tick_cpu_cycle(&mut self) {
        let previous_controls = self.ay_control_levels();
        if let Some(tape) = &mut self.tape {
            // The relay is energised only when PB6 is configured as an
            // output and its latch is high. An input pin's pull-up is not a
            // motor command (Oricutron `via_main_w_iorb`).
            let motor_on = self.via.orb() & self.via.peek(0x02) & 0x40 != 0;
            self.via.set_cb1_level(tape.tick(motor_on));
        }
        self.process_ay_control_change(previous_controls);
        self.cpu.tick();
        if self.cpu.rw {
            self.cpu.data_in = self.mem_read(self.cpu.addr);
        } else {
            self.mem_write(self.cpu.addr, self.cpu.data);
        }
        let previous_controls = self.ay_control_levels();
        self.via.tick();
        self.process_ay_control_change(previous_controls);
        self.psg.tick();
        self.advance_acia();
        // The card's IRQ and the VIA's share the 6502's open-drain IRQ line.
        self.cpu.irq = self.via.irq || self.acia_irq();
        self.cpu_cycles += 1;
        while self.cpu_cycles >= self.frame_start + u64::from((self.raster + 1) * CYCLES_PER_LINE) {
            self.finish_scanline();
        }
    }

    fn mem_read(&mut self, addr: u16) -> u8 {
        if let Some(acia) = self.acia_at(addr) {
            return acia.read((addr & 0x03) as u8);
        }
        match self.expansion.decode(addr) {
            BusTarget::Via => {
                // The IJK joystick drives the VIA port-A input lines; refresh
                // them before the register read resolves.
                self.update_ijk_joystick();
                let previous_controls = self.ay_control_levels();
                let value = self.via.read((addr & 0x0F) as u8);
                self.process_ay_control_change(previous_controls);
                value
            }
            target => self.peek_target(target, addr),
        }
    }

    /// The byte a non-VIA access reads, with no side effects.
    fn peek_target(&self, target: BusTarget, addr: u16) -> u8 {
        match target {
            BusTarget::Rom => self
                .rom
                .get((addr - 0xC000) as usize)
                .copied()
                .unwrap_or(0xFF),
            BusTarget::Ram => self.ram_byte(addr),
            BusTarget::Via | BusTarget::Expansion => 0xFF,
        }
    }

    /// DRAM at `addr`, or `$FF` where the model has none fitted.
    fn ram_byte(&self, addr: u16) -> u8 {
        let idx = addr as usize;
        if idx < self.ram_size {
            self.ram[idx]
        } else {
            0xFF
        }
    }

    fn mem_write(&mut self, addr: u16, value: u8) {
        if let Some(acia) = self.acia_at(addr) {
            acia.write((addr & 0x03) as u8, value);
            return;
        }
        match self.expansion.decode(addr) {
            BusTarget::Via => {
                let reg = (addr & 0x0F) as u8;
                let previous_controls = self.ay_control_levels();
                self.via.write(reg, value);
                // PCR (reg $0C) or port A (reg $01/$0F) writes can
                // drive the AY bus. Other registers can change a control
                // output too (e.g. ORB asserts a CB2 handshake).
                if reg == 0x0C
                    || reg == 0x01
                    || reg == 0x0F
                    || self.ay_control_levels() != previous_controls
                {
                    self.process_ay_bus();
                }
                // Re-sense the keyboard onto PB3: a port B write ($00)
                // changes the column, and an AY-bus write changes the
                // port-A row mask — either alters which key is sensed.
                self.scan_keyboard();
            }
            BusTarget::Ram => self.write_ram(addr, value),
            // The ULA asserts the DRAM's CAS, which is what performs a write,
            // "only if this is actually a RAM write" (Brown's ULA guide), and
            // the top 16 KB is a RAM address only with MAP asserted. A write
            // under the ROM is therefore lost, as RULES.md rule 13 has it.
            BusTarget::Rom | BusTarget::Expansion => {}
        }
    }

    fn write_ram(&mut self, addr: u16, value: u8) {
        let idx = addr as usize;
        if idx < self.ram_size {
            self.ram[idx] = value;
        }
    }

    /// Resolve the driven control outputs; retain the board's existing low
    /// convention for undriven inputs. Floating voltages are not modelled here.
    fn ay_control_levels(&self) -> (bool, bool) {
        (
            self.via.ca2_drive && self.via.ca2_out,
            self.via.cb2_drive && self.via.cb2_out,
        )
    }

    fn process_ay_control_change(&mut self, previous: (bool, bool)) {
        if self.ay_control_levels() != previous {
            self.process_ay_bus();
            self.scan_keyboard();
        }
    }

    /// Follow the CA2/BC1 and CB2/BDIR output levels, including handshakes,
    /// pulse completion and shift-register output. PCR selects the VIA mode;
    /// it does not itself carry the level reaching the AY.
    fn process_ay_bus(&mut self) {
        let (ca2, cb2) = self.ay_control_levels();
        let port_a = self.via.ora();
        match (ca2, cb2) {
            (true, true) => {
                self.psg.select_register(port_a);
            }
            (true, false) => {
                let ay_data = self.psg.read_data();
                self.via.pa_in = ay_data;
            }
            (false, true) => {
                if let Some(w) = &mut self.ay_watch {
                    w.record(self.cpu.regs.pc, self.psg.selected_register(), port_a);
                }
                self.psg.write_data(port_a);
            }
            (false, false) => {}
        }
    }

    /// Sense the keyboard onto VIA PB3.
    ///
    /// The column is selected by VIA port B bits 0-2; the AY-3-8910 port
    /// A drives the row mask (the scanning routine pulls one row low).
    /// PB3 reads high when a pressed key (active-low in `keyboard[col]`)
    /// sits at the selected column and a driven-low row — i.e. when
    /// `keyboard[col] | row_mask` has any zero bit. (MAME oric `write_pb3`.)
    fn scan_keyboard(&mut self) {
        let col = (self.via.orb() & 0x07) as usize;
        // AY port A drives the row mask. MAME receives this through the PSG's
        // port-A output callback; reading the VIA latch directly bypasses the
        // AY and lets uncommitted data affect the keyboard matrix.
        let row_mask = self.psg.port_a_output();
        if (self.keyboard[col] | row_mask) != 0xFF {
            self.via.pb_in |= 0x08;
        } else {
            self.via.pb_in &= !0x08;
        }
    }

    /// Drive the IJK joystick interface onto the VIA port-A input lines.
    ///
    /// The IJK — the de-facto Oric Atmos joystick interface — hangs off the
    /// printer port and presents the sticks on VIA port A. Modelled from
    /// Oricutron (`joystick.c`):
    ///
    /// * **Enable.** The interface only drives port A while PB4 is configured
    ///   as an output and held **low** (so `port_b_drive_state` bit 4 is 0).
    ///   Otherwise port A is left to the AY bus / keyboard.
    /// * **Select.** Port A bits 6-7 (CPU outputs) pick the stick: bit 6 reads
    ///   the left port, bit 7 the right; both high selects neither.
    /// * **Layout.** Directions and fire come back active low on bits 0-4
    ///   (bit 0 right, 1 left, 2 fire, 3 down, 4 up); bit 5 is always low — the
    ///   IJK-present marker the detection routines look for.
    fn update_ijk_joystick(&mut self) {
        // PB4 must be a driven-low output for the interface to be active.
        if self.via.port_b_drive_state() & 0x10 != 0 {
            return;
        }
        let select = self.via.ora();
        if select & 0xC0 == 0xC0 {
            return; // neither stick selected
        }
        let mut mask = !0x20u8; // bit 5: IJK-present marker (always low)
        if select & 0x40 != 0 {
            mask &= Self::joystick_mask(self.joystick[0]); // left port
        }
        if select & 0x80 != 0 {
            mask &= Self::joystick_mask(self.joystick[1]); // right port
        }
        self.via.pa_in = mask;
    }

    /// The active-low port-A mask one IJK stick would present (`port` 1 = left,
    /// 2 = right): bit 0 right, 1 left, 2 fire, 3 down, 4 up, a pressed control
    /// clearing its bit. For inspection and host-side input wiring.
    #[must_use]
    pub fn joystick_port_mask(&self, port: u8) -> u8 {
        Self::joystick_mask(self.joystick[usize::from(port.clamp(1, 2) - 1)])
    }

    /// The active-low port-A contribution for one stick: a pressed control
    /// clears its bit (bit 0 right, 1 left, 2 fire, 3 down, 4 up).
    fn joystick_mask(state: JoyState) -> u8 {
        let mut m = 0xFFu8;
        for (pressed, bit) in [
            (state.right, 0x01),
            (state.left, 0x02),
            (state.fire, 0x04),
            (state.down, 0x08),
            (state.up, 0x10),
        ] {
            if pressed {
                m &= !bit;
            }
        }
        m
    }

    /// Set the IJK joystick state for `port` (1 = left, 2 = right). Read back on
    /// VIA port A once the program enables the interface (PB4 low) and selects
    /// the stick (port A bit 6 / 7). Out-of-range ports clamp to the pair.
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
        let idx = usize::from(port.clamp(1, 2) - 1);
        self.joystick[idx] = JoyState {
            up,
            down,
            left,
            right,
            fire,
        };
    }

    /// Render the single display pixel-line `fb_y` (0..224) from the
    /// current RAM. Called once per visible raster line so mid-frame
    /// changes land on the right rows.
    ///
    /// The address of each cell follows the mode register as it stands at
    /// that cell, so a mode attribute part-way along a line switches the rest
    /// of the line (Oricutron `ula_doraster` recomputes its pointer the same
    /// way). HIRES reads the bitmap at `$A000` for lines 0..200; the last 24
    /// lines are always text, which in HIRES puts the 3-row text window at
    /// `$BF68` at the bottom of the screen (Brown's guide: "a signal which
    /// identifies line 200 (the beginning of the text area)").
    fn render_scanline(&mut self, fb_y: usize) {
        let mut attrs = SerialAttributes::default();
        for col in 0..40 {
            let hires_mode = self.ula_mode & MODE_HIRES != 0;
            let bitmap = hires_mode && fb_y < HIRES_LINES;
            let addr = if bitmap {
                0xA000 + fb_y * 40 + col
            } else {
                0xBB80 + (fb_y / 8) * 40 + col
            };
            let byte = self.ram[addr];
            let inverse = byte & 0x80 != 0;
            let effective = byte & 0x7F;
            if effective < 32 {
                self.apply_serial_attribute(effective, &mut attrs);
                self.fill_scanline_cell(fb_y, col, attrs.paper);
                continue;
            }
            let pattern = if bitmap {
                effective
            } else {
                // The character generator moves with the mode: $B400 in
                // TEXT, $9800 in HIRES (the bitmap overlays $B400).
                let standard_base = if hires_mode { 0x9800 } else { 0xB400 };
                let charset_base = standard_base + usize::from(attrs.alternate_charset) * 0x400;
                let font_row = if attrs.double_height {
                    (fb_y / 2) % 8
                } else {
                    fb_y % 8
                };
                self.ram
                    .get(charset_base + effective as usize * 8 + font_row)
                    .copied()
                    .unwrap_or(0)
            } & self.flash_mask(attrs.flash);
            let (fg, bg) = if inverse {
                (attrs.paper, attrs.ink)
            } else {
                (attrs.ink, attrs.paper)
            };
            for bit in 0..6 {
                let fb_x = col * 6 + bit;
                let pixel = if pattern & (0x20 >> bit) != 0 { fg } else { bg };
                self.framebuffer[fb_y * FB_WIDTH as usize + fb_x] = pixel;
            }
        }
    }

    /// Paint one character cell's six pixels on a single scanline with the
    /// paper colour (used by a serial-attribute control byte).
    fn fill_scanline_cell(&mut self, fb_y: usize, col: usize, paper: u32) {
        for bit in 0..6 {
            let fb_x = col * 6 + bit;
            if fb_x < FB_WIDTH as usize {
                self.framebuffer[fb_y * FB_WIDTH as usize + fb_x] = paper;
            }
        }
    }

    fn flash_mask(&self, flashing: bool) -> u8 {
        if flashing && self.frame_count & 0x10 == 0 {
            0
        } else {
            0x3F
        }
    }

    fn apply_serial_attribute(&mut self, attr: u8, attrs: &mut SerialAttributes) {
        match attr {
            0..=7 => attrs.ink = ORIC_PALETTE[attr as usize],
            8..=15 => {
                attrs.alternate_charset = attr & 0x01 != 0;
                attrs.double_height = attr & 0x02 != 0;
                attrs.flash = attr & 0x04 != 0;
            }
            16..=23 => attrs.paper = ORIC_PALETTE[(attr - 16) as usize],
            // 24-31: the mode register. It outlives the line.
            _ => self.ula_mode = attr & 0x07,
        }
    }

    /// Framebuffer (240×224 ARGB32).
    #[must_use]
    pub fn framebuffer(&self) -> &[u32] {
        &self.framebuffer
    }

    /// Take audio buffer drained from the AY.
    pub fn take_audio_buffer(&mut self) -> Vec<f32> {
        let mut out = vec![0.0_f32; AY_SAMPLES_PER_FRAME];
        self.psg.end_frame(&mut out);
        out
    }

    /// Press a key at the given (column, row) — Oric matrix is
    /// 8 columns × 8 rows.
    pub fn press_key(&mut self, col: usize, row: u8) {
        if col < 8 && row < 8 {
            self.keyboard[col] &= !(1 << row);
        }
    }

    /// Release a key at the given (column, row).
    pub fn release_key(&mut self, col: usize, row: u8) {
        if col < 8 && row < 8 {
            self.keyboard[col] |= 1 << row;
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

    /// VIA reference.
    #[must_use]
    pub fn via(&self) -> &Via6522 {
        &self.via
    }

    /// Model.
    #[must_use]
    pub fn model(&self) -> OricModel {
        self.model
    }

    /// CPU cycles since power-on.
    #[must_use]
    pub fn cpu_cycles(&self) -> u64 {
        self.cpu_cycles
    }

    /// Frame count since power-on.
    #[must_use]
    pub fn frame_count(&self) -> u64 {
        self.frame_count
    }
}

impl OricAtmos {
    /// Insert a validated Oric TAP byte stream into the cassette deck.
    pub fn insert_tape(&mut self, bytes: Vec<u8>) {
        self.tape = Some(TapeDeck::new(bytes));
    }

    /// Whether a cassette image is present.
    #[must_use]
    pub fn tape_loaded(&self) -> bool {
        self.tape.is_some()
    }

    /// Current byte position in the cassette image.
    #[must_use]
    pub fn tape_position(&self) -> Option<usize> {
        self.tape.as_ref().map(TapeDeck::position)
    }

    /// Read one byte with no side effects, through the same decode the 6502
    /// sees: RAM or ROM as the expansion lines select, `$FF` for the VIA and
    /// for an access nothing on the board answers.
    #[must_use]
    pub fn peek(&self, addr: u16) -> u8 {
        if let Some(acia) = self.acia.as_ref().filter(|_| serial::is_acia_address(addr)) {
            return acia.peek((addr & 0x03) as u8);
        }
        self.peek_target(self.expansion.decode(addr), addr)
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

    fn trap_rom() -> Vec<u8> {
        // 16 KB ROM mapped to $C000-$FFFF. JMP self at $C000 for the
        // reset vector to land safely.
        let mut rom = vec![0xEA_u8; 0x4000];
        rom[0x0000] = 0x4C;
        rom[0x0001] = 0x00;
        rom[0x0002] = 0xC0;
        // Reset / IRQ / NMI vectors all point at $C000.
        rom[0x3FFC] = 0x00;
        rom[0x3FFD] = 0xC0;
        rom[0x3FFE] = 0x00;
        rom[0x3FFF] = 0xC0;
        rom[0x3FFA] = 0x00;
        rom[0x3FFB] = 0xC0;
        rom
    }

    #[test]
    fn frame_runs_expected_cycles() {
        let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
        let t = sys.run_frame();
        assert_eq!(t, TICKS_PER_FRAME);
        assert_eq!(sys.frame_count(), 1);
    }

    #[test]
    fn many_frames_complete_without_panic() {
        let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
        for _ in 0..30 {
            sys.run_frame();
        }
        assert_eq!(sys.frame_count(), 30);
    }

    /// Save-state must capture LIVE machine state (6502 + VIA 6522 + AY-3-8910
    /// PSG + 64 KB RAM + framebuffer), not cold-boot from the ROM. Serialise,
    /// advance (so the state differs), then deserialise the first snapshot and
    /// confirm re-serialising it is byte-identical — every stateful field
    /// across all three chips and RAM round-trips.
    #[test]
    fn snapshot_round_trips_live_state() {
        let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
        sys.run_frame();
        sys.poke(0x0400, 0xA5); // a work-RAM byte to carry across the snapshot
        assert_eq!(sys.peek(0x0400), 0xA5, "RAM accepts the poked byte");
        sys.run_frame();
        let s1 = postcard::to_allocvec(&sys).expect("encode snapshot");

        sys.run_frame(); // advance past the snapshot point
        let s2 = postcard::to_allocvec(&sys).expect("encode again");
        assert_ne!(s1, s2, "running a frame should change the serialised state");

        let restored: OricAtmos = postcard::from_bytes(&s1).expect("decode snapshot");
        let s3 = postcard::to_allocvec(&restored).expect("re-encode restored");
        assert_eq!(
            s1, s3,
            "restore should reproduce the snapshot state exactly"
        );
    }

    #[test]
    fn rom_visible_at_c000() {
        let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
        assert_eq!(sys.mem_read(0xC000), 0x4C);
        assert_eq!(sys.mem_read(0xFFFC), 0x00);
        assert_eq!(sys.mem_read(0xFFFD), 0xC0);
    }

    /// Stepping instructions and running frames have to drive the same
    /// hardware. The raster loop lived in `run_frame`, so a stepped Oric
    /// painted nothing and handed back a stale framebuffer (#1202).
    #[test]
    fn stepping_a_frames_worth_of_instructions_is_a_frame() {
        let mut stepped = OricAtmos::new(trap_rom(), OricModel::Atmos);
        let mut run = OricAtmos::new(trap_rom(), OricModel::Atmos);

        while stepped.cpu_cycles < TICKS_PER_FRAME {
            stepped.step_instruction();
        }
        run.run_frame();

        assert_eq!(stepped.frame_count(), run.frame_count());
        assert_eq!(
            stepped.framebuffer(),
            run.framebuffer(),
            "a stepped frame has to paint what a run frame paints"
        );
    }

    #[test]
    fn render_scanline_reads_its_own_character_row() {
        // The per-scanline renderer must read each line's row from RAM
        // independently — the basis for raster effects. TEXT mode is the
        // power-on mode. A "paper = colour 1" serial-attribute
        // byte ($11) as cell 0 of character row 5 paints that cell.
        let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
        sys.ram[0xBB80 + 5 * 40] = 0x11;

        // A scanline inside row 5 (fb_y 40..48) picks up that byte…
        sys.render_scanline(40);
        assert_eq!(sys.framebuffer[40 * FB_WIDTH as usize], ORIC_PALETTE[1]);

        // …a scanline in a different row does not.
        sys.render_scanline(32);
        assert_ne!(sys.framebuffer[32 * FB_WIDTH as usize], ORIC_PALETTE[1]);
    }

    #[test]
    fn alternate_charset_attribute_selects_the_text_and_hires_banks() {
        let glyph = 32usize;

        let mut text = OricAtmos::new(trap_rom(), OricModel::Atmos);
        text.ram[0xBB80] = 9; // alternate charset, single height, steady
        text.ram[0xBB81] = glyph as u8;
        text.ram[0xB400 + glyph * 8] = 0;
        text.ram[0xB800 + glyph * 8] = 0x20;
        text.render_scanline(0);
        assert_eq!(text.framebuffer[6], ORIC_PALETTE[7]);

        let mut hires = OricAtmos::new(trap_rom(), OricModel::Atmos);
        hires.ula_mode = MODE_HIRES | MODE_50HZ;
        hires.ram[0xBF68] = 9;
        hires.ram[0xBF69] = glyph as u8;
        hires.ram[0x9800 + glyph * 8] = 0;
        hires.ram[0x9C00 + glyph * 8] = 0x20;
        hires.render_scanline(200);
        assert_eq!(
            hires.framebuffer[200 * FB_WIDTH as usize + 6],
            ORIC_PALETTE[7]
        );
    }

    /// The mode register is the ULA's, not RAM's. The ROM's `HIRES` writes
    /// `$1E` into the last screen cell, lets the ULA scan it, and then
    /// overwrites it — so the mode has to outlive the byte that set it, and
    /// every line and frame after it (#341).
    #[test]
    fn a_scanned_mode_attribute_persists_after_the_byte_is_gone() {
        let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
        sys.ram[0xBFDF] = 0x1E; // HIRES, 50 Hz — the ROM's own choice of cell
        sys.run_frame();
        assert_eq!(sys.ula_mode(), MODE_HIRES | MODE_50HZ);

        sys.ram[0xBFDF] = 0x20;
        sys.ram[0xA000] = 0x7F; // six lit pixels at the top-left
        sys.run_frame();
        sys.run_frame();
        assert_eq!(sys.ula_mode(), MODE_HIRES | MODE_50HZ);
        assert_eq!(
            sys.framebuffer()[0],
            ORIC_PALETTE[7],
            "the bitmap byte at $A000 is line 0 of a HIRES display"
        );
    }

    /// HIRES is 200 bitmap lines with the 3-row text window *below* them:
    /// the window at $BF68 is lines 200..224, not the top of the screen.
    #[test]
    fn hires_text_window_is_at_the_bottom() {
        let glyph = 32usize;
        let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
        sys.ula_mode = MODE_HIRES | MODE_50HZ;
        sys.ram[0xBF68] = glyph as u8;
        sys.ram[0x9800 + glyph * 8] = 0x20;
        sys.ram[0xA000] = 0x40; // blank bitmap byte

        sys.render_scanline(200);
        sys.render_scanline(0);
        assert_eq!(sys.framebuffer[200 * FB_WIDTH as usize], ORIC_PALETTE[7]);
        assert_eq!(sys.framebuffer[0], ORIC_PALETTE[0]);
    }

    /// A mode attribute switches the rest of its own line: a HIRES code at
    /// column 0 of a TEXT line makes columns 1.. read the bitmap.
    #[test]
    fn a_mode_attribute_switches_the_rest_of_its_line() {
        let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
        sys.ram[0xBB80] = 0x1E; // HIRES, 50 Hz
        sys.ram[0xA001] = 0x7F; // bitmap line 0, column 1
        sys.render_scanline(0);
        assert_eq!(sys.ula_mode(), MODE_HIRES | MODE_50HZ);
        assert_eq!(sys.framebuffer[6], ORIC_PALETTE[7]);
    }

    /// Attributes 24/25 and 28/29 clear the 50 Hz bit and the vertical
    /// counter resets after 264 lines instead of 312; 26/27 and 30/31 put it
    /// back (#341).
    #[test]
    fn sixty_hertz_attributes_shorten_the_frame() {
        let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
        assert_eq!(sys.run_frame(), 312 * 64);

        sys.ram[0xBB80 + 10 * 40] = 0x18; // TEXT, 60 Hz, on display row 10
        assert_eq!(sys.run_frame(), 264 * 64, "the frame it is scanned in");
        assert_eq!(sys.run_frame(), 264 * 64, "and every frame after");
        assert_eq!(sys.frame_lines(), 264);

        sys.ram[0xBB80 + 10 * 40] = 0x1A; // TEXT, 50 Hz
        assert_eq!(sys.run_frame(), 312 * 64);

        sys.ram[0xBB80 + 10 * 40] = 0x1C; // HIRES, 60 Hz
        assert_eq!(sys.run_frame(), 264 * 64);
        // In HIRES that cell is bitmap line 186; clear it and switch back
        // from a bitmap line above it.
        sys.ram[0xBB80 + 10 * 40] = 0x40;
        sys.ram[0xA000 + 80 * 40] = 0x1E; // HIRES, 50 Hz
        assert_eq!(sys.run_frame(), 312 * 64);
    }

    /// The 6502 is never held off the bus: the ULA takes its DRAM slots in
    /// the other half of each 1 µs cycle (Brown's ULA guide, "Memory
    /// Multiplex"). So a CPU-bound loop gets 64 cycles a line in TEXT and in
    /// HIRES alike — there is no contention to model (#340).
    #[test]
    fn the_cpu_runs_uncontended_in_text_and_hires() {
        let measure = |mode: u8| {
            let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
            sys.ula_mode = mode;
            sys.run_frame(); // past the reset sequence
            let start = sys.cpu_cycles();
            let mut jumps = 0u64;
            while sys.frame_count() < 3 {
                sys.step_instruction();
                jumps += 1;
            }
            (sys.cpu_cycles() - start, jumps)
        };
        let (text_cycles, text_jumps) = measure(MODE_50HZ);
        let (hires_cycles, hires_jumps) = measure(MODE_HIRES | MODE_50HZ);

        assert_eq!((text_cycles, text_jumps), (hires_cycles, hires_jumps));
        // Two frames of the three-cycle `JMP $C000` loop: one jump per three
        // cycles, with no cycle lost to the ULA.
        let frames = 2 * 312 * 64;
        assert!(text_cycles.abs_diff(frames) < 3, "{text_cycles}");
        assert!(text_jumps.abs_diff(text_cycles / 3) <= 1, "{text_jumps}");
    }

    #[test]
    fn double_height_repeats_each_glyph_raster_line() {
        let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
        let glyph = 32usize;
        let row = 0xBB80 + 40;
        sys.ram[row] = 10; // standard charset, double height, steady
        sys.ram[row + 1] = glyph as u8;
        sys.ram[0xB400 + glyph * 8 + 4] = 0x20;

        sys.render_scanline(8);
        sys.render_scanline(9);
        assert_eq!(sys.framebuffer[8 * FB_WIDTH as usize + 6], ORIC_PALETTE[7]);
        assert_eq!(sys.framebuffer[9 * FB_WIDTH as usize + 6], ORIC_PALETTE[7]);
    }

    #[test]
    fn flash_blanks_then_reveals_glyph_data_on_the_ula_phase() {
        let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
        let glyph = 32usize;
        sys.ram[0xBB80] = 12; // standard charset, single height, flashing
        sys.ram[0xBB81] = glyph as u8;
        sys.ram[0xB400 + glyph * 8] = 0x20;

        sys.frame_count = 0;
        sys.render_scanline(0);
        assert_eq!(sys.framebuffer[6], ORIC_PALETTE[0]);

        sys.frame_count = 0x10;
        sys.render_scanline(0);
        assert_eq!(sys.framebuffer[6], ORIC_PALETTE[7]);
    }

    #[test]
    fn flash_also_gates_hires_bitmap_data() {
        let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
        sys.ula_mode = MODE_HIRES | MODE_50HZ;
        sys.ram[0xA000] = 12;
        sys.ram[0xA001] = 0x20;

        sys.frame_count = 0;
        sys.render_scanline(0);
        assert_eq!(sys.framebuffer[6], ORIC_PALETTE[0]);
        sys.frame_count = 0x10;
        sys.render_scanline(0);
        assert_eq!(sys.framebuffer[6], ORIC_PALETTE[7]);
    }

    /// With MAP released the top 16 KB is not a RAM address, so the ULA
    /// never strobes CAS for a write there (Brown's ULA guide, "Address
    /// Decode" and the write cycle). The RAM under the ROM keeps what it
    /// held, and only a write under MAP changes it.
    #[test]
    fn a_write_under_the_rom_reaches_ram_only_under_map() {
        let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
        sys.mem_write(0xC000, 0x42);
        assert_eq!(sys.mem_read(0xC000), 0x4C, "the ROM still answers");
        assert_eq!(sys.ram[0xC000], 0x00, "no RAM write without MAP");

        sys.set_expansion_romdis(true);
        sys.mem_write(0xC000, 0x43);
        assert_eq!(sys.ram[0xC000], 0x00, "nor with ROMDIS alone");

        sys.set_expansion_map(true);
        sys.mem_write(0xC000, 0x44);
        assert_eq!(sys.ram[0xC000], 0x44);
        assert_eq!(sys.mem_read(0xC000), 0x44);
    }

    #[test]
    fn via_register_round_trip() {
        let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
        // DDRA = $FF, then ORA = $42; check via.ora().
        sys.mem_write(0x0303, 0xFF); // DDRA
        sys.mem_write(0x0301, 0x42); // ORA
        assert_eq!(sys.via.ora(), 0x42);
    }

    #[test]
    fn ay_bus_uses_driven_levels_in_all_idle_high_output_modes() {
        for ca2_mode in [0x08, 0x0A, 0x0E] {
            for cb2_mode in [0x80, 0xA0, 0xE0] {
                let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
                sys.mem_write(0x0303, 0xFF);
                sys.mem_write(0x030C, 0xCC);
                sys.mem_write(0x0301, 7);
                sys.start_ay_write_watch();
                sys.mem_write(0x030C, ca2_mode | cb2_mode);
                assert!(sys.via.ca2_drive && sys.via.ca2_out);
                assert!(sys.via.cb2_drive && sys.via.cb2_out);
                assert_eq!(
                    sys.psg.selected_register(),
                    7,
                    "both driven-high pins select the address, PCR={:02x}",
                    ca2_mode | cb2_mode
                );
                assert!(sys.ay_write_watch_records().expect("watch").is_empty());
            }
        }
    }

    fn ay_strobe_guest(ca2_mode: u8) -> Vec<u8> {
        let mut rom = trap_rom();
        let program = [
            0xA9, 0xFF, 0x8D, 0x03, 0x03, // DDRA = outputs
            0xA9, 0xCC, 0x8D, 0x0C, 0x03, // inactive controls
            0xA9, 7, 0x8D, 0x01, 0x03, // register address
            0xA9, ca2_mode, 0x8D, 0x0C, 0x03, // idle-high handshake/pulse
            0xAD, 0x01, 0x03, // read ORA: BC1 falls, writing R7 = 7
            0xA9, 14, 0x8D, 0x0F, 0x03, // data changes without a new strobe
            0xA9, 0xCC, 0x8D, 0x0C, 0x03, // inactive controls
            0xA9, 8, 0x8D, 0x01, 0x03, // amplitude register address
            0xA9, 0xEE, 0x8D, 0x0C, 0x03, // select R8
            0xA9, 0xCC, 0x8D, 0x0C, 0x03, // inactive controls
            0xA9, 15, 0x8D, 0x01, 0x03, // amplitude data
            0xA9, 0xAC, 0x8D, 0x0C, 0x03, // BDIR high: write R8 = 15
            0x8D, 0x00, 0x03, // CB2 pulse; release writes R8 again
            0x4C, 0x3D, 0xC0, // loop at $C03D
        ];
        rom[..program.len()].copy_from_slice(&program);
        rom
    }

    #[test]
    fn cpu_strobes_reach_the_ay_once_per_transfer() {
        for mode in [0xE8, 0xEA] {
            let mut sys = OricAtmos::new(ay_strobe_guest(mode), OricModel::Atmos);
            sys.start_ay_write_watch();
            for _ in 0..300 {
                sys.tick_cpu_cycle();
            }
            let writes: Vec<_> = sys
                .ay_write_watch_records()
                .expect("watch")
                .iter()
                .map(|w| (w.register, w.value))
                .collect();
            let expected: &[(u8, u8)] = if mode == 0xE8 {
                &[(7, 7), (7, 14), (8, 15), (8, 15)]
            } else {
                &[(7, 7), (8, 15), (8, 15)]
            };
            assert_eq!(writes, expected, "PCR={mode:02x}");
            assert_eq!(sys.psg.registers()[8], 15);
        }
    }

    #[test]
    fn restore_preserves_future_ay_strobes_at_each_guest_clock() {
        for mode in [0xE8, 0xEA] {
            for cut in 0..160 {
                let mut continuous = OricAtmos::new(ay_strobe_guest(mode), OricModel::Atmos);
                for _ in 0..=cut {
                    continuous.tick_cpu_cycle();
                }
                let saved = postcard::to_allocvec(&continuous).expect("save guest clock");
                let mut restored: OricAtmos = postcard::from_bytes(&saved).expect("restore clock");
                for _ in 0..32 {
                    continuous.tick_cpu_cycle();
                    restored.tick_cpu_cycle();
                    assert_eq!(restored.psg.registers(), continuous.psg.registers());
                    assert_eq!(
                        restored.psg.selected_register(),
                        continuous.psg.selected_register()
                    );
                }
                assert_eq!(restored.take_audio_buffer(), continuous.take_audio_buffer());
                assert_eq!(
                    postcard::to_allocvec(&restored).expect("restored future"),
                    postcard::to_allocvec(&continuous).expect("continuous future")
                );
            }
        }
    }

    #[test]
    fn ay_bus_follows_port_a_read_strobes_and_their_release() {
        for mode in [0xE8, 0xEA] {
            let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
            sys.mem_write(0x0303, 0xFF);
            sys.mem_write(0x030C, 0xCC);
            sys.mem_write(0x0301, 7);
            sys.mem_write(0x030C, mode);
            assert_eq!(sys.psg.selected_register(), 7);
            assert_eq!(sys.mem_read(0x0301), 7);
            assert!(!sys.via.ca2_out);
            assert_eq!(sys.psg.registers()[7], 7, "read-generated BC1 falling edge");

            // Alternate ORA changes data without releasing the strobe.
            sys.mem_write(0x030F, 14);
            assert_eq!(sys.psg.selected_register(), 7);
            if mode == 0xE8 {
                sys.tick_cpu_cycle();
                assert!(!sys.via.ca2_out, "handshake waits for acknowledgement");
                sys.via.ca1 = false;
            }
            sys.tick_cpu_cycle();
            assert!(sys.via.ca2_out);
            assert_eq!(
                sys.psg.selected_register(),
                14,
                "released BC1 selects address"
            );
        }
    }

    #[test]
    fn ay_bus_follows_cb2_pulse_release_without_repeating_held_writes() {
        let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
        sys.mem_write(0x0303, 0xFF);
        sys.mem_write(0x030C, 0xCC);
        sys.mem_write(0x0301, 7);
        sys.mem_write(0x030C, 0xEE);
        sys.mem_write(0x030C, 0xCC);
        sys.mem_write(0x0301, 0x38);
        sys.mem_write(0x030C, 0xAC); // CA2 low, CB2 pulse-idle high.
        sys.start_ay_write_watch();
        sys.mem_write(0x0300, 0);
        assert!(!sys.via.cb2_out);
        assert!(sys.ay_write_watch_records().expect("watch").is_empty());
        sys.tick_cpu_cycle();
        assert!(sys.via.cb2_out);
        let writes = sys.ay_write_watch_records().expect("watch");
        assert_eq!(writes.len(), 1, "rising BDIR performs the transfer");
        assert_eq!((writes[0].register, writes[0].value), (7, 0x38));
        for _ in 0..20 {
            let _ = sys.mem_read(0x0300); // B reads do not trigger output handshakes.
            sys.tick_cpu_cycle();
        }
        assert_eq!(sys.ay_write_watch_records().expect("watch").len(), 1);
    }

    #[test]
    fn ay_bus_receives_cb2_handshake_release_from_tape_cb1() {
        let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
        sys.mem_write(0x0303, 0xFF);
        sys.mem_write(0x030C, 0xCC);
        sys.mem_write(0x0301, 7);
        sys.mem_write(0x030C, 0xEE);
        sys.mem_write(0x030C, 0xCC);
        sys.mem_write(0x0301, 0x38);
        sys.mem_write(0x030C, 0x9C); // CB2 handshake, acknowledge on rising CB1.
        sys.mem_write(0x0302, 0x40);
        sys.via.set_cb1_level(false);
        sys.mem_write(0x0300, 0x40); // Motor on; assert CB2 low.
        sys.insert_tape(vec![0x41]);
        sys.start_ay_write_watch();
        assert!(!sys.via.cb2_out);
        sys.tick_cpu_cycle();
        assert!(sys.via.cb1 && sys.via.cb2_out);
        let writes = sys.ay_write_watch_records().expect("watch");
        assert_eq!(writes.len(), 1);
        assert_eq!((writes[0].register, writes[0].value), (7, 0x38));
    }

    #[test]
    fn ay_bus_decodes_all_four_ca2_cb2_phases() {
        let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
        sys.mem_write(0x0303, 0xFF);

        // CA2=1, CB2=1: latch the register address.
        sys.mem_write(0x0301, 0x07);
        sys.mem_write(0x030C, 0xEE);
        assert_eq!(sys.psg.selected_register(), 7);

        // CA2=0, CB2=1: write port A to the selected register.
        sys.mem_write(0x030C, 0xCC);
        sys.mem_write(0x0301, 0x38);
        sys.mem_write(0x030C, 0xEC);
        assert_eq!(sys.psg.registers()[7], 0x38);

        // CA2=1, CB2=0: read the selected register onto VIA port A.
        sys.via.pa_in = 0;
        sys.mem_write(0x030C, 0xCE);
        assert_eq!(sys.via.pa_in, 0x38);

        // CA2=0, CB2=0: inactive; neither selected register nor data changes.
        sys.mem_write(0x030C, 0xCC);
        sys.mem_write(0x0301, 0xFF);
        assert_eq!(sys.psg.selected_register(), 7);
        assert_eq!(sys.psg.registers()[7], 0x38);
    }

    #[test]
    fn ay_watch_captures_data_writes_through_the_via() {
        let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
        sys.mem_write(0x0303, 0xFF); // DDRA = $FF (port A all output)
        assert!(sys.ay_write_watch_records().is_none());
        let cap = sys.start_ay_write_watch();
        assert!(cap > 0);

        // Drive a select-then-write for R7=0x38, then R8=0x0F, the way the
        // ROM does: load port A, then pulse PCR for BC1/BDIR. PCR=$EE
        // selects (CA2=1,CB2=1); PCR=$EC writes (CA2=0,CB2=1); PCR=$00 is
        // inactive so a port-A load between operations is not latched.
        let program = |sys: &mut OricAtmos, reg: u8, val: u8| {
            sys.mem_write(0x030C, 0x00); // inactive
            sys.mem_write(0x0301, reg); // port A = register index
            sys.mem_write(0x030C, 0xEE); // CA2=1,CB2=1 → select
            sys.mem_write(0x030C, 0x00); // inactive
            sys.mem_write(0x0301, val); // port A = data
            sys.mem_write(0x030C, 0xEC); // CA2=0,CB2=1 → write data
        };
        program(&mut sys, 7, 0x38);
        program(&mut sys, 8, 0x0F);

        let records = sys.ay_write_watch_records().expect("armed");
        assert_eq!(records.len(), 2, "two data writes captured");
        assert_eq!((records[0].register, records[0].value), (7, 0x38));
        assert_eq!((records[1].register, records[1].value), (8, 0x0F));

        sys.clear_ay_write_watch_records();
        assert_eq!(sys.ay_write_watch_records().expect("armed").len(), 0);
        sys.stop_ay_write_watch();
        assert!(sys.ay_write_watch_records().is_none());
    }

    #[test]
    fn keyboard_senses_on_pb3() {
        let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
        sys.mem_write(0x0303, 0xFF); // DDRA: PSG data bus output
        // Press the key at column 3, row 5.
        sys.press_key(3, 5);
        // Select column 3 on port B (PB0-2).
        sys.mem_write(0x0300, 0x03);

        let write_port_a = |sys: &mut OricAtmos, value: u8| {
            sys.mem_write(0x030C, 0x00);
            sys.mem_write(0x0301, 14);
            sys.mem_write(0x030C, 0xEE); // select AY port A
            sys.mem_write(0x030C, 0x00);
            sys.mem_write(0x0301, value);
            sys.mem_write(0x030C, 0xEC); // write AY port A
        };

        // Drive row 5 low through AY port A: the pressed key grounds the
        // sense, so PB3 reads high.
        write_port_a(&mut sys, !(1u8 << 5));
        assert_ne!(sys.via.pb_in & 0x08, 0, "PB3 should sense the pressed key");
        // Driving a different row leaves the sense clear.
        write_port_a(&mut sys, !(1u8 << 2));
        assert_eq!(
            sys.via.pb_in & 0x08,
            0,
            "PB3 clear when the row is not driven"
        );

        // A VIA latch change without an AY write must not alter the matrix.
        sys.mem_write(0x030C, 0x00);
        sys.mem_write(0x0301, !(1u8 << 5));
        assert_eq!(
            sys.via.pb_in & 0x08,
            0,
            "the VIA latch does not bypass AY port A"
        );
    }

    #[test]
    fn key_press_and_release_round_trip() {
        let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
        sys.press_key(2, 5);
        assert_eq!(sys.keyboard[2] & (1 << 5), 0);
        sys.release_key(2, 5);
        assert_eq!(sys.keyboard[2] & (1 << 5), 1 << 5);
    }

    /// Configure the VIA the way an IJK read routine does: PB4 a driven-low
    /// output (interface enable), port A bits 0-5 inputs and 6-7 outputs.
    fn enable_ijk(sys: &mut OricAtmos) {
        sys.mem_write(0x0302, 0x10); // DDRB: PB4 output
        sys.mem_write(0x0300, 0x00); // ORB: PB4 low
        sys.mem_write(0x0303, 0xC0); // DDRA: bits 6-7 output, 0-5 input
    }

    #[test]
    fn ijk_joystick_reads_on_port_a_when_enabled_and_selected() {
        let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
        enable_ijk(&mut sys);

        // Select the left port (port A bit 6) and read it idle.
        sys.mem_write(0x0301, 0x40);
        let pa = sys.mem_read(0x0301);
        assert_eq!(pa & 0x20, 0, "bit 5 low = IJK present");
        assert_eq!(pa & 0x1F, 0x1F, "no directions held");

        // Press left-port up + fire: bit 4 (up) and bit 2 (fire) go low.
        sys.set_joystick(1, true, false, false, false, true);
        let pa = sys.mem_read(0x0301);
        assert_eq!(pa & 0x10, 0, "up → bit 4 low");
        assert_eq!(pa & 0x04, 0, "fire → bit 2 low");
        assert_eq!(pa & 0x01, 0x01, "right idle high");

        // The right-port stick is independent — selecting bit 7 reads it.
        sys.set_joystick(2, false, false, true, false, false); // left
        sys.mem_write(0x0301, 0x80);
        let pa = sys.mem_read(0x0301);
        assert_eq!(pa & 0x02, 0, "right-port left → bit 1 low");
        assert_eq!(
            pa & 0x10,
            0x10,
            "right-port up idle (left stick not selected)"
        );
    }

    #[test]
    fn ijk_inactive_unless_pb4_is_a_driven_low_output() {
        let mut sys = OricAtmos::new(trap_rom(), OricModel::Atmos);
        // DDRA set for the read, but PB4 left as an input (interface disabled).
        sys.mem_write(0x0303, 0xC0);
        sys.mem_write(0x0301, 0x40); // select left port
        sys.set_joystick(1, true, false, false, false, false);
        // With the interface disabled, the joystick must not drive port A: the
        // marker bit 5 stays high (open lines read high).
        let pa = sys.mem_read(0x0301);
        assert_ne!(pa & 0x20, 0, "no IJK drive while PB4 is not a low output");
    }
}
