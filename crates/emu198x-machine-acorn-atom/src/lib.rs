//! Acorn Atom (1980) — 6502 + MC6847 VDG + Intel 8255 PPI.
//!
//! Fresh-write against the workspace pin-driven bus pattern (RULES.md
//! rule 6). The donor at `Emu198x-Oldest/crates/machine-acorn-atom/`
//! used the deprecated `emu_core::Bus` callback; the wiring here goes
//! through [`emu198x_mos_6502::M6502`]'s public pin fields.
//!
//! # The Acorn Atom
//!
//! Acorn's £120 self-build (1980) — designed by Sophie Wilson and
//! Steve Furber, the team that would design the BBC Micro the
//! following year. Used as the platform for several Acornsoft
//! titles and the first commercial release of Elite (an
//! Atom-targeted demo).
//!
//! - **CPU:** MOS 6502 at 1 MHz
//! - **VDG:** Motorola MC6847 text mode (32 × 16 chars, 8 × 12 cell)
//!   — Atom-specific variant with an embedded 64-glyph character
//!   ROM (see [`vdg`])
//! - **PPI:** Intel INS8255 at `$B000-$B003` (keyboard + cassette)
//! - **VIA:** MOS 6522 at `$B800-$BBFF` (Centronics printer — port A data,
//!   CA2 `/STROBE`; the Atom's only IRQ source)
//! - **RAM:** 2.5 KB base, expandable to a fully-expanded 32 KB
//! - **Video RAM:** 6 KB at `$8000-$97FF` (512 bytes shown in text mode; the
//!   graphics modes use the full 6 KB)
//! - **ROM:** 24 KB combined — BASIC (split `$A000` + `$C000`),
//!   FP at `$B004-$BFFF`, OS at `$D000-$FFFF`
//!
//! # I/O — the INS8255 PPI at `$B000-$B003`
//!
//! Per the Atom Technical Manual (Issue 2), the 8255 drives the keyboard
//! through a 4-to-10 line decoder and reads the columns back:
//!
//! - **Port A** (`$B000`): low nibble = the binary keyboard row index
//!   (0-9) into the decoder; high nibble = the MC6847 mode bits.
//! - **Port B** (`$B001`): the six keyboard column lines, active low.
//! - **Port C** (`$B002`): bits 0-3 output (cassette out / speaker / colour
//!   set CSS); bits 4-7 input — PC4 = the 2.4 kHz reference tone, PC5 =
//!   cassette DATA in, PC6 = the REPT key (active-low), PC7 = the VDG
//!   vertical-blank (field-sync) the MOS times its keyboard scan off (Atom
//!   Technical Manual §25.5).
//!
//! Clock model: one master tick = one 6502 cycle (1 MHz). One PAL field
//! = 20,000 ticks (50 Hz); the VDG shares this clock — `tick` derives the
//! active display line from `master_clock % FIELD_TICKS` so the scanline
//! and PC7 field-sync run off one timebase (#697).
//!
//! All MC6847 modes render: text/semigraphics plus graphics modes 1-5,
//! decoded from port A (PA4 = A/G, PA5-7 = GM0-2) through the shared
//! crate's `VdgControl` (#367). The render is **per-byte** off the field
//! clock (#697): each active display byte is drawn as the beam crosses it
//! with the current control/CSS and live video RAM, so a mode change
//! part-way across a line renders two modes within one scanline.

pub mod input;
mod keyboard;
pub mod vdg;

pub use input::AtomKey;
pub use keyboard::KeyboardState;
pub use vdg::{FB_HEIGHT, FB_WIDTH, Mc6847};

use emu198x_common_acorn_cassette::{CassetteReceiver, TapePulse};
use emu198x_intel_8255::Ppi8255;
use emu198x_mos_6502::M6502;
use emu198x_mos_via_6522::Via6522;
use serde::{Deserialize, Serialize};
use serde_big_array::BigArray;

/// Nanoseconds per master tick — the Atom runs at 1 MHz, so one 6502 cycle.
const NS_PER_TICK: u64 = 1000;

/// One PAL field in master ticks. The UK Atom's MC6847 runs PAL (312-line, see
/// [`vdg`]), so the field rate is 50 Hz — one field every 20,000 ticks at 1 MHz.
/// (The Technical Manual quotes the 6847's nominal 60 Hz figure; the UK machine
/// is PAL.) This is now the single VDG frame clock: `tick` derives the active
/// display line from `master_clock % FIELD_TICKS` and the VDG renders per line
/// off it (#697), so field-sync and the scanline share one timebase.
const FIELD_TICKS: u64 = 20_000;
/// 8255 PC7 carries the 6847 field-sync (FS̄): HIGH through the 192 active
/// display lines, LOW during vertical blanking/flyback (Atom Technical Manual /
/// *Atomic Theory and Practice* §25.5 — "60 Hz sync signal, low during
/// flyback"). 192 of the 312 PAL lines are active.
const FIELD_ACTIVE_TICKS: u64 = FIELD_TICKS * 192 / 312;
/// PC4 reference tone: 2.4 kHz divided from the 4 MHz crystal (÷1667). At a
/// 1 MHz master clock one full cycle is ~416 ticks; the divider output is a 50%
/// square wave (Technical Manual §62; *Atomic Theory and Practice* §19, §25.5).
const TONE_PERIOD_TICKS: u64 = 1_000_000 / 2_400;

/// Master clock: the 6502 runs at 1 MHz, one cycle per [`AcornAtom::tick`].
const ATOM_CLOCK_HZ: u64 = 1_000_000;
/// Audio output sample rate (matches the runtime's `AudioPacket` rate).
const AUDIO_SAMPLE_RATE: u64 = 48_000;
/// 8255 PC2 is the loudspeaker bit (XOR-with-4 toggles it; *Atomic Theory and
/// Practice* §19 — "exclusive-ORing #B002 with 4 changes the loudspeaker line").
const SPEAKER_BIT: u8 = 0x04;
/// Video RAM: 6 KB at `$8000-$97FF` — enough for the MC6847's highest-resolution
/// graphics mode (256×192×1bpp = 6144 bytes). MAME's `atom` maps exactly this
/// span; `$9800-$9FFF` is unmapped (open bus). The base machine displays only the
/// first 512 bytes (32×16 text), but graphics modes 1-5 read the full 6 KB.
const VIDEO_RAM_SIZE: usize = 6 * 1024;

/// A captured cassette-output half-period longer than this is treated as a gap
/// (silence) rather than a tone cycle. The longest tone half-period is the
/// 1200 Hz one at ~417 µs, so 1 ms cleanly separates carrier from gap.
const TAPE_OUT_GAP_NS: u32 = 1_000_000;

