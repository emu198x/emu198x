//! The Atari ST: the 520ST and 1040ST (STF), PAL and NTSC.
//!
//! A 68000 at a quarter of the master clock, with:
//!
//! - **GLUE and MMU** (`emu198x-atari-st-glue-mmu`): video timing, the video counter,
//!   RAM mapping and the DMA address.
//! - **Shifter** (`emu198x-atari-st-shifter`): pixels from the MMU's video words.
//! - **MFP 68901** (`emu198x-motorola-mfp-68901`): timers and the interrupt
//!   controller, on a 2.4576 MHz crystal of its own.
//! - **Two 6850 ACIAs** (`emu198x-motorola-acia-6850`): the keyboard link at
//!   7812.5 baud and MIDI at 31250, both from a 500 kHz clock.
//! - **YM2149** (`emu198x-gi-ay-3-8910` in its YM2149 variant): sound at
//!   a quarter of the CPU clock, its port A selecting the floppy drive and side.
//! - **WD1772** (`emu198x-western-digital-wd1770`) behind the DMA chip ([`dma`]).
//! - **The IKBD** ([`ikbd`]): keyboard, mouse, joysticks and clock, simulated
//!   at the protocol level.
//!
//! # Clocking
//!
//! One [`AtariSt::tick`] is one CPU cycle: four master clocks, 32.084988 MHz
//! on a PAL machine and 32.0424 MHz on NTSC. The CPU, the GLUE, the MMU and
//! the Shifter all step on it; nothing modelled here observes the master clock
//! more finely. The YM2149 steps every fourth cycle and the ACIAs' 500 kHz
//! clock every sixteenth. The MFP's crystal is unrelated, so an integer
//! accumulator steps it 2,457,600 times for every CPU-clock's worth of cycles:
//! exact, with no drift.
//!
//! # Memory map
//!
//! | Range | |
//! |---|---|
//! | `$000000`–`$000007` | ROM's first eight bytes (the reset vectors), read only |
//! | `$000000`–`$3FFFFF` | RAM through the MMU; the first 2 KB is supervisor-only |
//! | `$FA0000`–`$FBFFFF` | Cartridge; reads `$FFFF` with none fitted |
//! | `$FC0000`–`$FEFFFF` | 192 KB TOS (TOS 1.0x) |
//! | `$E00000`–`$E3FFFF` | 256 KB TOS (TOS 1.06 and later) |
//! | `$FF8000`–`$FFFFFF` | I/O, supervisor-only |
//!
//! Anything else is a bus error, as are writes to ROM, user-mode access to
//! the protected ranges, and I/O addresses an STF does not decode. EmuTOS and
//! TOS find out which hardware is present by catching those bus errors.
//!
//! # Interrupts
//!
//! The GLUE raises HBL at level 2 and VBL at level 4, both autovectored; each
//! stays pending until acknowledged. The MFP interrupts at level 6 and
//! supplies its own vector. Its GPIP lines carry, active low: the ACIAs'
//! combined interrupt (bit 4), the floppy controller's INTRQ (bit 5) and the
//! monochrome monitor detect (bit 7). Bit 0 is the printer port's BUSY. Timer
//! B's input is display enable.
//!
//! # Printer port joysticks
//!
//! The four-player adapter joins two joysticks to the printer port. A closed
//! switch grounds its line. *ST Format* published the wiring in January 1991,
//! and *Leatherneck* (Microdeal, 1988) and *Dynablaster* (1992) read it:
//!
//! | Line | Chip | Switch |
//! |------|------|--------|
//! | Data 0 to 3 | YM2149 port B, bits 0 to 3 | joystick 3 up, down, left, right |
//! | Data 4 to 7 | YM2149 port B, bits 4 to 7 | joystick 4 up, down, left, right |
//! | STROBE | YM2149 port A, bit 5 | joystick 3 fire |
//! | BUSY | MFP GPIP, bit 0 | joystick 4 fire |
//!
//! # Bus timing
//!
//! The MMU shares RAM with the video fetch on a four-cycle rhythm, so every
//! CPU bus cycle ends on a four-cycle boundary: an access that would end
//! between them waits. This is the ST's familiar "rounding to four cycles".
//!
//! Writes to the GLUE's sync and resolution registers do not wait. Programs
//! place them two cycles off the rhythm with an `EXG` before the write, and the
//! result differs on hardware: Troed of SYNC's WSDETECT (2015) relies on it.
//! The YM2149 does not wait either, but takes one cycle longer to answer.
//!
//! The horizontal and vertical blank interrupts have no vector of their own, so
//! the GLUE answers with VPA and the 68000 waits for its E clock, which runs at
//! a tenth of the CPU clock and never stops (MC68000 data sheet, "Enable"). The
//! acknowledge takes 9 to 18 cycles instead of 4, so the handler starts up to
//! 8 cycles later on some lines and frames than on others. E can start in any
//! phase at power-on; here it is always the same one.
//!
//! # Not modelled
//!
//! - The extra wait states of the 6800-style ACIA accesses, and the four the
//!   DMA registers add. ACIA and DMA accesses follow the four-cycle rule only.
//! - The CPU cycles DMA bursts steal.
//! - What the Shifter does with a line whose length is not a multiple of four
//!   words. Hardware can carry the spare words into the next line and shift its
//!   planes, which programs prevent with a "stabiliser"; here every line starts
//!   clean.
//! - The ACSI hard-disk port, the printer port and the RS-232 lines.

#![forbid(unsafe_code)]

pub mod dma;
pub mod ikbd;
mod line_a;

pub use emu198x_atari_st_glue_mmu::Frequency;
pub use emu198x_atari_st_glue_mmu::{GlueMmu, RasterState};
pub use emu198x_atari_st_shifter::Shifter;
pub use emu198x_gi_ay_3_8910::{Ay3_8910, Variant};
pub use emu198x_motorola_acia_6850::Acia6850;
pub use emu198x_motorola_mfp_68901::{Mfp68901, TimerId};
use emu198x_western_digital_wd1770::HeadTiming;
pub use emu198x_western_digital_wd1770::{Disk, Wd1770};
pub use motorola_68000::Cpu68000;
use motorola_68000::bus::{BusStatus, FunctionCode, interrupt_acknowledge_level};
use motorola_68000::cpu::State;
use serde::{Deserialize, Serialize};

pub use dma::Dma;
pub use ikbd::{Ikbd, Stick};

/// The PAL master clock.
pub const PAL_MASTER_HZ: u64 = 32_084_988;
/// The NTSC master clock.
pub const NTSC_MASTER_HZ: u64 = 32_042_400;
/// The MFP's crystal.
pub const MFP_HZ: u64 = 2_457_600;
/// The audio output rate.
pub const AUDIO_SAMPLE_RATE: u32 = 48_000;