/// Acorn Atom machine.
#[derive(Serialize, Deserialize)]
pub struct AcornAtom {
    cpu: M6502,
    ram: Vec<u8>,
    ram_size: usize,
    #[serde(with = "BigArray")]
    video_ram: [u8; VIDEO_RAM_SIZE],
    rom: Vec<u8>,
    /// Intel 8255 PPI: port A drives the keyboard column (PA0-3) and the
    /// MC6847 mode bits (PA4-7); port B reads the six keyboard row lines;
    /// port C handles cassette / speaker / 2.4 kHz.
    ppi: Ppi8255,
    vdg: Mc6847,
    /// 6522 VIA at `$B800-$BBFF` (MAME `atom.cpp`, clocked at 4 MHz/4 = 1 MHz).
    /// The base Atom wires a Centronics printer through it: port A = data byte,
    /// CA2 = the `/STROBE` that latches each byte, CA1 = `/ACK`, PA7 = BUSY.
    via: Via6522,
    /// Previous VIA CA2 (`/STROBE`) output level, to catch the latching edge.
    prev_strobe: bool,
    /// Bytes the COS has strobed out to the Centronics printer. Drained by
    /// [`AcornAtom::take_printer_output`]; regenerated live, so not snapshotted.
    #[serde(skip)]
    printer_output: Vec<u8>,
    keyboard: KeyboardState,
    master_clock: u64,
    frame_count: u64,
    /// Cassette waveform. The Atom has no serial receiver and no motor relay —
    /// the COS bit-bangs the raw line level on PPI PC5 in software — so the tape
    /// runs whenever one is loaded and the machine samples [`CassetteReceiver::level`].
    cassette: CassetteReceiver,
    /// 1-bit loudspeaker waveform, sampled from 8255 PC2 at the audio output rate.
    /// Drained each frame by [`AcornAtom::take_audio_buffer`]; regenerated live, so
    /// it is not part of the snapshot.
    #[serde(skip)]
    audio_buffer: Vec<f32>,
    /// Fractional accumulator converting the 1 MHz master clock to the 48 kHz
    /// output rate: one sample is emitted each time it crosses [`ATOM_CLOCK_HZ`].
    audio_accum: u64,
    /// Optional utility ROM paged into the `$A000-$AFFF` slot. Real Atoms plugged
    /// toolkit / DOS ROMs here; the combined ROM leaves the slot empty. When
    /// present this shadows the combined ROM's (empty) `$A000` block.
    utility_rom: Option<Vec<u8>>,
    /// Captured cassette-output waveform (the COS bit-bangs `SAVE` onto PC0/PC1;
    /// the hardware gates the 2.4 kHz tone — MAME `atom.cpp`:
    /// `level = pc0 && !(pc1 && !hz2400)`). Half-periods are measured from the
    /// output edges and paired into [`TapePulse`] cycles for [`take_tape_output`].
    #[serde(skip)]
    tape_out: Vec<TapePulse>,
    /// The output level last tick, and how long it has been held (ns).
    #[serde(skip)]
    tape_out_level: bool,
    #[serde(skip)]
    tape_out_seg_ns: u32,
    /// A measured half-period awaiting its partner to form one cycle.
    #[serde(skip)]
    tape_out_pending_half: Option<u32>,
}

impl AcornAtom {
    /// Create a new Atom. `rom` is the combined 24 KB BASIC + FP + OS
    /// blob (BASIC1 at offset 0, FP at $1000, BASIC2 at $2000, OS at
    /// $3000). `ram_size` is 2560-32768 bytes (a fully-expanded Atom fills
    /// low RAM up to the video region at $8000).
    pub fn new(rom: Vec<u8>, ram_size: usize) -> Self {
        // Run the 6502 reset sequence so the first fetch comes from the MOS
        // reset vector ($FFFC); without it the CPU powers on at PC=$0000 and
        // never cold-starts, leaving the uninitialised character grid on screen.
        let mut cpu = M6502::new();
        cpu.reset();
        Self {
            cpu,
            ram: vec![0; ram_size],
            ram_size,
            video_ram: [0; VIDEO_RAM_SIZE],
            rom,
            ppi: Ppi8255::new(),
            vdg: Mc6847::new(),
            via: Via6522::new(),
            prev_strobe: true, // CA2 /STROBE idles high
            printer_output: Vec::new(),
            keyboard: KeyboardState::new(),
            master_clock: 0,
            frame_count: 0,
            cassette: CassetteReceiver::new(),
            audio_buffer: Vec::new(),
            audio_accum: 0,
            utility_rom: None,
            tape_out: Vec::new(),
            tape_out_level: false,
            tape_out_seg_ns: 0,
            tape_out_pending_half: None,
        }
    }

    /// Loads a cassette tape from a decoded UEF pulse stream, rewound to the
    /// start. The Atom has no motor relay, so the tape plays whenever loaded.
    pub fn insert_tape(&mut self, pulses: Vec<TapePulse>) {
        self.cassette.load(pulses);
    }

    /// Ejects the cassette tape.
    pub fn eject_tape(&mut self) {
        self.cassette.eject();
    }

    /// Returns `true` when a cassette tape is loaded.
    #[must_use]
    pub fn tape_loaded(&self) -> bool {
        self.cassette.is_loaded()
    }

    /// Plug a utility / toolkit ROM into the `$A000-$AFFF` slot. Only the first
    /// 4 KB is mapped; a shorter image reads `$FF` past its end.
    pub fn insert_utility_rom(&mut self, rom: Vec<u8>) {
        self.utility_rom = Some(rom);
    }

    /// Remove any plugged utility ROM, exposing the combined ROM's `$A000` block.
    pub fn remove_utility_rom(&mut self) {
        self.utility_rom = None;
    }

    /// Returns `true` when a utility ROM is plugged into the `$A000` slot.
    #[must_use]
    pub fn utility_rom_present(&self) -> bool {
        self.utility_rom.is_some()
    }

    /// Load a program image directly into memory at `load_address` (an `.atm`
    /// quickload), optionally jumping to `exec_address` to run it.
    ///
    /// Writes to low RAM (`0x0000..ram_size`) or the 1 KB mirrored video RAM
    /// (`0x8000-0x9FFF`). Returns `false` without loading if the image targets an
    /// unwritable region (a low-RAM program past `ram_size`, or ROM / I/O space).
    pub fn load_program(
        &mut self,
        load_address: u16,
        payload: &[u8],
        exec_address: u16,
        autorun: bool,
    ) -> bool {
        let start = load_address as usize;
        if load_address < 0x8000 {
            // Low RAM: the whole image must fit the contiguous RAM model.
            let Some(end) = start.checked_add(payload.len()) else {
                return false;
            };
            if end > self.ram_size {
                return false;
            }
            self.ram[start..end].copy_from_slice(payload);
        } else if (0x8000..0x9800).contains(&load_address) {
            // Video RAM: 6 KB at $8000-$97FF.
            let base = start - 0x8000;
            let Some(end) = base.checked_add(payload.len()) else {
                return false;
            };
            if end > self.video_ram.len() {
                return false; // runs past the 6 KB video region
            }
            self.video_ram[base..end].copy_from_slice(payload);
        } else {
            return false; // ROM / I/O — not loadable
        }
        if autorun {
            // The opcode fetch is pipelined — at an instruction boundary the next
            // opcode is already latched in `data_in` from the old PC. Reach a
            // boundary, point PC at the entry, and re-prime `data_in` with the
            // opcode there so the CPU's next decode runs the loaded program.
            self.step_instruction();
            self.cpu.regs.pc = exec_address;
            self.cpu.data_in = self.mem_read(exec_address);
            self.cpu.halted = false;
        }
        true
    }