/// The colour framebuffer: 384 CPU cycles of each line (the 320 the display
/// covers and 32 of border either side) at two pixels a cycle, by the 200
/// displayed lines and 29 of border above and below.
pub const COLOUR_WIDTH: usize = 768;
pub const COLOUR_HEIGHT: usize = 258;
/// The monochrome framebuffer: the SM124's 640 × 400.
pub const MONO_WIDTH: usize = 640;
pub const MONO_HEIGHT: usize = 400;

/// Samples the sound chip holds between [`AtariSt::take_audio`] calls: a
/// second.
const AUDIO_BUFFER: usize = AUDIO_SAMPLE_RATE as usize;
const BORDER_CYCLES: u16 = 32;
/// CPU cycles the Shifter's pixels run behind display enable: a group
/// starts once its last word has come, the fourth fetch in low resolution,
/// 12 cycles after the first. Medium resolution's groups come sooner, so its
/// picture sits 8 cycles further left inside the same border.
const SHIFTER_DELAY: u16 = 12;
/// How much sooner medium resolution's picture starts than low's.
const MEDIUM_LEAD_CYCLES: u16 = 8;
const BORDER_LINES: u16 = 29;
/// CPU cycles per byte the floppy delivers at double density (32 µs).
const DMA_BYTE_CYCLES: u16 = 256;
/// CPU cycles between IKBD scans of the mouse and sticks (100 Hz).
const IKBD_SCAN_CYCLES: u32 = 80_000;
/// How many more CPU cycles than RAM the MFP takes to answer. The boot loader
/// of Dark Side of the Spoon decrypts itself with the video counter, and only
/// this figure gives real code.
const MFP_WAIT_CYCLES: u8 = 4;
/// How many more CPU cycles than RAM the YM2149 takes to answer. The full-screen
/// loop of Dark Side of the Spoon (1991) has a `MOVE.L` and a `MOVEP.L` to it on
/// every other line, and lasts 512 cycles a line only with this figure.
const PSG_WAIT_CYCLES: u8 = 1;
/// CPU cycles in one tick of the ACIAs' 500 kHz clock.
const SERIAL_CYCLES: u32 = 16;
/// The fewest cycles worth running the CPU alone for.
const SHORTEST_RUN: u32 = 8;
/// The CPU cycle counter's mask for the four-cycle bus rhythm.
const BUS_PHASE: u64 = 3;
/// CPU cycles in one cycle of the 68000's E clock.
const E_CLOCK_CYCLES: u64 = 10;
/// The fewest cycles an autovectored acknowledge takes, counted from zero.
const AUTOVECTOR_LEAST: u8 = 8;

/// An ST model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Model {
    /// 520ST(F/M): 512 KB in bank 0.
    St520,
    /// 1040ST(F): 512 KB in each bank.
    St1040,
}

impl Model {
    fn banks(self) -> (u32, u32) {
        match self {
            Self::St520 => (512 * 1024, 0),
            Self::St1040 => (512 * 1024, 512 * 1024),
        }
    }
}

/// The machine's video standard: which master clock it has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoStandard {
    Pal,
    Ntsc,
}

/// The monitor plugged in. It decides the monochrome-detect line, so TOS
/// picks high resolution for a mono monitor and low for colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Monitor {
    Colour,
    Mono,
}

/// Why a TOS image was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RomError {
    /// Not 192 KB or 256 KB.
    Size(usize),
}

impl std::fmt::Display for RomError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Size(size) => write!(f, "a TOS image is 192 KB or 256 KB, not {size} bytes"),
        }
    }
}

impl std::error::Error for RomError {}

/// Where one line of the display lands in the framebuffer.
struct Window {
    /// The framebuffer index of the line's first pixel.
    row: usize,
    /// The cycle that brings that pixel.
    first_cycle: u16,
    mono: bool,
}

impl Window {
    fn pixels_per_cycle(&self) -> usize {
        if self.mono { 4 } else { 2 }
    }

    fn end_cycle(&self) -> u16 {
        let width = if self.mono { MONO_WIDTH } else { COLOUR_WIDTH };
        self.first_cycle + (width / self.pixels_per_cycle()) as u16
    }

    /// Show the pixels the Shifter made in `cycle`.
    fn put(&self, framebuffer: &mut [u32], cycle: u16, pixels: &[u32]) {
        if cycle < self.first_cycle || cycle >= self.end_cycle() {
            return;
        }
        let at = self.row + usize::from(cycle - self.first_cycle) * self.pixels_per_cycle();
        let row = &mut framebuffer[at..at + self.pixels_per_cycle()];
        match (self.mono, pixels) {
            (true, [_, _, _, _]) => row.copy_from_slice(pixels),
            (true, _) => {}
            (false, [one]) => row.fill(*one),
            // High resolution on a colour monitor: halve it.
            (false, [a, b] | [a, _, b, _]) => row.copy_from_slice(&[*a, *b]),
            (false, _) => {}
        }
    }
}

/// An Atari ST.
#[derive(Serialize, Deserialize)]
pub struct AtariSt {
    pub cpu: Cpu68000,
    pub glue: GlueMmu,
    pub shifter: Shifter,
    pub mfp: Mfp68901,
    pub acia_keyboard: Acia6850,
    pub acia_midi: Acia6850,
    pub psg: Ay3_8910,
    pub fdc: Wd1770,
    pub dma: Dma,
    pub ikbd: Ikbd,

    model: Model,
    standard: VideoStandard,
    monitor: Monitor,
    ram: Vec<u8>,
    /// TOS is firmware: a snapshot does not carry it; the host supplies it
    /// again before restoring.
    #[serde(skip)]
    rom: Vec<u8>,
    rom_base: u32,

    cycle: u64,
    mfp_phase: u64,
    hbl_pending: bool,
    vbl_pending: bool,
    dma_timer: u16,
    ikbd_scan: u32,
    floppy_side: u8,

    framebuffer: Vec<u32>,
    frame_mono: bool,
    /// The AY's sample clock, mirrored to know how many samples it has
    /// produced: AY clocks times the output rate, against the AY rate.
    audio_error: u64,
    audio_pending: usize,
    /// Joysticks 3 and 4, when the four-player adapter is in the printer
    /// port. The saved layout has no room for them, so the host saves them
    /// separately: see [`Self::printer_joysticks`].
    #[serde(skip)]
    printer_joysticks: Option<[Stick; 2]>,

    /// How far the other chips are behind the CPU: see [`Self::run_cpu`]. Both
    /// are zero except inside [`Self::run_frame`].
    #[serde(skip)]
    chips_behind: u32,
    /// The cycle they are behind from.
    #[serde(skip)]
    chips_from: u64,
    /// The same for the GLUE, the Shifter and the picture.
    #[serde(skip)]
    video_behind: u32,
    /// The CPU has reached a chip, so what they will do next may have changed.
    #[serde(skip)]
    chips_reached: bool,
}

/// CPU cycles from the last floppy command to the motor stopping: 9
/// revolutions at 300 RPM (Western Digital WD177X-00 data sheet).
fn motor_off_cycles(standard: VideoStandard) -> u32 {
    (master_hz(standard) / 4 * 9 / 5) as u32
}

fn new_fdc(standard: VideoStandard) -> Wd1770 {
    let mut fdc = Wd1770::new();
    set_fdc_timing(&mut fdc, standard);
    fdc
}

/// Give the controller a WD1772's motor and head times. Saved states leave
/// them out.
fn set_fdc_timing(fdc: &mut Wd1770, standard: VideoStandard) {
    fdc.set_motor_off_cycles(motor_off_cycles(standard));
    let cycles_per_ms = (master_hz(standard) / 4 / 1000) as u32;
    fdc.set_head_timing(HeadTiming::wd1772(cycles_per_ms));
}

impl AtariSt {
    /// An ST of `model` and `standard` with `monitor` attached, running
    /// `tos` (192 KB or 256 KB), powered on.
    ///
    /// # Errors
    ///
    /// [`RomError`] for a TOS image of the wrong size.
    pub fn new(
        model: Model,
        standard: VideoStandard,
        monitor: Monitor,
        tos: Vec<u8>,
    ) -> Result<Self, RomError> {
        let rom_base = rom_base(tos.len())?;
        let (bank0, bank1) = model.banks();
        let cpu_hz = (master_hz(standard) / 4) as u32;
        let mut psg = Ay3_8910::new(cpu_hz / 4, AUDIO_SAMPLE_RATE, AUDIO_BUFFER);
        psg.set_variant(Variant::Ym2149);
        let mut machine = Self {
            cpu: Cpu68000::new(),
            glue: GlueMmu::new(bank0, bank1),
            shifter: Shifter::new(),
            mfp: Mfp68901::new(),
            acia_keyboard: Acia6850::new(),
            acia_midi: Acia6850::new(),
            psg,
            fdc: new_fdc(standard),
            dma: Dma::default(),
            ikbd: Ikbd::new(cpu_hz),
            model,
            standard,
            monitor,
            ram: vec![0; (bank0 + bank1) as usize],
            rom: tos,
            rom_base,
            cycle: 0,
            mfp_phase: 0,
            hbl_pending: false,
            vbl_pending: false,
            dma_timer: 0,
            ikbd_scan: 0,
            floppy_side: 0,
            framebuffer: vec![0; COLOUR_WIDTH * COLOUR_HEIGHT],
            frame_mono: false,
            audio_error: 0,
            audio_pending: 0,
            printer_joysticks: None,
            chips_behind: 0,
            chips_from: 0,
            video_behind: 0,
            chips_reached: false,
        };
        machine.drive_gpip();
        machine.reset_cpu();
        Ok(machine)
    }

    fn reset_cpu(&mut self) {
        let long = |rom: &[u8], at: usize| {
            u32::from_be_bytes([rom[at], rom[at + 1], rom[at + 2], rom[at + 3]])
        };
        let ssp = long(&self.rom, 0);
        let pc = long(&self.rom, 4);
        self.cpu.reset_to(ssp, pc);
    }

    /// Press the reset button: the CPU restarts and the reset line clears
    /// the MFP, the sound chip and the floppy controller.
    pub fn reset(&mut self) {
        self.reset_peripherals();
        self.reset_cpu();
    }

    fn reset_peripherals(&mut self) {
        self.mfp.reset();
        self.psg = Ay3_8910::new(self.psg_hz(), AUDIO_SAMPLE_RATE, AUDIO_BUFFER);
        self.psg.set_variant(Variant::Ym2149);
        self.audio_error = 0;
        self.audio_pending = 0;
        let disks: Vec<Option<Disk>> = (0..2).map(|d| self.fdc.eject_disk(d)).collect();
        self.fdc = new_fdc(self.standard);
        self.fdc.set_disk_position(self.cycle);
        for (drive, disk) in disks.into_iter().enumerate() {
            if let Some(disk) = disk {
                self.fdc.insert_disk(drive, disk);
            }
        }
        self.dma = Dma::default();
        self.drive_psg_ports();
        self.drive_gpip();
    }

    /// Re-apply what a snapshot does not carry: TOS, the sound chip's variant
    /// and the floppy controller's motor and head times and disk position. Call
    /// after deserialising.
    ///
    /// # Errors
    ///
    /// [`RomError`] for a TOS image of the wrong size.
    pub fn finish_restore(&mut self, tos: Vec<u8>) -> Result<(), RomError> {
        self.rom_base = rom_base(tos.len())?;
        self.rom = tos;
        self.psg.set_variant(Variant::Ym2149);
        set_fdc_timing(&mut self.fdc, self.standard);
        self.fdc.set_disk_position(self.cycle);
        Ok(())
    }

    // ---- Configuration and media ----

    #[must_use]
    pub fn model(&self) -> Model {
        self.model
    }

    #[must_use]
    pub fn standard(&self) -> VideoStandard {
        self.standard
    }

    #[must_use]
    pub fn monitor(&self) -> Monitor {
        self.monitor
    }

    /// The CPU clock: a quarter of the master clock.
    #[must_use]
    pub fn cpu_hz(&self) -> u64 {
        master_hz(self.standard) / 4
    }

    /// The YM2149's clock: a sixteenth of the master clock, about 2 MHz.
    fn psg_hz(&self) -> u32 {
        (self.cpu_hz() / 4) as u32
    }

    /// The master clock.
    #[must_use]
    pub fn master_hz(&self) -> u64 {
        master_hz(self.standard)
    }

    /// Put `disk` in drive `drive` (0 = A, 1 = B).
    pub fn insert_disk(&mut self, drive: usize, disk: Disk) {
        self.fdc.insert_disk(drive, disk);
    }

    /// Take the disk out of `drive`.
    pub fn eject_disk(&mut self, drive: usize) -> Option<Disk> {
        self.fdc.eject_disk(drive)
    }

    /// The disk in `drive`, for writing back.
    #[must_use]
    pub fn disk(&self, drive: usize) -> Option<&Disk> {
        self.fdc.disk(drive)
    }

    // ---- Running ----

    /// CPU cycles since power-on.
    #[must_use]
    pub fn cycles(&self) -> u64 {
        self.cycle
    }

    /// Run until the GLUE finishes a frame. Returns the CPU cycles it took.
    pub fn run_frame(&mut self) -> u64 {
        let start = self.glue.frames();
        let start_cycle = self.cycle;
        while self.glue.frames() == start {
            let quiet = self.quiet_cycles();
            if quiet < SHORTEST_RUN {
                self.tick();
            } else {
                self.run_cpu(quiet);
            }
        }
        self.cycle - start_cycle
    }