    /// Bounded frame step; false means the safety budget expired.
    pub fn run_native_frame(&mut self) -> (u64, bool) {
        let start = self.master_clock;
        self.vdg.take_frame_complete();
        let mut completed = false;
        for _ in 0..200_000 {
            self.tick();
            if self.vdg.take_frame_complete() {
                completed = true;
                break;
            }
        }
        self.frame_count += u64::from(completed);
        (self.master_clock - start, completed)
    }

    pub fn run_frame(&mut self) -> u64 {
        self.run_native_frame().0
    }

    /// Present the keyboard rows for the column the MOS has driven on 8255
    /// port A (PA0-3, a binary 0-9 column index) on port B, active low.
    fn update_keyboard(&mut self) {
        let column = usize::from(self.ppi.port_a() & 0x0F);
        self.ppi.input_b = !self.keyboard.read_row(column);
    }

    fn tick(&mut self) {
        self.master_clock += 1;
        // Advance the tape so PC5 reflects the current line level when the COS
        // samples it this tick. No motor relay — it runs while loaded.
        self.cassette.advance(NS_PER_TICK, &mut |_| {});
        // Derive the active beam dot (line × 256 + pixel) from the same 50 Hz
        // field clock that drives PC7 field-sync, so the VDG tracks the field a
        // beam-racing program races. PC7 is high for the first `FIELD_ACTIVE_TICKS`
        // of each field (the active region); past that the beam is in the bottom
        // border / flyback, so the dot clamps to `ACTIVE_DOTS`.
        let field_pos = self.master_clock % FIELD_TICKS;
        let active_dot = if field_pos < FIELD_ACTIVE_TICKS {
            (field_pos * u64::from(vdg::ACTIVE_DOTS) / FIELD_ACTIVE_TICKS) as u32
        } else {
            vdg::ACTIVE_DOTS
        };
        let video_ram = &self.video_ram;
        self.vdg.tick(active_dot, |addr| {
            video_ram.get(addr as usize).copied().unwrap_or(0)
        });
        // The 8255 keyboard is polled, but the 6522 VIA can interrupt (printer
        // /ACK on CA1, or its timers); it is the Atom's only IRQ source. An idle,
        // unconfigured VIA never asserts, so this stays low until a program
        // programs it.
        self.via.tick();
        self.cpu.irq = self.via.irq;
        self.cpu.tick();
        if self.cpu.rw {
            self.cpu.data_in = self.mem_read(self.cpu.addr);
        } else {
            self.mem_write(self.cpu.addr, self.cpu.data);
        }
        // Latch a byte to the printer on the falling edge of CA2 (/STROBE): in
        // pulse/handshake mode the VIA drops it for one cycle when the COS writes
        // port A, which is exactly when the Centronics data is valid.
        let strobe = self.via.ca2_out;
        if self.prev_strobe && !strobe {
            self.printer_output.push(self.via.port_a_drive_state());
        }
        self.prev_strobe = strobe;
        self.tick_audio();
        self.capture_tape_output();
    }