    /// How many cycles can pass before one could change the CPU's interrupt
    /// level or move a byte by DMA, if the CPU reaches no chip.
    fn quiet_cycles(&self) -> u32 {
        if self.ikbd.has_output() && !self.acia_keyboard.receiving() {
            return 0;
        }
        let mut quiet = self
            .glue
            .quiet_cycles(self.mfp.timer_b_uses_input())
            .min(self.fdc.quiet_cycles())
            .min(self.ikbd.quiet_cycles())
            .min(IKBD_SCAN_CYCLES - 1 - self.ikbd_scan);
        if self.fdc.drq() && self.dma.floppy() {
            quiet = quiet.min(u32::from(DMA_BYTE_CYCLES - 1 - self.dma_timer));
        }
        let serial = self
            .acia_keyboard
            .quiet_ticks()
            .min(self.acia_midi.quiet_ticks());
        if serial != u32::MAX {
            let to_tick = self.cycle.wrapping_neg() as u32 % SERIAL_CYCLES;
            quiet = quiet.min(to_tick + serial * SERIAL_CYCLES);
        }
        let mfp = self.mfp.quiet_clocks();
        if mfp != u32::MAX {
            let cycles = ((u64::from(mfp) + 1) * self.cpu_hz() - 1 - self.mfp_phase) / MFP_HZ;
            quiet = quiet.min(cycles as u32);
        }
        quiet
    }

    /// Run the CPU alone for up to `quiet` cycles, then bring the other chips up
    /// to it. `quiet` is no more than [`Self::quiet_cycles`], so nothing they
    /// would have done could have reached the CPU by itself; [`Self::io_read`]
    /// and the rest catch them up first when the CPU reaches for them.
    fn run_cpu(&mut self, quiet: u32) {
        // The last cycle may have changed a line since these were driven.
        self.drive_gpip();
        self.cpu.ipl = self.interrupt_level();
        self.chips_reached = false;
        self.chips_from = self.cycle;
        while self.chips_behind < quiet {
            self.chips_behind += 1;
            self.video_behind += 1;
            self.service_bus();
            self.cpu.tick();
            self.cycle += 1;
            if self.cpu.reset_out {
                self.catch_up();
                self.cpu.reset_out = false;
                self.cycle -= 1;
                self.reset_peripherals();
                self.cycle += 1;
                return;
            }
            if self.chips_reached {
                break;
            }
        }
        self.catch_up();
    }

    /// Bring every chip up to the CPU.
    fn catch_up(&mut self) {
        self.catch_up_video();
        let cycles = std::mem::take(&mut self.chips_behind);
        if cycles == 0 {
            return;
        }
        self.mfp
            .set_timer_input(TimerId::B, self.glue.timer_b_input());
        self.mfp_phase += u64::from(cycles) * MFP_HZ;
        let cpu_hz = self.cpu_hz();
        self.mfp.run((self.mfp_phase / cpu_hz) as u32);
        self.mfp_phase %= cpu_hz;

        let ticks = |since: u64, every: u64| {
            ((since + u64::from(cycles)).div_ceil(every) - since.div_ceil(every)) as u32
        };
        // The CPU counts its cycle at the end of it.
        let since = self.chips_from;
        let serial = ticks(since, u64::from(SERIAL_CYCLES));
        let psg = ticks(since, 4);
        self.chips_from += u64::from(cycles);
        self.acia_keyboard.run(serial);
        self.acia_midi.run(serial);
        for _ in 0..psg {
            self.psg.tick();
        }
        self.audio_error += u64::from(psg) * u64::from(AUDIO_SAMPLE_RATE);
        let psg_hz = u64::from(self.psg_hz());
        self.audio_pending += (self.audio_error / psg_hz) as usize;
        self.audio_error %= psg_hz;

        self.ikbd.run(cycles);
        self.ikbd_scan += cycles;
        self.fdc.run(cycles);
        self.dma_timer = ((u32::from(self.dma_timer) + cycles) % u32::from(DMA_BYTE_CYCLES)) as u16;
    }

    /// Bring the GLUE, the Shifter and the picture up to the CPU.
    fn catch_up_video(&mut self) {
        let mut left = std::mem::take(&mut self.video_behind);
        while left > 0 {
            let steady = self.glue.steady_cycles().min(left);
            if steady == 0 {
                self.tick_video();
                left -= 1;
            } else {
                self.run_video(steady);
                left -= steady;
            }
        }
    }

    /// `cycles` of the GLUE, the Shifter and the picture, no more than
    /// [`GlueMmu::steady_cycles`].
    fn run_video(&mut self, cycles: u32) {
        let (line, start) = self.glue.position();
        let end = start + cycles as u16;
        let display_enable = self.glue.display_enable();
        let mut address = self.glue.video_counter();
        self.glue.run_steady(cycles);
        self.glue.take_fetch();
        let window = self.window(line);
        let per_cycle = self.shifter.resolution().pixels_per_cycle();
        let mut pixels = [0; 64];
        let mut cycle = start;
        while cycle < end {
            if !display_enable && !self.shifter.shifting() {
                self.shifter.run(false, &mut pixels[..per_cycle]);
                let colour = self.shifter.border_colour();
                self.fill(&window, cycle..end, colour, per_cycle);
                return;
            }
            // A word comes in every fourth cycle.
            let mut next = end.min(cycle + 16);
            if display_enable {
                if cycle.is_multiple_of(4) {
                    let word = self.ram_word(address);
                    self.shifter.load(word);
                    address = (address + 2) & 0x3F_FFFE;
                }
                next = end.min((cycle | 3) + 1);
            }
            let pixels = &mut pixels[..usize::from(next - cycle) * per_cycle];
            self.shifter.run(display_enable, pixels);
            if let Some(window) = &window {
                for (cycle, pixels) in (cycle..next).zip(pixels.chunks_exact(per_cycle)) {
                    window.put(&mut self.framebuffer, cycle, pixels);
                }
            }
            cycle = next;
        }
    }

    /// Show one colour for the cycles in `cycles`.
    fn fill(
        &mut self,
        window: &Option<Window>,
        cycles: std::ops::Range<u16>,
        colour: u32,
        per_cycle: usize,
    ) {
        let Some(window) = window else {
            return;
        };
        if window.mono && per_cycle != 4 {
            return;
        }
        let shown = window.first_cycle.max(cycles.start)..window.end_cycle().min(cycles.end);
        if !shown.is_empty() {
            let width = window.pixels_per_cycle();
            let at = |cycle: u16| window.row + usize::from(cycle - window.first_cycle) * width;
            self.framebuffer[at(shown.start)..at(shown.end)].fill(colour);
        }
    }

    /// One cycle of the GLUE, the Shifter and the picture.
    fn tick_video(&mut self) {
        let (line, line_cycle) = self.glue.position();
        if line == 0 && line_cycle == 0 {
            self.start_frame();
        }
        self.glue.tick();
        if let Some(address) = self.glue.take_fetch() {
            let word = self.ram_word(address);
            self.shifter.load(word);
        }
        let pixels = self.shifter.tick(self.glue.display_enable());
        if let Some(window) = self.window(line) {
            window.put(&mut self.framebuffer, line_cycle, pixels.as_slice());
        }
    }

    /// One CPU cycle.
    pub fn tick(&mut self) {
        self.tick_video();
        if self.glue.take_hbl() {
            self.hbl_pending = true;
        }
        if self.glue.take_vbl() {
            self.vbl_pending = true;
        }
        self.mfp
            .set_timer_input(TimerId::B, self.glue.timer_b_input());

        // The MFP's own crystal.
        self.mfp_phase += MFP_HZ;
        let cpu_hz = self.cpu_hz();
        while self.mfp_phase >= cpu_hz {
            self.mfp_phase -= cpu_hz;
            self.mfp.tick();
        }

        if self.cycle.is_multiple_of(u64::from(SERIAL_CYCLES)) {
            self.tick_serial();
        }
        if self.cycle & 0x03 == 0 {
            self.psg.tick();
            self.audio_error += u64::from(AUDIO_SAMPLE_RATE);
            let psg_hz = u64::from(self.psg_hz());
            if self.audio_error >= psg_hz {
                self.audio_error -= psg_hz;
                self.audio_pending += 1;
            }
        }
        self.tick_ikbd();
        self.fdc.tick();
        self.tick_dma();
        self.drive_gpip();

        self.cpu.ipl = self.interrupt_level();
        self.service_bus();
        self.cpu.tick();
        if self.cpu.reset_out {
            self.cpu.reset_out = false;
            self.reset_peripherals();
        }
        self.cycle += 1;
    }

    fn interrupt_level(&self) -> u8 {
        if self.mfp.irq() {
            6
        } else if self.vbl_pending {
            4
        } else if self.hbl_pending {
            2
        } else {
            0
        }
    }

    fn tick_serial(&mut self) {
        self.acia_keyboard.tick();
        self.acia_midi.tick();
        for byte in self.acia_keyboard.take_transmitted() {
            self.ikbd.receive(byte);
        }
        // MIDI out goes nowhere; MIDI in has nothing plugged in.
        self.acia_midi.take_transmitted();
    }

    fn tick_ikbd(&mut self) {
        self.ikbd.tick();
        self.ikbd_scan += 1;
        if self.ikbd_scan >= IKBD_SCAN_CYCLES {
            self.ikbd_scan = 0;
            self.ikbd.scan();
        }
        // The IKBD sends at the line rate: one byte whenever the ACIA has
        // finished taking the last.
        if !self.acia_keyboard.receiving()
            && let Some(byte) = self.ikbd.next_output()
        {
            self.acia_keyboard.receive(byte);
        }
    }

    fn tick_dma(&mut self) {
        self.dma_timer += 1;
        if self.dma_timer < DMA_BYTE_CYCLES {
            return;
        }
        self.dma_timer = 0;
        if !self.fdc.drq() || !self.dma.floppy() {
            return;
        }
        if self.dma.writing() {
            if self.dma.needs_fill() {
                let address = self.glue.dma_address();
                let burst: Vec<u8> = (0..dma::FIFO_SIZE as u32)
                    .map(|i| self.ram_byte(address + i))
                    .collect();
                self.dma.fill(&burst);
                self.glue.advance_dma(dma::FIFO_SIZE as u32);
            }
            if let Some(byte) = self.dma.pull() {
                self.fdc.write(3, byte);
            }
        } else {
            let byte = self.fdc.read(3);
            if let Some(burst) = self.dma.push(byte) {
                let address = self.glue.dma_address();
                for (i, byte) in burst.into_iter().enumerate() {
                    self.write_ram_byte(address + i as u32, byte);
                }
                self.glue.advance_dma(dma::FIFO_SIZE as u32);
            }
        }
    }

    /// Drive the MFP's GPIP inputs from the lines wired to them.
    fn drive_gpip(&mut self) {
        let acia_irq = self.acia_keyboard.irq() || self.acia_midi.irq();
        let mut gpip = 0xFF;
        if acia_irq {
            gpip &= !0x10;
        }
        if self.fdc.intrq() {
            gpip &= !0x20;
        }
        if self.monitor == Monitor::Mono {
            gpip &= !0x80;
        }
        if self.printer_joystick(1).0 & Stick::FIRE != 0 {
            gpip &= !0x01;
        }
        self.mfp.set_gpip_inputs(gpip);
    }

    /// Drive the YM2149's port inputs from the printer port. Nothing else is
    /// wired to them.
    fn drive_psg_ports(&mut self) {
        let [Stick(third), Stick(fourth)] = [self.printer_joystick(0), self.printer_joystick(1)];
        self.psg
            .set_port_b_input(!(third & 0x0F | (fourth & 0x0F) << 4));
        let strobe = if third & Stick::FIRE != 0 {
            !0x20
        } else {
            0xFF
        };
        self.psg.set_port_a_input_mask(strobe);
    }

    fn printer_joystick(&self, index: usize) -> Stick {
        self.printer_joysticks
            .map_or(Stick::default(), |sticks| sticks[index])
    }

    // ---- Video output ----

    fn start_frame(&mut self) {
        let mono =
            self.glue.frequency() == Frequency::Hz71 || (self.shifter.read_resolution() == 2);
        if mono != self.frame_mono {
            self.frame_mono = mono;
            let size = if mono {
                MONO_WIDTH * MONO_HEIGHT
            } else {
                COLOUR_WIDTH * COLOUR_HEIGHT
            };
            self.framebuffer = vec![0; size];
        }
    }

    /// Where `line` lands in the framebuffer, or `None` if it does not show.
    fn window(&self, line: u16) -> Option<Window> {
        let mono = self.frame_mono;
        // Neither monitor can show the other's timing.
        if mono != (self.glue.frequency() == Frequency::Hz71) {
            return None;
        }
        // The monitor follows the sync pulses, which keep their place from line
        // to line, so the frame's own window fixes where the picture sits.
        let (de_start, _, first_line, _) = self.glue.frame_frequency().display_window();
        let (first_line, first_cycle, width, height) = if mono {
            // One word is a whole group in high resolution: no delay.
            (first_line, de_start, MONO_WIDTH, MONO_HEIGHT)
        } else {
            (
                first_line - BORDER_LINES,
                de_start + SHIFTER_DELAY - BORDER_CYCLES,
                COLOUR_WIDTH,
                COLOUR_HEIGHT,
            )
        };
        let y = usize::from(line.checked_sub(first_line)?);
        (y < height).then_some(Window {
            row: y * width,
            first_cycle,
            mono,
        })
    }

    /// The picture, `0x00RRGGBB`, [`AtariSt::frame_width`] pixels a row.
    #[must_use]
    pub fn framebuffer(&self) -> &[u32] {
        &self.framebuffer
    }

    #[must_use]
    pub fn frame_width(&self) -> usize {
        if self.frame_mono {
            MONO_WIDTH
        } else {
            COLOUR_WIDTH
        }
    }

    #[must_use]
    pub fn frame_height(&self) -> usize {
        if self.frame_mono {
            MONO_HEIGHT
        } else {
            COLOUR_HEIGHT
        }
    }