    /// Drain the bytes the COS has sent to the Centronics printer since the last
    /// call (the runtime writes them to a file, mirroring `flush_tape_image`).
    pub fn take_printer_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.printer_output)
    }

    /// Sample the cassette OUTPUT line this tick and accumulate it as a waveform.
    ///
    /// MAME `atom.cpp`: the output level is `pc0 && !(pc1 && !hz2400)` — PC0 is the
    /// master enable, PC1 gates the free-running 2.4 kHz reference onto the line.
    /// We track edges; each edge closes a half-period, which is paired with the
    /// next into one [`TapePulse::Cycles`] (a long low run becomes a gap).
    fn capture_tape_output(&mut self) {
        let hz2400 = (self.master_clock % TONE_PERIOD_TICKS) < TONE_PERIOD_TICKS / 2;
        let port_c = self.ppi.port_c();
        let pc0 = port_c & 0x01 != 0;
        let pc1 = port_c & 0x02 != 0;
        // `pc0 && !(pc1 && !hz2400)` (MAME), De Morgan'd to satisfy clippy.
        let level = pc0 && (!pc1 || hz2400);

        if level == self.tape_out_level {
            self.tape_out_seg_ns = self.tape_out_seg_ns.saturating_add(NS_PER_TICK as u32);
            return;
        }
        // Edge: the line held `tape_out_level` for `tape_out_seg_ns`.
        self.close_tape_half_period(self.tape_out_level, self.tape_out_seg_ns);
        self.tape_out_level = level;
        self.tape_out_seg_ns = NS_PER_TICK as u32;
    }

    /// Fold one completed output half-period into the captured pulse stream.
    fn close_tape_half_period(&mut self, level: bool, duration_ns: u32) {
        if duration_ns == 0 {
            return;
        }
        if duration_ns >= TAPE_OUT_GAP_NS {
            // A sustained level is silence, not carrier. Drop any half waiting for
            // a partner and record a gap for a low run (a high DC run is ignored).
            self.tape_out_pending_half = None;
            if !level {
                self.tape_out.push(TapePulse::Gap { duration_ns });
            }
            return;
        }
        match self.tape_out_pending_half.take() {
            None => self.tape_out_pending_half = Some(duration_ns),
            Some(first) => self.tape_out.push(TapePulse::Cycles {
                half_period_ns: (first + duration_ns) / 2,
                count: 1,
            }),
        }
    }

    /// Drain the cassette waveform written since the last call (the runtime
    /// encodes it to a `.uef` for SAVE). Flushes the in-flight half-period first.
    pub fn take_tape_output(&mut self) -> Vec<TapePulse> {
        let level = self.tape_out_level;
        let seg = self.tape_out_seg_ns;
        self.close_tape_half_period(level, seg);
        self.tape_out_seg_ns = 0;
        self.tape_out_pending_half = None;
        std::mem::take(&mut self.tape_out)
    }

    /// Sample the 1-bit loudspeaker (8255 PC2) into the audio buffer, downsampling
    /// the 1 MHz master clock to the 48 kHz output rate with a fractional
    /// accumulator. A high PC2 drives the cone one way, low the other — so a
    /// program toggling the bit makes a square-wave tone.
    fn tick_audio(&mut self) {
        self.audio_accum += AUDIO_SAMPLE_RATE;
        if self.audio_accum >= ATOM_CLOCK_HZ {
            self.audio_accum -= ATOM_CLOCK_HZ;
            let sample = if self.ppi.port_c() & SPEAKER_BIT != 0 {
                0.5
            } else {
                -0.5
            };
            self.audio_buffer.push(sample);
        }
    }

    /// Drain the speaker waveform accumulated since the last call (the runtime
    /// pushes it into an `AudioPacket` each frame).
    pub fn take_audio_buffer(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.audio_buffer)
    }

    fn mem_read(&mut self, addr: u16) -> u8 {
        match addr {
            0x0000..=0x7FFF => {
                if (addr as usize) < self.ram_size {
                    self.ram[addr as usize]
                } else {
                    0xFF
                }
            }
            0x8000..=0x97FF => self.video_ram[(addr - 0x8000) as usize],
            0x9800..=0x9FFF => 0xFF, // unmapped — open bus
            0xA000..=0xAFFF => {
                let offset = (addr - 0xA000) as usize;
                // A plugged utility ROM shadows the combined ROM's $A000 block.
                match &self.utility_rom {
                    Some(rom) => rom.get(offset).copied().unwrap_or(0xFF),
                    None => self.rom.get(offset).copied().unwrap_or(0xFF),
                }
            }
            0xB000..=0xB003 => {
                self.update_keyboard();
                // Port C inputs (Atom Technical Manual §25.5 / Atomulator
                // `8255.c`): PC7 = the field-sync FS̄ (high during active video,
                // low during flyback — the MOS times its keyboard scan off it),
                // PC6 = REPT (active-low), PC5 = cassette DATA input, PC4 = the
                // 2.4 kHz reference tone.
                let field_active = (self.master_clock % FIELD_TICKS) < FIELD_ACTIVE_TICKS;
                let tone_2400 = (self.master_clock % TONE_PERIOD_TICKS) < TONE_PERIOD_TICKS / 2;
                let cassette = self.cassette.is_loaded() && self.cassette.level();
                let rept_high = !self.keyboard.rept(); // active-low: 1 when not held
                let inputs = (u8::from(field_active) << 7)
                    | (u8::from(rept_high) << 6)
                    | (u8::from(cassette) << 5)
                    | (u8::from(tone_2400) << 4);
                self.ppi.input_c = inputs;
                self.ppi.read((addr - 0xB000) as u8)
            }
            // 6522 VIA (Centronics printer), 16 registers mirrored across the page
            // (MAME `atom.cpp`: `b800-b80f` mirror `0x3f0`).
            0xB800..=0xBBFF => self.via.read((addr & 0x0F) as u8),
            0xB004..=0xBFFF => {
                let offset = 0x1000 + (addr - 0xB000) as usize;
                self.rom.get(offset).copied().unwrap_or(0xFF)
            }
            0xC000..=0xCFFF => {
                let offset = 0x2000 + (addr - 0xC000) as usize;
                self.rom.get(offset).copied().unwrap_or(0xFF)
            }
            0xD000..=0xFFFF => {
                let offset = 0x3000 + (addr - 0xD000) as usize;
                self.rom.get(offset).copied().unwrap_or(0xFF)
            }
        }
    }

    fn mem_write(&mut self, addr: u16, value: u8) {
        match addr {
            0x0000..=0x7FFF if (addr as usize) < self.ram_size => {
                self.ram[addr as usize] = value;
            }
            0x8000..=0x97FF => {
                self.video_ram[(addr - 0x8000) as usize] = value;
            }
            0x9800..=0x9FFF => {} // unmapped — writes ignored
            0xB000 => {
                // Port A: low nibble selects the keyboard column, high nibble
                // carries the MC6847 mode bits. The VDG sees port A's lines.
                self.ppi.write(0, value);
                self.vdg.control = self.ppi.port_a();
            }
            0xB001..=0xB003 => {
                self.ppi.write((addr - 0xB000) as u8, value);
                // CSS (MC6847 colour-set select) is on 8255 PC3, set by a port-C
                // write or a BSR control-word write ($B003) — refresh the VDG
                // from port C after either path (#369).
                self.vdg.css = self.ppi.port_c() & 0x08 != 0;
                // A mode word also moves port A.
                self.vdg.control = self.ppi.port_a();
            }
            // 6522 VIA (Centronics printer) — see `mem_read` (MAME `atom.cpp`).
            0xB800..=0xBBFF => self.via.write((addr & 0x0F) as u8, value),
            _ => {}
        }
    }

    #[must_use]
    pub fn framebuffer(&self) -> &[u32] {
        self.vdg.framebuffer()
    }

    #[must_use]
    pub fn framebuffer_width(&self) -> u32 {
        self.vdg.framebuffer_width()
    }

    #[must_use]
    pub fn framebuffer_height(&self) -> u32 {
        self.vdg.framebuffer_height()
    }

    pub fn press_key(&mut self, key: AtomKey) {
        self.set_key(key, true);
    }

    pub fn release_key(&mut self, key: AtomKey) {
        self.set_key(key, false);
    }

    fn set_key(&mut self, key: AtomKey, pressed: bool) {
        match key {
            AtomKey::Shift => self.keyboard.set_shift(pressed),
            AtomKey::Ctrl => self.keyboard.set_ctrl(pressed),
            AtomKey::Rept => self.keyboard.set_rept(pressed),
            other => {
                if let Some((row, col)) = other.matrix() {
                    self.keyboard.set_key(row, col, pressed);
                }
            }
        }
    }

    pub fn release_all_keys(&mut self) {
        self.keyboard.release_all();
    }

    #[must_use]
    pub fn peek_memory(&self, addr: u16) -> u8 {
        match addr {
            0x0000..=0x7FFF if (addr as usize) < self.ram_size => self.ram[addr as usize],
            0x8000..=0x97FF => self.video_ram[(addr - 0x8000) as usize],
            0x9800..=0x9FFF => 0xFF,
            0xB000 => self.vdg.control,
            0xA000..=0xAFFF => {
                let offset = (addr - 0xA000) as usize;
                match &self.utility_rom {
                    Some(rom) => rom.get(offset).copied().unwrap_or(0xFF),
                    None => self.rom.get(offset).copied().unwrap_or(0xFF),
                }
            }
            0xB004..=0xBFFF => self
                .rom
                .get(0x1000 + (addr - 0xB000) as usize)
                .copied()
                .unwrap_or(0xFF),
            0xC000..=0xCFFF => self
                .rom
                .get(0x2000 + (addr - 0xC000) as usize)
                .copied()
                .unwrap_or(0xFF),
            0xD000..=0xFFFF => self
                .rom
                .get(0x3000 + (addr - 0xD000) as usize)
                .copied()
                .unwrap_or(0xFF),
            _ => 0xFF,
        }
    }

    #[must_use]
    pub fn cpu(&self) -> &M6502 {
        &self.cpu
    }

    pub fn cpu_mut(&mut self) -> &mut M6502 {
        &mut self.cpu
    }

    #[must_use]
    pub fn master_clock(&self) -> u64 {
        self.master_clock
    }

    #[must_use]
    pub fn frame_count(&self) -> u64 {
        self.frame_count
    }
}

impl AcornAtom {
    /// Read one byte with no side effects (alias of `peek_memory`).
    #[must_use]
    pub fn peek(&self, addr: u16) -> u8 {
        self.peek_memory(addr)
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
            self.tick();
            ticks += 1;
        }
        while !self.cpu.instruction_complete() && ticks < 4096 {
            self.tick();
            ticks += 1;
        }
        ticks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 8255 mode word the MOS writes at reset: port A out, port B in,
    /// port C upper in, port C lower out. Test ROMs that never run the MOS
    /// get it here instead.
    const MOS_PPI_MODE: u8 = 0x8A;