    /// Where the screen's top-left pixel is in the framebuffer: inside the
    /// border on a colour monitor, eight cycles further left in medium
    /// resolution (see `SHIFTER_DELAY`), and at the corner on the
    /// monochrome one.
    #[must_use]
    pub fn display_origin(&self) -> (usize, usize) {
        if self.frame_mono {
            return (0, 0);
        }
        let cycles = if self.shifter.read_resolution() == 1 {
            BORDER_CYCLES - MEDIUM_LEAD_CYCLES
        } else {
            BORDER_CYCLES
        };
        (usize::from(cycles) * 2, usize::from(BORDER_LINES))
    }

    // ---- Audio ----

    /// The sound since the last call: mono samples at
    /// [`AUDIO_SAMPLE_RATE`], `0.0`–`1.0`.
    pub fn take_audio(&mut self) -> Vec<f32> {
        let mut out = vec![0.0; self.audio_pending.min(AUDIO_BUFFER)];
        self.audio_pending = 0;
        self.psg.end_frame(&mut out);
        out
    }

    // ---- Input ----

    /// A key went down or up; `scancode` is the ST's.
    pub fn key(&mut self, scancode: u8, pressed: bool) {
        self.ikbd.key(scancode, pressed);
    }

    /// The mouse moved by `dx`, `dy`.
    pub fn mouse_move(&mut self, dx: i32, dy: i32) {
        self.ikbd.mouse_move(dx, dy);
    }

    /// The mouse buttons.
    pub fn mouse_buttons(&mut self, left: bool, right: bool) {
        self.ikbd.mouse_buttons(left, right);
    }

    /// One mouse button went down or up.
    pub fn mouse_button(&mut self, left: bool, pressed: bool) {
        self.ikbd.mouse_button(left, pressed);
    }

    /// Joystick `port`'s state. Port 1 is the joystick port and port 0 the
    /// mouse port. Ports 2 and 3 are joysticks 3 and 4 on the printer port
    /// adapter, and do nothing when it is not fitted.
    pub fn joystick(&mut self, port: usize, stick: Stick) {
        let Some(index) = port.checked_sub(2) else {
            self.ikbd.joystick(port, stick);
            return;
        };
        if let Some(slot) = self
            .printer_joysticks
            .as_mut()
            .and_then(|sticks| sticks.get_mut(index))
        {
            *slot = stick;
            self.drive_psg_ports();
            self.drive_gpip();
        }
    }

    /// The state [`Self::joystick`] last set for `port`.
    #[must_use]
    pub fn stick(&self, port: usize) -> Stick {
        match port {
            2 | 3 => self.printer_joystick(port - 2),
            _ => self.ikbd.stick(port),
        }
    }

    /// Joysticks 3 and 4, or `None` with no adapter in the printer port.
    #[must_use]
    pub fn printer_joysticks(&self) -> Option<[Stick; 2]> {
        self.printer_joysticks
    }

    /// Fit the four-player adapter with its joysticks in this state, or remove
    /// it.
    pub fn set_printer_joysticks(&mut self, sticks: Option<[Stick; 2]>) {
        self.printer_joysticks = sticks;
        self.drive_psg_ports();
        self.drive_gpip();
    }

    // ---- The 68000's bus ----

    fn service_bus(&mut self) {
        // No device answers sooner than this.
        if !matches!(self.cpu.state, State::BusCycle { cycle_count, .. } if cycle_count >= 3) {
            self.cpu.bus_status = BusStatus::Wait;
            return;
        }
        let State::BusCycle {
            addr,
            fc,
            is_read,
            is_word,
            data,
            cycle_count,
            ..
        } = self.cpu.state.clone()
        else {
            self.cpu.bus_status = BusStatus::Wait;
            return;
        };
        // The GLUE's own registers do not wait for the MMU's turn.
        let glue_write = !is_read && matches!(addr & 0x00FF_FFFE, 0xFF_820A | 0xFF_8260);
        let is_mfp =
            matches!(addr & 0x00FF_FFFF, 0xFF_FA00..=0xFF_FA3F) && fc != FunctionCode::InterruptAck;
        // Nor does the sound chip, which takes a cycle longer to answer.
        let is_psg =
            matches!(addr & 0x00FF_FFFF, 0xFF_8800..=0xFF_88FF) && fc != FunctionCode::InterruptAck;
        let least = if is_mfp {
            3 + MFP_WAIT_CYCLES
        } else if is_psg {
            3 + PSG_WAIT_CYCLES
        } else {
            3
        };
        if fc == FunctionCode::InterruptAck && interrupt_acknowledge_level(addr) != 6 {
            // An autovector waits for the E clock and nothing else.
            self.cpu.bus_status =
                if cycle_count >= AUTOVECTOR_LEAST && self.cycle.is_multiple_of(E_CLOCK_CYCLES) {
                    self.acknowledge(interrupt_acknowledge_level(addr))
                } else {
                    BusStatus::Wait
                };
            return;
        }
        if cycle_count < least || (self.cycle & BUS_PHASE != BUS_PHASE && !glue_write && !is_psg) {
            self.cpu.bus_status = BusStatus::Wait;
            return;
        }
        if fc == FunctionCode::InterruptAck {
            self.cpu.bus_status = self.acknowledge(interrupt_acknowledge_level(addr));
            return;
        }
        let supervisor = matches!(
            fc,
            FunctionCode::SupervisorData | FunctionCode::SupervisorProgram
        );
        let address = addr & 0x00FF_FFFF;
        let result = if is_read {
            self.read(address, is_word, supervisor)
                .map(BusStatus::Ready)
        } else {
            self.write(address, is_word, data.unwrap_or(0), supervisor)
                .map(|()| BusStatus::Ready(0))
        };
        self.cpu.bus_status = result.unwrap_or(BusStatus::Error);
    }

    fn acknowledge(&mut self, level: u8) -> BusStatus {
        self.reach_chips();
        match level {
            6 => self.mfp.acknowledge().map_or(BusStatus::Error, |vector| {
                BusStatus::Ready(u16::from(vector))
            }),
            4 => {
                self.vbl_pending = false;
                BusStatus::Ready(24 + 4)
            }
            2 => {
                self.hbl_pending = false;
                BusStatus::Ready(24 + 2)
            }
            _ => BusStatus::Error,
        }
    }

    /// A CPU read. `None` is a bus error.
    fn read(&mut self, address: u32, is_word: bool, supervisor: bool) -> Option<u16> {
        let even = address & !1;
        let word = match address {
            0x00_0000..=0x00_0007 if supervisor => self.rom_word(even)?,
            0x00_0000..=0x3F_FFFF => {
                if address < 0x800 && !supervisor {
                    return None;
                }
                self.ram_word(even)
            }
            0xFA_0000..=0xFB_FFFF => 0xFFFF,
            0xE0_0000..=0xEF_FFFF | 0xFC_0000..=0xFE_FFFF => self.rom_word(even)?,
            0xFF_8000..=0xFF_FFFF => {
                if !supervisor {
                    return None;
                }
                self.io_read(address, is_word)?
            }
            _ => return None,
        };
        Some(if is_word {
            word
        } else if address & 1 == 0 {
            word >> 8
        } else {
            word & 0xFF
        })
    }

    /// A CPU write. `None` is a bus error.
    fn write(&mut self, address: u32, is_word: bool, value: u16, supervisor: bool) -> Option<()> {
        match address {
            0x00_0000..=0x3F_FFFF => {
                if address < 0x800 && !supervisor {
                    return None;
                }
                if is_word {
                    self.write_ram_byte(address & !1, (value >> 8) as u8);
                    self.write_ram_byte(address | 1, value as u8);
                } else {
                    self.write_ram_byte(address, value as u8);
                }
                Some(())
            }
            // An empty cartridge port ignores writes.
            0xFA_0000..=0xFB_FFFF => Some(()),
            0xFF_8000..=0xFF_FFFF => {
                if !supervisor {
                    return None;
                }
                self.io_write(address, is_word, value)
            }
            _ => None,
        }
    }

    fn rom_word(&self, address: u32) -> Option<u16> {
        let offset = if address < 8 {
            address
        } else {
            address.checked_sub(self.rom_base)?
        } as usize;
        let hi = *self.rom.get(offset)?;
        let lo = *self.rom.get(offset + 1)?;
        Some(u16::from(hi) << 8 | u16::from(lo))
    }

    fn ram_byte(&self, address: u32) -> u8 {
        self.glue
            .translate(address)
            .and_then(|offset| self.ram.get(offset).copied())
            .unwrap_or(0xFF)
    }