    fn atom(rom: Vec<u8>, ram_size: usize) -> AcornAtom {
        let mut sys = AcornAtom::new(rom, ram_size);
        sys.mem_write(0xB003, MOS_PPI_MODE);
        sys
    }

    #[test]
    fn cpu_port_a_reads_and_writes_each_strobe_the_printer_for_one_clock() {
        let mut rom = vec![0xEA; 0x6000];
        let program = [
            0xA9, 0xFF, 0x8D, 0x03, 0xB8, // DDRA = outputs
            0xA9, 0x0A, 0x8D, 0x0C, 0xB8, // CA2 = pulse output
            0xA9, b'H', 0x8D, 0x01, 0xB8, // normal write: print H
            0xAD, 0x01, 0xB8, // normal read: print H again
            0xAD, 0x0F, 0xB8, // alternate read: no strobe
            0xA9, b'I', 0x8D, 0x0F, 0xB8, // alternate write: no strobe
            0xA9, b'J', 0x8D, 0x01, 0xB8, // normal write: print J
            0x4C, 0x1F, 0xD0, // loop at $D01F
        ];
        rom[0x3000..0x3000 + program.len()].copy_from_slice(&program);
        rom[0x5FFC..0x5FFE].copy_from_slice(&0xD000u16.to_le_bytes());
        let mut sys = atom(rom, 0x0A00);
        let mut low_clocks = Vec::new();
        let mut pulse_accesses = Vec::new();
        for _ in 0..120 {
            sys.tick();
            if !sys.via.ca2_out {
                low_clocks.push(sys.master_clock);
                pulse_accesses.push((sys.cpu.addr, sys.cpu.rw));
            }
        }
        assert_eq!(sys.take_printer_output(), b"HHJ");
        assert_eq!(
            pulse_accesses,
            [(0xB801, false), (0xB801, true), (0xB801, false)]
        );
        assert_eq!(low_clocks.len(), 3);
        assert!(
            low_clocks.windows(2).all(|pair| pair[1] > pair[0] + 1),
            "each access produces one isolated low clock, not a held level"
        );
    }

    /// `*` (the COS command prefix) is SHIFT + the `:` key, probed against the
    /// real MOS — not a dedicated key. Confirm SHIFT+Colon echoes `*` (0x2A).
    #[test]
    #[ignore = "FIXTURE: needs the real Atom ROM"]
    fn star_is_shift_colon_on_the_real_mos() {
        let path = std::path::PathBuf::from(std::env::var("HOME").expect("HOME"))
            .join(".emu198x/roms/acorn-atom/atom.rom");
        let rom = std::fs::read(&path).expect("real Atom ROM");
        let mut sys = atom(rom, 0x0A00);
        for _ in 0..120 {
            sys.run_frame();
        }
        // The screen cell just after the prompt's last '>' (display code 0x3E).
        let prompt = (0x8000u16..0x8200)
            .rev()
            .find(|&a| sys.peek(a) & 0x3f == 0x3e)
            .map(|a| a + 1)
            .expect("prompt on screen");

        sys.press_key(AtomKey::Shift);
        sys.press_key(AtomKey::Colon);
        sys.run_frame();
        sys.release_key(AtomKey::Colon);
        sys.release_key(AtomKey::Shift);
        for _ in 0..4 {
            sys.run_frame();
        }
        assert_eq!(sys.peek(prompt), 0x2a, "SHIFT+Colon should type '*'");
    }

    /// DELETE — the (4,1) key — removes the char to the left and steps the
    /// cursor back, probed against the real MOS.
    #[test]
    #[ignore = "FIXTURE: needs the real Atom ROM"]
    fn delete_removes_the_previous_char() {
        let path = std::path::PathBuf::from(std::env::var("HOME").expect("HOME"))
            .join(".emu198x/roms/acorn-atom/atom.rom");
        let rom = std::fs::read(&path).expect("real Atom ROM");
        let mut sys = atom(rom, 0x0A00);
        for _ in 0..120 {
            sys.run_frame();
        }
        let prompt = (0x8000u16..0x8200)
            .rev()
            .find(|&a| sys.peek(a) & 0x3f == 0x3e)
            .expect("prompt");
        // Type "AB", then DELETE should remove the 'B'.
        for k in [AtomKey::A, AtomKey::B] {
            sys.press_key(k);
            // Hold three 20 ms fields so the COS keyboard scan debounces the
            // key across more than one scan — one field is a single scan and
            // drops it. Same hold as `tap` in `tests/tape_load.rs`.
            for _ in 0..3 {
                sys.run_frame();
            }
            sys.release_key(k);
            for _ in 0..3 {
                sys.run_frame();
            }
        }
        assert_eq!(sys.peek(prompt + 2), 0x02, "'B' (display 0x02) typed");
        sys.press_key(AtomKey::Delete);
        for _ in 0..3 {
            sys.run_frame();
        }
        sys.release_key(AtomKey::Delete);
        for _ in 0..3 {
            sys.run_frame();
        }
        assert_ne!(sys.peek(prompt + 2), 0x02, "DELETE removed the 'B'");
    }

    /// The two bidirectional cursor keys move the edit cursor on the real MOS:
    /// `CursorUpDown` up / SHIFT-down, `CursorLeftRight` right / SHIFT-left.
    #[test]
    #[ignore = "FIXTURE: needs the real Atom ROM"]
    fn cursor_keys_move_the_cursor() {
        let path = std::path::PathBuf::from(std::env::var("HOME").expect("HOME"))
            .join(".emu198x/roms/acorn-atom/atom.rom");
        let rom = std::fs::read(&path).expect("real Atom ROM");

        // Cursor marker = the inverse cell (>= 0x80), as (row, col) on screen.
        let cursor = |sys: &AcornAtom| -> (u16, u16) {
            let a = (0x8000u16..0x8200)
                .find(|&a| sys.peek(a) >= 0x80)
                .expect("a cursor marker");
            ((a - 0x8000) / 32, (a - 0x8000) % 32)
        };
        // Press a key (optionally with SHIFT) from a fresh prompt with "123"
        // typed, returning the cursor delta (drow, dcol).
        let delta = |key: AtomKey, shift: bool| -> (i32, i32) {
            let mut sys = atom(rom.clone(), 0x0A00);
            for _ in 0..120 {
                sys.run_frame();
            }
            for k in [AtomKey::Num1, AtomKey::Num2, AtomKey::Num3] {
                sys.press_key(k);
                // Three fields: one is a single COS scan and debounces away.
                for _ in 0..3 {
                    sys.run_frame();
                }
                sys.release_key(k);
                for _ in 0..3 {
                    sys.run_frame();
                }
            }
            let (r0, c0) = cursor(&sys);
            if shift {
                sys.press_key(AtomKey::Shift);
            }
            sys.press_key(key);
            for _ in 0..3 {
                sys.run_frame();
            }
            sys.release_key(key);
            if shift {
                sys.release_key(AtomKey::Shift);
            }
            for _ in 0..3 {
                sys.run_frame();
            }
            let (r1, c1) = cursor(&sys);
            (i32::from(r1) - i32::from(r0), i32::from(c1) - i32::from(c0))
        };

        assert_eq!(delta(AtomKey::CursorUpDown, false), (-1, 0), "up");
        assert_eq!(delta(AtomKey::CursorUpDown, true), (1, 0), "shift = down");
        assert_eq!(delta(AtomKey::CursorLeftRight, false), (0, 1), "right");
        assert_eq!(
            delta(AtomKey::CursorLeftRight, true),
            (0, -1),
            "shift = left"
        );
    }