    fn ram_word(&self, address: u32) -> u16 {
        // The low byte of a word is beside the high one, wherever the MMU puts it.
        self.glue
            .translate(address & !1)
            .and_then(|offset| self.ram.get(offset..offset + 2))
            .map_or(0xFFFF, |bytes| u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn write_ram_byte(&mut self, address: u32, value: u8) {
        if self.video_behind > 0 && self.glue.may_fetch(address, self.video_behind) {
            self.catch_up_video();
        }
        if let Some(offset) = self.glue.translate(address)
            && let Some(byte) = self.ram.get_mut(offset)
        {
            *byte = value;
        }
    }

    // ---- I/O ----

    /// The CPU is about to reach a chip: bring them all up to it.
    fn reach_chips(&mut self) {
        self.catch_up();
        self.chips_reached = true;
    }

    /// Read the I/O at `address`, as a word whose byte lanes follow the
    /// address. `None` is a bus error.
    fn io_read(&mut self, address: u32, is_word: bool) -> Option<u16> {
        self.reach_chips();
        let even = address & !1;
        let offset = (even & 0x7FFF) as u16;
        match even {
            0xFF_8240..=0xFF_825F => {
                return Some(
                    self.shifter
                        .read_palette(((address - 0xFF_8240) / 2) as usize),
                );
            }
            0xFF_8604 => {
                let value = match self.dma.target() {
                    dma::Target::SectorCount => self.dma.recent(),
                    dma::Target::Floppy(register) => {
                        let value = u16::from(self.fdc.read(register)) | 0xFF00;
                        self.dma.note(value);
                        value
                    }
                    dma::Target::HardDisk => 0xFFFF,
                };
                return Some(value);
            }
            0xFF_8606 => return Some(self.dma.status(self.fdc.drq())),
            0xFF_8800..=0xFF_88FF => {
                // Register select reads the selected register; data does too.
                let value = if address & 2 == 0 {
                    self.psg.read_data()
                } else {
                    0xFF
                };
                return Some(u16::from(value) << 8 | 0xFF);
            }
            0xFF_FA00..=0xFF_FA3F => {
                // The MFP sits on the low byte lane; its even bytes are
                // undecoded and fault.
                if !is_word && address & 1 == 0 {
                    return None;
                }
                let register = ((address & 0x3F) >> 1) as u8;
                let value = if register <= 23 {
                    self.mfp.read(register)
                } else {
                    0xFF
                };
                return Some(0xFF00 | u16::from(value));
            }
            0xFF_FC00..=0xFF_FC1F => {
                let value = match address & 0x1E {
                    0x00 => self.acia_keyboard.read(false),
                    0x02 => self.acia_keyboard.read(true),
                    0x04 => self.acia_midi.read(false),
                    0x06 => self.acia_midi.read(true),
                    _ => 0xFF,
                };
                // The ACIAs answer on the high byte lane.
                return Some(u16::from(value) << 8 | 0xFF);
            }
            0xFF_FC20..=0xFF_FC3F => return Some(0xFFFF), // no clock; see `io_write`
            _ => {}
        }
        // The GLUE/MMU's byte registers and the void ones around them. A
        // byte access touches only its own lane.
        let hi = if is_word || address & 1 == 0 {
            self.glue_or_void(offset)?
        } else {
            0xFF
        };
        let lo = if is_word || address & 1 == 1 {
            self.glue_or_void(offset | 1)?
        } else {
            0xFF
        };
        Some(u16::from(hi) << 8 | u16::from(lo))
    }

    /// A GLUE/MMU byte register, the Shifter's resolution, or one of the
    /// STF's undecoded-but-harmless bytes.
    fn glue_or_void(&self, offset: u16) -> Option<u8> {
        if let Some(value) = self.glue.read(offset) {
            return Some(value);
        }
        match offset {
            0x260 => Some(self.shifter.read_resolution()),
            // Games set the screen base with one long write to $FF8200, so the
            // even bytes beside it must not fault (Robocop 3, Sabotage).
            0x200 | 0x202 => Some(0xFF),
            0x261 | 0x20B | 0x20D | 0x20F | 0x60F | 0x262..=0x27F => Some(0xFF),
            _ => None,
        }
    }

    /// Write the I/O at `address`. `None` is a bus error.
    fn io_write(&mut self, address: u32, is_word: bool, value: u16) -> Option<()> {
        self.reach_chips();
        let even = address & !1;
        let offset = (even & 0x7FFF) as u16;
        // A byte write carries its byte in the low eight bits whichever
        // lane it is for; a word carries both.
        let byte_hi = (value >> 8) as u8;
        let byte_lo = value as u8;
        let byte = if is_word { byte_hi } else { byte_lo };
        match even {
            0xFF_8240..=0xFF_825F => {
                let index = ((even - 0xFF_8240) / 2) as usize;
                if is_word {
                    self.shifter.write_palette(index, value);
                } else {
                    self.shifter
                        .write_palette_byte(index, address & 1 == 0, byte_lo);
                }
                return Some(());
            }
            0xFF_8604 => {
                let word = if is_word { value } else { u16::from(byte_lo) };
                self.dma.note(word);
                match self.dma.target() {
                    dma::Target::SectorCount => self.dma.set_sector_count(word),
                    dma::Target::Floppy(register) => self.fdc.write(register, word as u8),
                    dma::Target::HardDisk => {}
                }
                return Some(());
            }
            0xFF_8606 => {
                let word = if is_word { value } else { u16::from(byte_lo) };
                self.dma.write_mode(word);
                return Some(());
            }
            0xFF_8800..=0xFF_88FF => {
                if address & 2 == 0 {
                    self.psg.select_register(byte & 0x0F);
                } else {
                    self.psg.write_data(byte);
                    if self.psg.selected_register() == 14 {
                        self.floppy_select(byte);
                    }
                }
                return Some(());
            }
            0xFF_FA00..=0xFF_FA3F => {
                if !is_word && address & 1 == 0 {
                    return None;
                }
                let register = ((address & 0x3F) >> 1) as u8;
                if register <= 23 {
                    self.mfp.write(register, byte_lo);
                }
                return Some(());
            }
            0xFF_FC00..=0xFF_FC1F => {
                match address & 0x1E {
                    0x00 => self.acia_keyboard.write(false, byte),
                    0x02 => self.acia_keyboard.write(true, byte),
                    0x04 => self.acia_midi.write(false, byte),
                    0x06 => self.acia_midi.write(true, byte),
                    _ => {}
                }
                return Some(());
            }
            // The Mega ST's clock, which these machines lack. The access still
            // completes: TOS 1.02 looks for the clock by writing a pattern
            // here and reading it back, with no bus-error handler in place
            // ($FC4C0C in the UK ROM).
            0xFF_FC20..=0xFF_FC3F => return Some(()),
            _ => {}
        }
        let lanes: &[(u16, u8)] = if is_word {
            &[(offset, byte_hi), (offset | 1, byte_lo)]
        } else if address & 1 == 0 {
            &[(offset, byte_lo)]
        } else {
            &[(offset | 1, byte_lo)]
        };
        for &(offset, byte) in lanes {
            if offset == 0x260 {
                self.shifter.write_resolution(byte);
                self.glue.set_resolution(byte);
            } else if !self.glue.write(offset, byte) && self.glue_or_void(offset).is_none() {
                return None;
            }
        }
        Some(())
    }

    /// The YM2149's port A: bit 0 the floppy side (inverted), bits 1 and 2
    /// the drive selects (active low).
    fn floppy_select(&mut self, port_a: u8) {
        self.floppy_side = u8::from(port_a & 1 == 0);
        self.fdc.set_side(self.floppy_side);
        if port_a & 0x02 == 0 {
            self.fdc.set_drive(0);
        } else if port_a & 0x04 == 0 {
            self.fdc.set_drive(1);
        }
    }

    // ---- Debugging ----

    /// Read a byte as the CPU would in supervisor mode, without side effects
    /// on I/O (I/O reads `$FF`).
    #[must_use]
    pub fn peek(&self, address: u32) -> u8 {
        let address = address & 0x00FF_FFFF;
        let word = match address {
            0x00_0000..=0x00_0007 => self.rom_word(address & !1),
            0x00_0008..=0x3F_FFFF => return self.ram_byte(address),
            0xE0_0000..=0xEF_FFFF | 0xFC_0000..=0xFE_FFFF => self.rom_word(address & !1),
            _ => None,
        }
        .unwrap_or(0xFFFF);
        if address & 1 == 0 {
            (word >> 8) as u8
        } else {
            word as u8
        }
    }

    /// Write a byte of RAM directly, without bus timing.
    pub fn poke(&mut self, address: u32, value: u8) {
        let address = address & 0x00FF_FFFF;
        if address < 0x40_0000 {
            self.write_ram_byte(address, value);
        }
    }

    /// The RAM, as the chips see it (physical order).
    #[must_use]
    pub fn ram(&self) -> &[u8] {
        &self.ram
    }

    /// The loaded TOS image.
    #[must_use]
    pub fn rom(&self) -> &[u8] {
        &self.rom
    }
}

/// Why a disk image could not be loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageError {
    St(format198x_atari_st_st::StError),
    Msa(format198x_atari_st_msa::MsaError),
}

impl std::fmt::Display for ImageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::St(error) => error.fmt(f),
            Self::Msa(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for ImageError {}

/// A floppy from a `.st` image.
///
/// # Errors
///
/// [`ImageError::St`] when no geometry fits the image.
pub fn disk_from_st(bytes: &[u8]) -> Result<Disk, ImageError> {
    let image = format198x_atari_st_st::parse(bytes).map_err(ImageError::St)?;
    let g = image.geometry;
    Ok(Disk::new(
        image.data,
        g.tracks,
        g.sides,
        g.sectors_per_track,
        format198x_atari_st_st::SECTOR_SIZE,
    ))
}

/// A floppy from a `.msa` archive.
///
/// # Errors
///
/// [`ImageError::Msa`] for a malformed archive.
pub fn disk_from_msa(bytes: &[u8]) -> Result<Disk, ImageError> {
    let image = format198x_atari_st_msa::parse(bytes).map_err(ImageError::Msa)?;
    let tracks = image.tracks();
    Ok(Disk::new(
        image.data,
        tracks,
        image.sides,
        image.sectors_per_track,
        format198x_atari_st_msa::SECTOR_SIZE,
    ))
}

/// A floppy's mounted sectors as an `.msa` archive, using the geometry
/// the controller sees rather than guessing from the bytes.
/// Returns `None` if the mounted disk cannot be represented as `.msa`.
#[must_use]
pub fn msa_from_disk(disk: &Disk) -> Option<Vec<u8>> {
    if disk.sector_size() != format198x_atari_st_msa::SECTOR_SIZE || disk.first_sector_id() != 1 {
        return None;
    }
    let sectors = disk.sectors_per_track();
    let sides = disk.sides();
    let expected = disk
        .tracks()
        .checked_mul(sides)?
        .checked_mul(sectors)?
        .checked_mul(disk.sector_size())?;
    if disk.data().len() != expected {
        return None;
    }
    format198x_atari_st_msa::write(sectors, sides, disk.data()).ok()
}

/// A floppy from an image of either kind: `.msa` by its magic, else `.st`.
///
/// # Errors
///
/// [`ImageError`] when the image cannot be read.
pub fn disk_from_image(bytes: &[u8]) -> Result<Disk, ImageError> {
    if bytes.starts_with(&[0x0E, 0x0F]) {
        disk_from_msa(bytes)
    } else {
        disk_from_st(bytes)
    }
}

fn master_hz(standard: VideoStandard) -> u64 {
    match standard {
        VideoStandard::Pal => PAL_MASTER_HZ,
        VideoStandard::Ntsc => NTSC_MASTER_HZ,
    }
}

fn rom_base(size: usize) -> Result<u32, RomError> {
    match size {
        0x3_0000 => Ok(0xFC_0000),
        0x4_0000 => Ok(0xE0_0000),
        _ => Err(RomError::Size(size)),
    }
}

#[cfg(test)]
mod run_ahead_tests;
#[cfg(test)]
mod tests;

mod board;
pub use board::{StBoard, StCore};