    /// LOCK is a shift-lock: after pressing it, letters come out shifted
    /// (inverse video, display code 0x80+), probed against the real MOS.
    #[test]
    #[ignore = "FIXTURE: needs the real Atom ROM"]
    fn lock_shifts_following_letters() {
        let path = std::path::PathBuf::from(std::env::var("HOME").expect("HOME"))
            .join(".emu198x/roms/acorn-atom/atom.rom");
        let rom = std::fs::read(&path).expect("real Atom ROM");
        let mut sys = atom(rom, 0x0A00);
        for _ in 0..120 {
            sys.run_frame();
        }
        let prompt = (0x8000u16..0x8200)
            .rev()
            .find(|&a| sys.peek(a) & 0x3f == 0x3e)
            .expect("prompt");
        sys.press_key(AtomKey::Lock);
        // Three fields: one is a single COS scan and debounces away.
        for _ in 0..3 {
            sys.run_frame();
        }
        sys.release_key(AtomKey::Lock);
        for _ in 0..3 {
            sys.run_frame();
        }
        sys.press_key(AtomKey::A);
        for _ in 0..3 {
            sys.run_frame();
        }
        sys.release_key(AtomKey::A);
        for _ in 0..3 {
            sys.run_frame();
        }
        assert_eq!(
            sys.peek(prompt + 1),
            0x81,
            "LOCK makes 'A' come out shifted"
        );
    }

    /// COPY reads the character under the copy cursor into the input. Type a
    /// distinctive line, RETURN it, walk the copy cursor onto a known character,
    /// press COPY, and confirm the MOS outputs that character (caught at OSWRCH,
    /// $FFF4) — proving COPY is the (5,1) key, not a fixed control code.
    #[test]
    #[ignore = "FIXTURE: needs the real Atom ROM"]
    fn copy_reads_the_char_under_the_cursor() {
        let path = std::path::PathBuf::from(std::env::var("HOME").expect("HOME"))
            .join(".emu198x/roms/acorn-atom/atom.rom");
        let rom = std::fs::read(&path).expect("real Atom ROM");
        let tap = |sys: &mut AcornAtom, k: AtomKey| {
            sys.press_key(k);
            sys.run_frame();
            sys.release_key(k);
            for _ in 0..3 {
                sys.run_frame();
            }
        };
        let mut sys = atom(rom, 0x0A00);
        for _ in 0..120 {
            sys.run_frame();
        }
        // Leave ">QQQQQ" on screen, then walk the copy cursor up onto the text.
        for _ in 0..5 {
            tap(&mut sys, AtomKey::Q);
        }
        tap(&mut sys, AtomKey::Return);
        tap(&mut sys, AtomKey::CursorUpDown);
        tap(&mut sys, AtomKey::CursorUpDown);
        tap(&mut sys, AtomKey::CursorLeftRight);

        // The copy cursor is the inverse cell (>= 0x80) up in the text area; read
        // the character it sits on (display code -> ASCII).
        let cursor = (0x8000u16..0x81e0)
            .find(|&a| sys.peek(a) >= 0x80)
            .expect("copy cursor on screen");
        let display = sys.peek(cursor) & 0x3f;
        let under = if display < 0x20 {
            display + 0x40
        } else {
            display
        };

        sys.press_key(AtomKey::Copy);
        let mut emitted = None;
        for _ in 0..20000 {
            sys.step_instruction();
            if sys.cpu().regs.pc == 0xFFF4 {
                emitted = Some(sys.cpu().regs.a);
                break;
            }
        }
        assert_eq!(
            emitted,
            Some(under),
            "COPY outputs the character under the copy cursor"
        );
    }

    #[test]
    fn load_program_injects_into_ram_and_autoruns() {
        let mut sys = atom(trap_rom(), 0x0A00);
        // LDA #$42 ; STA $80 ; JMP * (loop) — at $0200.
        let program = [0xA9, 0x42, 0x85, 0x80, 0x4C, 0x04, 0x02];
        assert!(sys.load_program(0x0200, &program, 0x0200, true));
        assert_eq!(sys.peek(0x0200), 0xA9, "program bytes land in RAM");
        for _ in 0..4 {
            sys.run_frame();
        }
        assert_eq!(sys.peek(0x0080), 0x42, "auto-run executed the program");
    }

    #[test]
    fn load_program_into_video_ram() {
        let mut sys = atom(trap_rom(), 0x0A00);
        // A screen image (e.g. a 6 KB graphics dump) loads into video RAM.
        assert!(sys.load_program(0x8000, &[0x11, 0x22, 0x33], 0x8000, false));
        assert_eq!(sys.peek(0x8000), 0x11);
        assert_eq!(sys.peek(0x8002), 0x33);
        // A full 6 KB image fills $8000-$97FF; one byte past the end is rejected.
        assert!(sys.load_program(0x8000, &[0xEE; 6144], 0x8000, false));
        assert_eq!(sys.peek(0x97FF), 0xEE);
        assert!(!sys.load_program(0x9700, &[0u8; 0x200], 0x9700, false));
    }

    #[test]
    fn load_program_rejects_an_image_past_ram() {
        let mut sys = atom(trap_rom(), 0x0A00);
        // load $0900 + 0x200 bytes runs past ram_size 0x0A00.
        assert!(!sys.load_program(0x0900, &[0u8; 0x200], 0x0900, false));
        // ROM/I-O space is not loadable either.
        assert!(!sys.load_program(0xD000, &[0u8; 4], 0xD000, false));
    }

    #[test]
    fn toggling_the_speaker_produces_a_waveform() {
        let mut sys = atom(trap_rom(), 0x0A00);
        // LDA $B002 ; EOR #$04 ; STA $B002 ; JMP $0200 — the canonical Atom beeper
        // loop (XOR PC2 with 4), at $0200.
        let toggler = [
            0xA9, 0x8A, // LDA #$8A  8255 mode, as the MOS sets it
            0x8D, 0x03, 0xB0, // STA $B003
            0xAD, 0x02, 0xB0, // LDA $B002 (loop, $0205)
            0x49, 0x04, // EOR #$04
            0x8D, 0x02, 0xB0, // STA $B002
            0x4C, 0x05, 0x02, // JMP $0205
        ];
        sys.load_program(0x0200, &toggler, 0x0200, true);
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
        let mut sys = atom(trap_rom(), 0x0A00);
        sys.run_frame();
        let audio = sys.take_audio_buffer();
        assert!(!audio.is_empty(), "samples are emitted even when silent");
        // Nothing touches PC2, so every sample sits at the same DC level.
        assert!(
            audio.iter().all(|&s| (s - audio[0]).abs() < f32::EPSILON),
            "an idle speaker produces no waveform"
        );
    }

    #[test]
    fn cassette_output_captures_the_carrier_tone() {
        let mut sys = atom(trap_rom(), 0x0A00);
        // PC0 + PC1 high: the hardware gates the free-running 2.4 kHz reference
        // onto the cassette line (a continuous carrier).
        sys.mem_write(0xB002, 0x03);
        // Three 20 ms fields — ~144 cycles of 2400 Hz, well past the receiver's
        // 64-cycle carrier-detection threshold.
        for _ in 0..3 {
            sys.run_frame();
        }

        let pulses = sys.take_tape_output();
        let cycles: Vec<u32> = pulses
            .iter()
            .filter_map(|p| match p {
                TapePulse::Cycles { half_period_ns, .. } => Some(*half_period_ns),
                _ => None,
            })
            .collect();
        assert!(!cycles.is_empty(), "the carrier is captured as cycles");
        // ~208 µs half-period — below the 312.5 µs threshold, so it demodulates
        // as the 2400 Hz high tone (carrier), not 1200 Hz data.
        assert!(
            cycles.iter().all(|&h| h < 312_500),
            "captured carrier classifies as 2400 Hz: {cycles:?}"
        );

        // And the demodulator recognises it as carrier.
        let mut receiver = CassetteReceiver::new();
        receiver.load(pulses);
        let mut saw_carrier = false;
        while !receiver.finished() {
            receiver.advance(1000, &mut |event| {
                if matches!(
                    event,
                    emu198x_common_acorn_cassette::CassetteEvent::HighTone
                ) {
                    saw_carrier = true;
                }
            });
        }
        assert!(saw_carrier, "captured tone demodulates as a high tone");
    }

    #[test]
    fn cassette_output_idle_is_silent() {
        let mut sys = atom(trap_rom(), 0x0A00);
        // PC0 low: the line stays low — no carrier, nothing meaningful captured.
        sys.run_frame();
        let pulses = sys.take_tape_output();
        assert!(
            pulses.iter().all(|p| matches!(p, TapePulse::Gap { .. })),
            "an idle line yields no tone cycles"
        );
    }

    #[test]
    fn take_audio_buffer_drains() {
        let mut sys = atom(trap_rom(), 0x0A00);
        sys.run_frame();
        assert!(!sys.take_audio_buffer().is_empty());
        assert!(
            sys.take_audio_buffer().is_empty(),
            "draining twice yields nothing the second time"
        );
    }

    fn trap_rom() -> Vec<u8> {
        // 24 KB combined ROM. OS reset vector at $FFFC → $D000.
        let mut rom = vec![0xEAu8; 0x6000];
        rom[0x3FFC] = 0x00;
        rom[0x3FFD] = 0xD0;
        rom[0x3000] = 0x4C;
        rom[0x3001] = 0x00;
        rom[0x3002] = 0xD0;
        rom
    }

    /// Save-state must capture LIVE machine state (6502 + PPI + MC6847 VDG +
    /// RAM/video RAM), not cold-boot from ROM. Serialise, advance (so the state
    /// differs), then deserialise the first snapshot and confirm re-serialising
    /// it is byte-identical — every stateful field round-trips, including the
    /// 1 KB video RAM and the VDG's last-scanned buffer.
    #[test]
    fn snapshot_round_trips_live_state() {
        let mut sys = atom(trap_rom(), 0x0A00);
        sys.run_frame();
        sys.poke(0x0100, 0xA5); // a low-RAM byte to carry across the snapshot
        sys.run_frame();
        let s1 = postcard::to_allocvec(&sys).expect("encode snapshot");

        sys.run_frame(); // advance past the snapshot point
        let s2 = postcard::to_allocvec(&sys).expect("encode again");
        assert_ne!(s1, s2, "running a frame should change the serialised state");

        let restored: AcornAtom = postcard::from_bytes(&s1).expect("decode snapshot");
        let s3 = postcard::to_allocvec(&restored).expect("re-encode restored");
        assert_eq!(
            s1, s3,
            "restore should reproduce the snapshot state exactly"
        );
        assert_eq!(restored.peek(0x0100), 0xA5, "poked RAM byte must survive");
    }

    #[test]
    fn frame_advances_count() {
        let mut sys = atom(trap_rom(), 0x0A00);
        let _ = sys.run_frame();
        assert_eq!(sys.frame_count(), 1);
    }

    #[test]
    fn ram_round_trips() {
        let mut sys = atom(trap_rom(), 0x0A00);
        sys.mem_write(0x0100, 0x42);
        assert_eq!(sys.mem_read(0x0100), 0x42);
    }

    #[test]
    fn video_ram_is_6k_linear() {
        let mut sys = atom(trap_rom(), 0x0A00);
        // $8000-$97FF is 6 KB of linear RAM (graphics modes need it) — distinct
        // locations, not the old 1 KB mirror.
        sys.mem_write(0x8000, 0xAB);
        sys.mem_write(0x97FF, 0xCD); // top of video RAM
        assert_eq!(sys.mem_read(0x8000), 0xAB);
        assert_eq!(sys.mem_read(0x97FF), 0xCD);
        assert_eq!(sys.mem_read(0x8400), 0x00, "$8400 no longer mirrors $8000");
        // $9800-$9FFF is unmapped (open bus).
        assert_eq!(sys.mem_read(0x9800), 0xFF);
    }

    /// Render a frame with the given port-A control byte and video-RAM fill, and
    /// return the resulting framebuffer.
    fn render_with(control: u8, fill: impl Fn(u16) -> u8) -> Vec<u32> {
        let mut sys = atom(trap_rom(), 0x0A00);
        for addr in 0x8000u16..0x9800 {
            sys.mem_write(addr, fill(addr));
        }
        sys.mem_write(0xB000, control);
        sys.run_frame();
        sys.framebuffer().to_vec()
    }

    #[test]
    fn graphics_mode_is_selected_by_the_ag_bit() {
        // Same video RAM, alpha (A/G=0) vs graphics (A/G = PA4 = $10). The two
        // renders must differ — proving PA4 drives A/G. The old code read bit 7,
        // so both came out as alpha and rendered an identical flat field (#367).
        let alpha = render_with(0x00, |_| 0xFF);
        let graphics = render_with(0x10, |_| 0xFF);
        assert_ne!(alpha, graphics, "PA4 (A/G) must switch alpha vs graphics");
    }

    #[test]
    fn graphics_mode_draws_a_spatial_pattern() {
        // RG6 (A/G + GM=0b110), top half of video RAM lit, bottom half clear.
        let control = 0x10 | (0b110 << 5);
        let frame = render_with(control, |addr| if addr < 0x8C00 { 0xFF } else { 0x00 });
        let distinct: std::collections::HashSet<u32> = frame.iter().copied().collect();
        // Lit pixels, dark pixels, and the border = three colours; the old flat
        // field would be at most two.
        assert!(
            distinct.len() >= 3,
            "a half-lit graphics screen yields lit, dark, and border regions"
        );
    }

    #[test]
    fn graphics_modes_respond_to_video_ram() {
        let control = 0x10 | (0b110 << 5);
        let lit = render_with(control, |_| 0xFF);
        let dark = render_with(control, |_| 0x00);
        assert_ne!(
            lit, dark,
            "the graphics render must read the 6 KB video RAM"
        );
    }

    #[test]
    fn utility_rom_pages_into_the_a000_slot() {
        let mut sys = atom(trap_rom(), 0x0A00);
        // The combined trap ROM leaves $A000 empty (reads its NOP fill).
        assert!(!sys.utility_rom_present());
        let empty = sys.mem_read(0xA000);

        // Plug a 4 KB utility ROM with a recognisable signature.
        let mut pack = vec![0u8; 0x1000];
        pack[0] = 0x4B; // 'K'
        pack[0xFFF] = 0x99;
        sys.insert_utility_rom(pack);
        assert!(sys.utility_rom_present());
        assert_eq!(sys.mem_read(0xA000), 0x4B, "utility ROM shadows $A000");
        assert_eq!(sys.mem_read(0xAFFF), 0x99, "top of the 4 KB slot");
        assert_eq!(sys.peek_memory(0xA000), 0x4B);

        // A short image reads $FF past its end; removing it restores the combined ROM.
        sys.insert_utility_rom(vec![0x01]);
        assert_eq!(sys.mem_read(0xA001), 0xFF);
        sys.remove_utility_rom();
        assert_eq!(
            sys.mem_read(0xA000),
            empty,
            "removal exposes the combined ROM"
        );
    }

    #[test]
    fn vdg_control_register_round_trips() {
        let mut sys = atom(trap_rom(), 0x0A00);
        sys.mem_write(0xB000, 0x80);
        assert_eq!(sys.mem_read(0xB000), 0x80);
    }

    #[test]
    fn rom_writes_ignored() {
        let mut sys = atom(trap_rom(), 0x0A00);
        sys.mem_write(0xF000, 0xFF);
        assert_eq!(sys.mem_read(0xF000), 0xEA);
    }

    #[test]
    fn shift_and_ctrl_register_on_port_b() {
        let mut sys = atom(trap_rom(), 0x0A00);
        // Drive a column and read port B ($B001). Idle = all rows high (active-low).
        sys.mem_write(0xB000, 0x01); // select column 1 (also clears the gfx nibble)
        let idle = sys.mem_read(0xB001);
        assert_eq!(idle & 0xC0, 0xC0, "SHIFT/CTRL idle high (not pressed)");

        // SHIFT pulls port B bit 7 low; CTRL pulls bit 6 low — both regardless
        // of the selected column.
        sys.press_key(AtomKey::Shift);
        sys.mem_write(0xB000, 0x01);
        assert_eq!(sys.mem_read(0xB001) & 0x80, 0, "SHIFT held = PB7 low");
        assert_eq!(sys.mem_read(0xB001) & 0x40, 0x40, "CTRL still high");

        sys.press_key(AtomKey::Ctrl);
        sys.mem_write(0xB000, 0x05); // a different column
        assert_eq!(
            sys.mem_read(0xB001) & 0xC0,
            0,
            "SHIFT+CTRL both low, any column"
        );

        sys.release_key(AtomKey::Shift);
        sys.release_key(AtomKey::Ctrl);
        sys.mem_write(0xB000, 0x01);
        assert_eq!(
            sys.mem_read(0xB001) & 0xC0,
            0xC0,
            "released = both high again"
        );
    }

    #[test]
    fn field_sync_is_high_during_active_video_low_in_flyback() {
        let mut sys = atom(trap_rom(), 0x0A00);
        // Sample PC7 across one full field (FS̄ depends only on master_clock).
        let mut high = 0u64;
        for _ in 0..FIELD_TICKS {
            sys.tick();
            if sys.mem_read(0xB002) & 0x80 != 0 {
                high += 1;
            }
        }
        // FS̄ is high through the 192 active lines of the 312-line PAL field
        // (~61.5%) and low during the 120-line flyback (#373).
        let ratio = high as f64 / FIELD_TICKS as f64;
        assert!(
            (ratio - 192.0 / 312.0).abs() < 0.02,
            "field-sync duty was {ratio}, expected ~{}",
            192.0 / 312.0
        );
    }

    #[test]
    fn rept_drives_port_c_bit_6_active_low() {
        let mut sys = atom(trap_rom(), 0x0A00);
        // REPT is on port C bit 6, active-low: high when not held.
        assert_eq!(sys.mem_read(0xB002) & 0x40, 0x40, "REPT idle high");
        sys.press_key(AtomKey::Rept);
        assert_eq!(sys.mem_read(0xB002) & 0x40, 0, "REPT held = PC6 low");
        sys.release_key(AtomKey::Rept);
        assert_eq!(sys.mem_read(0xB002) & 0x40, 0x40, "released = high again");
    }

    #[test]
    fn css_comes_from_port_c_not_the_keyboard_column() {
        let mut sys = atom(trap_rom(), 0x0A00);
        // Driving keyboard column 0x0F (PA3 high) must NOT enable CSS — PA3 is a
        // keyboard scan line, not the MC6847 colour-set select (#369).
        sys.mem_write(0xB000, 0x0F);
        assert!(!sys.vdg.css, "keyboard column PA3 must not drive CSS");

        // A direct port-C write with bit 3 set enables CSS.
        sys.mem_write(0xB002, 0x08);
        assert!(sys.vdg.css, "PC3 high enables CSS");

        // Clearing PC3 disables it again.
        sys.mem_write(0xB002, 0x00);
        assert!(!sys.vdg.css);

        // The 8255 BSR control word ($B003) sets PC3 too: bit index 3, set bit.
        sys.mem_write(0xB003, 0x07);
        assert!(sys.vdg.css, "BSR set of PC3 enables CSS");
    }

    #[test]
    fn cassette_level_drives_pc5() {
        let mut sys = atom(trap_rom(), 0x0A00);
        // One long cycle: the line is low for 1 ms, then high for 1 ms. The tape
        // advances one 1 µs tick per cycle, so 1500 ticks lands in the high half.
        sys.insert_tape(vec![TapePulse::Cycles {
            half_period_ns: 1_000_000,
            count: 1,
        }]);
        assert!(sys.tape_loaded());

        for _ in 0..500 {
            sys.tick();
        }
        assert_eq!(
            sys.mem_read(0xB002) & 0x20,
            0,
            "PC5 cassette-data low in the first half of the cycle"
        );

        for _ in 0..1000 {
            sys.tick();
        }
        assert_eq!(
            sys.mem_read(0xB002) & 0x20,
            0x20,
            "PC5 cassette-data high in the second half of the cycle"
        );
    }
}
