//! Shared Amstrad-class machine composition.
//!
//! The Amstrad-built +2A, +2B, and +3 share the same chip set, ULA,
//! memory, AY, and timing. This type holds the Z80 + Amstrad 40077 gate
//! array + 4-ROM paged memory + AY-3-8912 + beeper + tape composition.
//! The variant marker `V: AmstradVariant` is a phantom — it changes the
//! type identity (so snapshots can't cross variants) and says whether
//! the FDC is wired, but otherwise contributes no state.
//!
//! The µPD765A FDC lives on the core (gated on `Plus3Marker::HAS_FDC`)
//! because +2A and +2B reuse the same struct shape. The chip knows
//! nothing of the +3: this core decodes its ports, ticks it at the +3's
//! CPU clock, and leaves it untouched on a +2A or +2B, which have no
//! drive connector. Real-hardware-accurately the +2A/+2B/+3 broke the rear edge
//! connector pinout, so a Kempston Interface doesn't physically fit
//! these machines — there is intentionally no `KempstonJoystick`
//! peripheral on this core. See
//! `decisions/spectrum-joystick-architecture.md`.

use emu198x_common_sinclair_zx_spectrum::SpectrumTapePlayer;
use emu198x_common_sinclair_zx_spectrum::io_trace::{IoEvent, IoTrace};
use std::marker::PhantomData;

use emu198x_amstrad_ula_40077::AmstradGateArray;
use emu198x_common_sinclair_zx_spectrum::audio::{BeeperAudio, SpeakerMixer};
use emu198x_common_sinclair_zx_spectrum::driver::SpectrumDriver;
use emu198x_common_sinclair_zx_spectrum::memory::MemoryBus;
use emu198x_common_sinclair_zx_spectrum::peripheral::{MemoryIntercept, Peripheral};
use emu198x_common_sinclair_zx_spectrum::snapshot::{
    Snapshot, apply_128k_bank_pages, apply_ay_registers, apply_z80_registers,
};
use emu198x_common_sinclair_zx_spectrum::tape::{StopRelease, TapeBlock, TapePlayer, TapeSpan};
use emu198x_common_sinclair_zx_spectrum::tape_recorder::TapeRecorder;
use emu198x_common_sinclair_zx_spectrum::timing::{FrameTiming, TIMING_PLUS2A};
use emu198x_common_sinclair_zx_spectrum::timing::{SCREEN_HEIGHT, SCREEN_WIDTH};
use emu198x_common_sinclair_zx_spectrum::ula::Ula;
use emu198x_gi_ay_3_8912::Ay3_8912;
use emu198x_nec_upd765a::Upd765a;
use emu198x_peripheral_romantic_robot_sinclair_zx_spectrum_multiface::{
    Multiface, MultifaceModel, MultifaceRomError,
};
use emu198x_peripheral_sinclair_zx_spectrum_divmmc::{DivMmc, DivMmcEepromError};
use emu198x_zilog_z80::{BusOp, Z80};

use crate::memory::MemoryPlus;
use crate::variant::{AmstradVariant, Plus3Marker};

/// Audio output sample rate (44.1 kHz).
const AUDIO_SAMPLE_RATE: u32 = 44_100;

/// Pre-allocated samples-per-frame buffer for the AY downsampler. The
/// +2A/+3's 50 Hz frame produces ~882 samples at 44.1 kHz.
const AUDIO_SAMPLES_PER_FRAME: usize = 882;

/// Amstrad-class machine state.
///
/// Shared between the +2A, +2B, and +3. The phantom marker `V` gives
/// each variant a distinct type so snapshots can't cross variants and
/// runtime dispatch (e.g. disk slot acceptance) can branch on the
/// marker's associated consts.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct SpectrumAmstradClassCore<V: AmstradVariant> {
    pub z80: Z80,
    /// Host-side capture of `IN`/`OUT` traffic, off unless a debugger
    /// turns it on. Outside the snapshot: a saved state carries the
    /// machine, not what a debugger happened to be collecting.
    #[serde(skip)]
    io_trace: IoTrace,
    pub ula: AmstradGateArray,
    pub memory: MemoryPlus,
    pub framebuffer: Vec<u8>,
    pub keyboard: [u8; 8],
    /// Multiface 3. Unplugged until [`Self::attach_multiface`] supplies
    /// its ROM; while paged in it overlays the bottom 16 KB.
    pub multiface: Multiface,
    /// DivMMC and its SD card. Unplugged until [`Self::attach_divmmc`]
    /// supplies its EEPROM; while paged in it overlays the bottom 16 KB.
    pub divmmc: DivMmc,
    pub tape: TapePlayer,
    /// Holds the tape input for one frame after playback stops, then
    /// releases it to low, as FUSE's `tape_stop_mic_off` does.
    tape_release: StopRelease,
    /// Captures the MIC line during a SAVE for tape write-back (mirrors the 48K
    /// class). `#[serde(default)]` keeps pre-SAVE snapshots loadable.
    #[serde(default)]
    recorder: TapeRecorder,
    pub ay: Ay3_8912,
    pub fdc: Upd765a,
    /// Motor output is independent of the memory paging lock.
    fdc_motor_on: bool,
    pub audio: BeeperAudio,
    pub audio_frame: Vec<f32>,
    /// Per-frame scratch buffer for AY samples, summed into `audio_frame`
    /// at end-of-frame. Transient — populated by `ay.end_frame(...)` and
    /// consumed in the same call, so it doesn't need to survive
    /// serialization.
    #[serde(skip, default = "default_ay_frame")]
    ay_frame: Vec<f32>,

    pub(crate) hc: u32,
    speaker: SpeakerMixer,
    /// Optional CPU memory-write tracer — mirrors the field on the
    /// 48K-class core.
    #[serde(default)]
    write_watch: Option<emu198x_common_sinclair_zx_spectrum::MemoryWriteWatch>,
    /// Optional AY register-write tracer.
    #[serde(default)]
    ay_watch: Option<emu198x_common_sinclair_zx_spectrum::AyWriteWatch>,

    #[serde(skip)]
    _variant: PhantomData<V>,
}

/// The two µPD765A registers the +3 maps into its I/O space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FdcRegister {
    /// Main status register, `$2FFD`. Read-only.
    Status,
    /// Data register, `$3FFD`.
    Data,
}

impl<V: AmstradVariant> SpectrumAmstradClassCore<V> {
    /// Which FDC register `port` reaches, if any. The +3's gate array
    /// decodes `A15=0 A14=0 A13=1`, `A1=0`, with `A12` choosing status or
    /// data, so the check is on a `0xF002` mask and shadow addresses
    /// alias. A +2A or +2B has no drive connector, so nothing is claimed.
    fn fdc_register(port: u16) -> Option<FdcRegister> {
        if !V::HAS_FDC {
            return None;
        }
        match port & 0xF002 {
            0x2000 => Some(FdcRegister::Status),
            0x3000 => Some(FdcRegister::Data),
            _ => None,
        }
    }

    #[must_use]
    pub fn new() -> Self {
        let cpu_hz = (TIMING_PLUS2A.master_hz / u64::from(TIMING_PLUS2A.cpu_divisor)) as u32;
        let ay_hz = cpu_hz / 2;
        // Only the +3 ships the floppy drive. +2A / +2B carry the same
        // FDC instance, but `fdc_claims_port` never routes to it and it is
        // never ticked. The +3 ticks it once per CPU T-state. The +3 only routes the FDC's US0 pin to the drive selector;
        // US1 is electrically a don't-care, so a `0x01` drive mask
        // makes drive bits `00`/`10` both address physical drive 0
        // and `01`/`11` both address drive 1 — matching real hardware
        // and what the +3 BIOS's second-stage loader expects.
        let mut fdc = Upd765a::new(u64::from(cpu_hz));
        if V::HAS_FDC {
            fdc.set_drive_select_mask(0x01);
        }
        Self {
            z80: Z80::new(),
            io_trace: IoTrace::default(),
            ula: AmstradGateArray::new(),
            memory: MemoryPlus::new(),
            framebuffer: vec![0u8; SCREEN_WIDTH * SCREEN_HEIGHT],
            keyboard: [0xFF; 8],
            multiface: Multiface::new(MultifaceModel::Three),
            divmmc: DivMmc::new(),
            tape: TapePlayer::new(),
            tape_release: StopRelease::new(),
            recorder: TapeRecorder::new(),
            ay: {
                let mut ay = Ay3_8912::new(ay_hz, AUDIO_SAMPLE_RATE, AUDIO_SAMPLES_PER_FRAME);
                // Amstrad +2A / +2B / +3 wiring: AY port A bit 6 is the
                // serial CTS line tied low, same as the Sinclair 128K.
                // Reads of register 14 therefore mask with 0xBF.
                ay.set_port_a_input_mask(0xBF);
                ay
            },
            fdc,
            fdc_motor_on: false,
            audio: BeeperAudio::new(AUDIO_SAMPLE_RATE, TIMING_PLUS2A.tstates_per_frame, cpu_hz),
            audio_frame: vec![0.0; AUDIO_SAMPLES_PER_FRAME],
            ay_frame: default_ay_frame(),
            hc: 0,
            speaker: SpeakerMixer::default(),
            write_watch: None,
            ay_watch: None,
            _variant: PhantomData,
        }
    }

    /// Plugs in a DivMMC with its 8 KB EEPROM image, such as esxDOS. Its
    /// SD card slot starts empty; [`Self::divmmc`] holds it.
    ///
    /// # Errors
    ///
    /// Returns an error if the image is not 8 KB.
    pub fn attach_divmmc(&mut self, eeprom: &[u8]) -> Result<(), DivMmcEepromError> {
        self.divmmc.attach(eeprom)
    }

    /// Plugs in a Multiface 3 with its 8 KB ROM image.
    ///
    /// # Errors
    ///
    /// Returns an error if the image is not 8 KB.
    pub fn attach_multiface(&mut self, rom: &[u8]) -> Result<(), MultifaceRomError> {
        self.multiface.attach(MultifaceModel::Three, rom)
    }

    /// Presses the Multiface's red button. Returns whether it pulled
    /// `/NMI`: it does nothing when unplugged or disarmed.
    pub fn press_nmi_button(&mut self) -> bool {
        let pulled = self.multiface.press_button();
        if pulled {
            self.z80.nmi = true;
        }
        pulled
    }

    /// Decodes any captured tape `SAVE` signal into standard-speed blocks.
    #[must_use]
    pub fn recorded_tape_blocks(&self) -> Vec<TapeBlock> {
        self.recorder.decode()
    }

    /// Discards captured `SAVE` signal (e.g. after flushing it to a file).
    pub fn clear_tape_recording(&mut self) {
        self.recorder.clear();
    }

    /// See `SpectrumMachineCore::start_memory_write_watch` on the
    /// 48K-class core.
    pub fn start_memory_write_watch(&mut self, addr: u16, len: u16) {
        self.write_watch = Some(emu198x_common_sinclair_zx_spectrum::MemoryWriteWatch::new(
            addr, len,
        ));
    }

    /// See `SpectrumMachineCore::stop_memory_write_watch`.
    pub fn stop_memory_write_watch(&mut self) {
        self.write_watch = None;
    }

    /// See `SpectrumMachineCore::memory_write_watch_records`.
    #[must_use]
    pub fn memory_write_watch_records(
        &self,
    ) -> Option<&[emu198x_common_sinclair_zx_spectrum::MemoryWriteRecord]> {
        self.write_watch.as_ref().map(|w| w.records())
    }

    /// See `SpectrumMachineCore::clear_memory_write_watch_records`.
    pub fn clear_memory_write_watch_records(&mut self) {
        if let Some(w) = &mut self.write_watch {
            w.clear();
        }
    }

    /// See `SpectrumMachineCore::memory_write_watch_range`.
    #[must_use]
    pub fn memory_write_watch_range(&self) -> Option<(u16, u16)> {
        self.write_watch
            .as_ref()
            .map(|w| (w.lo(), w.hi().wrapping_sub(w.lo())))
    }

    /// Start, or restart, capturing `IN`/`OUT` traffic.
    ///
    /// The Spectrum decodes I/O on single address lines — bit 0 clear is
    /// the ULA, so the keyboard, border, speaker and tape all land on
    /// `$FE` and its even mirrors — which is what makes a port trace
    /// worth having here.
    pub fn start_io_trace(&mut self) {
        self.io_trace.start();
    }

    /// Stop capturing and take the events collected since
    /// [`start_io_trace`](Self::start_io_trace).
    pub fn take_io_trace(&mut self) -> Vec<IoEvent> {
        self.io_trace.take()
    }

    /// Bus-level port read — see `SpectrumMachineCore::port_read` on
    /// the 48K-class core for the rationale.
    pub fn port_read(&mut self, port: u16) -> u8 {
        self.io_read(port)
    }

    /// Bus-level port write — see `SpectrumMachineCore::port_write`.
    pub fn port_write(&mut self, port: u16, value: u8) {
        self.io_write(port, value);
    }

    /// Begin tracing every `OUT ($BFFD), data` write.
    pub fn start_ay_write_watch(&mut self) {
        self.ay_watch = Some(emu198x_common_sinclair_zx_spectrum::AyWriteWatch::new());
    }

    /// Drop the AY watch entirely.
    pub fn stop_ay_write_watch(&mut self) {
        self.ay_watch = None;
    }

    /// Captured AY writes since the last `start_ay_write_watch`.
    #[must_use]
    pub fn ay_write_watch_records(
        &self,
    ) -> Option<&[emu198x_common_sinclair_zx_spectrum::AyWriteRecord]> {
        self.ay_watch.as_ref().map(|w| w.records())
    }

    /// Drop captured records without removing the watch.
    pub fn clear_ay_write_watch_records(&mut self) {
        if let Some(w) = &mut self.ay_watch {
            w.clear();
        }
    }

    /// Stable hardware identifier for this variant.
    #[must_use]
    pub fn model_id(&self) -> &'static str {
        V::MODEL_ID
    }

    /// Returns the current half-cycle counter within the frame.
    #[must_use]
    pub const fn hc_value(&self) -> u32 {
        self.hc
    }

    /// Reattaches `&'static` references that don't survive serde's
    /// `#[serde(skip)]` round-trip, and rehydrates the Z80 walker
    /// sequence from the preserved sequence identity and opcode. Call
    /// once after restoring a postcard snapshot. Without it the Amstrad
    /// gate-array reverts to 48K timing on restore.
    pub fn restore_volatile_refs(&mut self) {
        self.z80.rehydrate_walker_sequence();
        self.ula.reattach_config();
    }
    pub fn load_tape_blocks(&mut self, blocks: Vec<TapeBlock>) {
        self.tape.load_blocks(blocks);
    }
    pub fn load_tape_pulses(&mut self, pulses: Vec<u32>) {
        self.tape.load_pulses(pulses);
    }
    pub fn load_tape_stream(&mut self, stream: Vec<TapeSpan>) {
        self.tape.load_stream(stream);
    }
    pub fn tape_play(&mut self) {
        self.tape.play();
    }
    pub fn tape_stop(&mut self) {
        self.tape.stop();
    }
    /// Rewinds the tape to its start and stops it.
    pub fn tape_rewind(&mut self) {
        self.tape.rewind();
    }
    /// Moves the tape to the previous or next block; returns whether it moved.
    pub fn tape_seek_block(
        &mut self,
        direction: emu198x_common_sinclair_zx_spectrum::BlockSeek,
    ) -> bool {
        self.tape.seek_spectrum_block(direction)
    }

    /// Reset the CPU, paging latches, timing, and audio state. Keeps ROMs,
    /// RAM, and any inserted disk image intact.
    pub fn reset(&mut self) {
        self.z80 = Z80::new();
        self.memory.reset_paging();
        self.multiface.reset();
        self.divmmc.reset();
        self.fdc.reset();
        self.set_fdc_motor(false);
        self.update_fdc_inputs();
        self.hc = 0;
        self.speaker = SpeakerMixer::default();
    }

    /// Apply a parsed `.z80` snapshot. The +2A/+3 uses both `$7FFD`
    /// and `$1FFD` so the snapshot paging state is restored in two
    /// writes after the per-page RAM copy.
    pub fn apply_snapshot(&mut self, snap: &Snapshot) {
        apply_z80_registers(&mut self.z80, snap);
        self.ula.write_fe(snap.border);
        apply_128k_bank_pages(snap, &mut self.memory);
        self.memory.write_7ffd(snap.port_7ffd);
        self.memory.write_1ffd(snap.port_1ffd);
        self.set_fdc_motor(snap.port_1ffd & 8 != 0);
        self.update_fdc_inputs();
        apply_ay_registers(snap, &mut self.ay);
    }

    /// Run exactly one PAL frame.
    pub fn run_frame(&mut self) {
        <Self as SpectrumDriver>::run_frame(self);
    }
    pub fn advance_halfcycles(&mut self, halfcycles: u32) {
        <Self as SpectrumDriver>::advance_halfcycles(self, halfcycles);
    }
    pub fn advance_tstates(&mut self, tstates: u32) {
        <Self as SpectrumDriver>::advance_tstates(self, tstates);
    }

    fn handle_bus(&mut self) {
        // `bus_request` collapses the Z80's level-driven strobes into
        // one event per M-cycle. The previous polling form fired
        // `io_read` three times per `IN` instruction (T2Rise, T2Fall,
        // T3Rise — every half-cycle that iorq+rd were both high),
        // which silently advanced the µPD765A's result FIFO past
        // multi-byte status replies and stuck the +3 disk Loader.
        match self.z80.bus_request() {
            Some(BusOp::MemRead) => {
                let addr = self.z80.addr;
                if self.z80.m1 {
                    // Paging in at $0066 releases the Multiface's /NMI.
                    let held = self.multiface.nmi_asserted();
                    self.multiface.on_m1(addr);
                    if held && !self.multiface.nmi_asserted() {
                        self.z80.nmi = false;
                    }
                    self.divmmc.on_m1(addr);
                }
                self.z80.data_in = match self
                    .multiface
                    .read_memory(addr)
                    .or_else(|| self.divmmc.read_memory(addr))
                {
                    Some(value) => value,
                    None => self.memory.read(addr),
                };
                if self.z80.m1 {
                    self.divmmc.after_m1(addr);
                }
            }
            Some(BusOp::MemWrite) => {
                if let Some(w) = &mut self.write_watch {
                    w.maybe_record(self.z80.regs.pc, self.z80.addr, self.z80.data);
                }
                if !self.multiface.write_memory(self.z80.addr, self.z80.data)
                    && !self.divmmc.write_memory(self.z80.addr, self.z80.data)
                {
                    self.memory.write(self.z80.addr, self.z80.data);
                }
            }
            Some(BusOp::IoRead) => {
                self.z80.data_in = self.io_read(self.z80.addr);
            }
            Some(BusOp::IoWrite) => {
                self.io_write(self.z80.addr, self.z80.data);
            }
            Some(BusOp::IntAck) => {
                self.z80.data_in = 0xFF;
            }
            None => {}
        }
    }

    fn set_fdc_motor(&mut self, running: bool) {
        self.fdc_motor_on = running;
        if V::HAS_FDC {
            for drive in 0..2 {
                self.fdc.set_read_id_motor(drive, running);
            }
        }
    }

    /// Start the two modeled spindles at index on native snapshots that
    /// predate clocked Read ID. The serialized motor latch supplies the level.
    pub fn restore_legacy_fdc_motor(&mut self) {
        self.set_fdc_motor(self.fdc_motor_on);
    }

    /// Supply the sector-model drive levels independently of FDC media parsing.
    /// Motor spin-up mechanics are not modelled here; both drives share bit3.
    fn update_fdc_inputs(&mut self) {
        if V::HAS_FDC {
            let motor = self.fdc_motor_on;
            for unit in 0..4 {
                self.fdc
                    .set_ready(unit, motor && self.fdc.has_disk(unit & 1));
                // +3 service manual circuit p19: pin34 is inverted /WR PROT
                // in both RW and SEEK modes. NEC Mar1979 app note fig11
                // samples WP then TS; zxsp FdcPlus3::is_2sided agrees.
                // This preserves the current sector-model WP level; empty
                // physical-drive sensor levels remain unqualified.
                let protected = self.fdc.is_write_protected(unit & 1);
                self.fdc.set_two_side(unit, protected);
                self.fdc.set_write_protect(unit, protected);
                // Internal A is a mechanism even without inserted media.
                // An image in B represents an attached external mechanism;
                // an attached but empty B is not yet a configurable state.
                let mechanism = unit & 1 == 0 || self.fdc.has_disk(unit & 1);
                let track_zero = mechanism && self.fdc.head_at_track_zero(unit & 1);
                self.fdc.set_track_zero(unit, track_zero);
                // Service manual p19 gates FLT/T0: RW mode supplies no Fault;
                // SEEK mode supplies inverted /TRACK0. zxsp agrees.
                self.fdc.set_fault(unit, false);
            }
        }
    }

    pub(crate) fn io_read(&mut self, port: u16) -> u8 {
        let value = self.io_read_untraced(port);
        let pc = self.z80.regs.pc;
        self.io_trace.record(pc, port, value, false);
        value
    }

    fn io_read_untraced(&mut self, port: u16) -> u8 {
        if self.divmmc.claims_read(port) {
            return self.divmmc.read(port);
        }
        if self.multiface.claims_port(port) {
            return self.multiface.read(port);
        }
        // The FDC claims its own ports first; +2A / +2B fall through.
        if let Some(register) = Self::fdc_register(port) {
            let val = match register {
                FdcRegister::Status => self.fdc.read_status(),
                FdcRegister::Data => self.fdc.read_data(),
            };
            if std::env::var("EMU198X_FDC_TRACE").is_ok() {
                eprintln!(
                    "[FDC] IN (${port:04x}) = ${val:02x}  pc=${:04x}",
                    self.z80.regs.pc,
                );
            }
            return val;
        }

        if port & 0x0001 == 0 {
            // ULA port ($FE). Bit 6 picks up the tape EAR while it plays
            // and until its stop release.
            let mut val = self.ula.read_fe(port, &self.keyboard);
            if self.tape.is_playing() || self.tape_release.pending() {
                val = (val & !0x40) | if self.tape.ear_level() { 0x40 } else { 0x00 };
            }
            val
        } else if port & 0xC002 == 0xC000 {
            self.ay.read_data()
        } else {
            // Amstrad gate array does not expose a floating bus, and
            // the rear connector pinout change in 1987 means classic
            // Kempston interfaces don't physically fit — so the +2A /
            // +2B / +3 host no joystick peripheral here.
            0xFF
        }
    }

    pub(crate) fn io_write(&mut self, port: u16, data: u8) {
        let pc = self.z80.regs.pc;
        self.io_trace.record(pc, port, data, true);
        self.io_write_untraced(port, data);
    }

    fn io_write_untraced(&mut self, port: u16, data: u8) {
        if self.divmmc.claims_port(port) {
            self.divmmc.write(port, data);
        }
        self.multiface.observe_io_write(port, data);
        if self.multiface.claims_port(port) {
            self.multiface.write(port, data);
        }
        if let Some(register) = Self::fdc_register(port) {
            self.update_fdc_inputs();
            if std::env::var("EMU198X_FDC_TRACE").is_ok() {
                eprintln!(
                    "[FDC] OUT (${port:04x}), ${data:02x}  pc=${:04x} bc=${:04x} de=${:04x}",
                    self.z80.regs.pc,
                    u16::from_le_bytes([self.z80.regs.c(), self.z80.regs.b()]),
                    u16::from_le_bytes([self.z80.regs.e(), self.z80.regs.d()]),
                );
            }
            // The main status register is read-only; writes to it are lost.
            if register == FdcRegister::Data {
                self.fdc.write_data(data);
            }
            // Fall through: paging and AY decoding live on orthogonal
            // address bits and may still match the FDC port mask.
        }

        if port & 0x0001 == 0 {
            self.ula.write_fe(data);
            let beeper = data & 0x10 != 0;
            if beeper != self.speaker.beeper {
                self.speaker.beeper = beeper;
                let tstate = emu198x_common_sinclair_zx_spectrum::timing::FramePosition::new(
                    self.hc,
                    &TIMING_PLUS2A,
                )
                .tstate(&TIMING_PLUS2A);
                self.audio.set_level(tstate, self.speaker.level());
            }
            // MIC (bit 3) carries the tape SAVE signal.
            self.recorder.set_mic_level(data & 0x08 != 0);
        }

        // Memory paging — the +2A/+3 uses tighter port decoding than
        // the 128K to keep `$1FFD` writes from clobbering `$7FFD`:
        //   $7FFD: A15=0, A14=1, A1=0
        //   $1FFD: A15=0, A14=0, A12=1, A1=0
        if port & 0xC002 == 0x4000 {
            self.memory.write_7ffd(data);
        }
        if port & 0xF002 == 0x1000 {
            self.set_fdc_motor(data & 8 != 0);
            self.memory.write_1ffd(data);
            self.update_fdc_inputs();
        }

        // AY register select ($FFFD) and data write ($BFFD).
        if port & 0xC002 == 0xC000 {
            self.ay.select_register(data);
        } else if port & 0xC002 == 0x8000 {
            if let Some(w) = &mut self.ay_watch {
                w.record(self.z80.regs.pc, self.ay.selected_register(), data);
            }
            self.ay.write_data(data);
        }
    }
    pub fn audio_frame(&self) -> &[f32] {
        &self.audio_frame
    }

    /// Current host-side speaker audio controls.
    #[must_use]
    pub fn audio_controls(&self) -> emu198x_common_sinclair_zx_spectrum::audio::AudioControls {
        self.audio.audio_controls()
    }

    /// Replaces the host-side speaker audio controls wholesale.
    pub fn set_audio_controls(
        &mut self,
        controls: emu198x_common_sinclair_zx_spectrum::audio::AudioControls,
    ) {
        self.audio.set_audio_controls(controls);
    }

    /// Enables or disables one host-side audio channel.
    pub fn set_audio_channel_enabled(
        &mut self,
        channel: emu198x_common_sinclair_zx_spectrum::audio::SpeakerChannel,
        enabled: bool,
    ) {
        self.audio.set_audio_channel_enabled(channel, enabled);
    }

    /// Sets the host-side gain for one audio channel.
    pub fn set_audio_channel_gain(
        &mut self,
        channel: emu198x_common_sinclair_zx_spectrum::audio::SpeakerChannel,
        gain: f32,
    ) {
        self.audio.set_audio_channel_gain(channel, gain);
    }
}

impl<V: AmstradVariant> Default for SpectrumAmstradClassCore<V> {
    fn default() -> Self {
        Self::new()
    }
}

// +3-specific surface: disk insertion and ejection. The methods exist
// only on `SpectrumAmstradClassCore<Plus3Marker>` so callers that have
// a +2A or +2B at hand can't accidentally insert a disk into a machine
// that doesn't have a drive.
impl SpectrumAmstradClassCore<Plus3Marker> {
    /// Insert a parsed DSK / EDSK image into drive 0.
    pub fn insert_disk(&mut self, image: emu198x_nec_upd765a::DiskImage) {
        self.fdc.insert_disk(0, image);
    }

    /// Eject the disk from drive 0.
    pub fn eject_disk(&mut self) {
        self.fdc.eject_disk(0);
    }
}

impl<V: AmstradVariant> SpectrumDriver for SpectrumAmstradClassCore<V> {
    fn frame_timing(&self) -> &FrameTiming {
        &TIMING_PLUS2A
    }
    #[inline(always)]
    fn hc(&self) -> u32 {
        self.hc
    }
    #[inline(always)]
    fn hc_mut(&mut self) -> &mut u32 {
        &mut self.hc
    }
    #[inline(always)]
    fn tick_ula(&mut self) {
        self.ula.tick(
            &self.memory,
            self.z80.addr,
            self.z80.mreq,
            self.z80.iorq,
            self.z80.rfsh,
            &mut self.framebuffer,
        );
    }

    #[inline(always)]
    fn cpu_clock_active(&self) -> bool {
        self.ula.cpu_clock_active()
    }

    #[inline(always)]
    fn tick_cpu_and_bus(&mut self) {
        self.z80.wait = self.ula.wait_active();
        self.z80.tick();
        self.handle_bus();
    }

    #[inline(always)]
    fn feed_irq(&mut self) {
        self.z80.irq = self.ula.interrupt_active();
    }

    #[inline(always)]
    fn on_tstate(&mut self, position: emu198x_common_sinclair_zx_spectrum::timing::FramePosition) {
        let release_after = TIMING_PLUS2A.tstates_per_frame;
        self.tape_release.advance(&mut self.tape, 1, release_after);
        self.recorder.advance(1);
        let tstate = position.tstate(&TIMING_PLUS2A);
        if tstate & 1 == 0 {
            self.ay.tick();
        }
        // Peripheral timestamps remain in the driver's master-clock
        // counter units; call frequency is once per CPU T-state.
        if V::HAS_FDC {
            self.update_fdc_inputs();
            self.fdc.tick();
        }
        let ear = self.tape_release.input_level(&self.tape);
        if ear != self.speaker.ear {
            self.speaker.ear = ear;
            self.audio.set_level(tstate, self.speaker.level());
        }
    }

    #[inline(always)]
    fn end_frame_ula(&mut self) {
        self.ula.end_frame();
    }

    #[inline(always)]
    fn on_end_frame(&mut self) {
        self.audio.end_frame(&mut self.audio_frame);
        self.ay.end_frame(&mut self.ay_frame);
        mix_ay_into_audio(&mut self.audio_frame, &self.ay_frame);
    }
}

fn default_ay_frame() -> Vec<f32> {
    vec![0.0; AUDIO_SAMPLES_PER_FRAME]
}

/// AY contribution to the speaker output. The AY chip's `end_frame`
/// produces unipolar samples in `0.0..=1.0` (`0.0` is genuine silence —
/// all three voices muted, envelope at zero), so the mix adds them
/// directly to the beeper signal without centring. `AY_GAIN` is chosen
/// to leave headroom for beeper SFX stacking on top of the music: the
/// beeper output already swings -0.5..+0.5, so capping AY at +0.5 keeps
/// the combined signal inside ±1.0 even at three-voice fortissimo.
const AY_GAIN: f32 = 0.5;

fn mix_ay_into_audio(audio: &mut [f32], ay: &[f32]) {
    for (out, &ay_sample) in audio.iter_mut().zip(ay.iter()) {
        *out += ay_sample * AY_GAIN;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::variant::{Plus2AMarker, Plus2BMarker};

    #[test]
    fn plus3_absent_external_drive_does_not_assert_track_zero() {
        let mut machine = SpectrumAmstradClassCore::<Plus3Marker>::new();
        for selected in [1, 3, 5, 7] {
            machine.io_write(0x3ffd, 4);
            machine.io_write(0x3ffd, selected);
            let st3 = machine.io_read(0x3ffd);
            assert_eq!(st3 & 7, selected, "logical unit and head are echoed");
            assert_eq!(st3 & 0x10, 0, "absent B has no track-zero sensor");
        }
    }

    #[test]
    fn plus3_two_side_status_follows_write_protect_not_image_presence() {
        for writable in [true, false] {
            let mut machine = SpectrumAmstradClassCore::<Plus3Marker>::new();
            machine.fdc.insert_disk_with_writable(
                0,
                emu198x_nec_upd765a::DiskImage {
                    sides: 1,
                    tracks_per_side: 1,
                    tracks: vec![vec![emu198x_nec_upd765a::DiskTrack::default()]],
                },
                writable,
            );
            machine.io_write(0x1ffd, 12);
            machine.fdc.write_data(4);
            machine.fdc.write_data(0);
            let st3 = machine.fdc.read_data();
            assert_eq!(st3 & 0x40 != 0, !writable, "WP follows mount protection");
            assert_eq!(st3 & 8 != 0, !writable, "+3 pin34 carries WP in both modes");
            assert_eq!(st3 & 0x20, 0x20, "READY held constant");
        }
    }

    #[test]
    fn plus3_two_side_tracks_selected_drive_protection_across_mount_changes() {
        let mut machine = SpectrumAmstradClassCore::<Plus3Marker>::new();
        for (writable_a, writable_b) in [(true, false), (false, true)] {
            for (drive, writable) in [(0, writable_a), (1, writable_b)] {
                machine.fdc.insert_disk_with_writable(
                    drive,
                    emu198x_nec_upd765a::DiskImage::default(),
                    writable,
                );
            }
            for motor in [false, true] {
                machine.io_write(0x1ffd, if motor { 12 } else { 4 });
                for selected in 0..8 {
                    machine.io_write(0x3ffd, 4);
                    machine.io_write(0x3ffd, selected);
                    let st3 = machine.io_read(0x3ffd);
                    let protected = if selected & 1 == 0 {
                        !writable_a
                    } else {
                        !writable_b
                    };
                    assert_eq!(st3 & 7, selected, "logical unit/head echoed");
                    assert_eq!(st3 & 8 != 0, protected, "physical selected TS");
                    assert_eq!(st3 & 0x40 != 0, protected, "physical selected WP");
                    assert_eq!(st3 & 0x20 != 0, motor, "TS does not depend on motor");
                }
            }
        }
        // A remount immediately before a host-port command must not leave the
        // previous TS level behind, even without an intervening CPU tick.
        machine
            .fdc
            .insert_disk_with_writable(0, emu198x_nec_upd765a::DiskImage::default(), true);
        machine.io_write(0x3ffd, 4);
        machine.io_write(0x3ffd, 0);
        assert_eq!(machine.io_read(0x3ffd) & (8 | 0x40), 0);
        machine.fdc.eject_disk(0);
        machine.io_write(0x3ffd, 4);
        machine.io_write(0x3ffd, 0);
        assert_eq!(
            machine.io_read(0x3ffd) & (8 | 0x40 | 0x20),
            0,
            "existing empty-slot fallback"
        );
    }

    /// #1633: a tape that ends with its input high must not leave the
    /// speaker's EAR input, or port `$FE` bit 6, latched there. FUSE's
    /// `tape_stop_mic_off` releases it one frame after the tape stops.
    #[test]
    fn plus3_motor_controls_ready_attention_for_wired_unit_aliases() {
        let mut machine = SpectrumAmstradClassCore::<Plus3Marker>::new();
        machine.insert_disk(emu198x_nec_upd765a::DiskImage::default());
        machine.io_write(0x1ffd, 4); // normal mode, motor stopped
        for _ in 0..8000 {
            machine.fdc.tick();
        }
        machine.fdc.write_data(8);
        assert_eq!(
            machine.fdc.read_data(),
            0x80,
            "mounted media alone is not READY"
        );
        machine.io_write(0x7ffd, 0x20); // paging lock must not lock the motor
        machine.io_write(0x1ffd, 12);
        for _ in 0..8000 {
            machine.fdc.tick();
        }
        for unit in [0, 2] {
            machine.fdc.write_data(8);
            assert_eq!(
                machine.fdc.read_data(),
                0xc0 | unit,
                "US1 aliases internal A"
            );
            assert_eq!(machine.fdc.read_data(), 0);
        }
        machine.io_write(0x1ffd, 4);
        for _ in 0..8000 {
            machine.fdc.tick();
        }
        for unit in [0, 2] {
            machine.fdc.write_data(8);
            assert_eq!(machine.fdc.read_data(), 0xc8 | unit);
            assert_eq!(machine.fdc.read_data(), 0);
        }
        machine.fdc.write_data(8);
        assert_eq!(
            machine.fdc.read_data(),
            0x80,
            "unattached B does not become ready"
        );
    }

    #[test]
    fn tape_input_is_released_one_frame_after_the_tape_stops() {
        let idle_fe = SpectrumPlus2A::new().port_read(0x00FE) & 0x40;
        let mut m = SpectrumPlus2A::new();
        let frame = TIMING_PLUS2A.tstates_per_frame;
        m.load_tape_pulses(vec![1_000]);
        m.tape_play();
        m.advance_tstates(1_010);
        assert!(
            m.speaker.ear,
            "the single pulse drained the tape and left the input high"
        );
        let held_fe = m.port_read(0x00FE) & 0x40;

        m.advance_tstates(frame - 20);
        assert!(
            m.speaker.ear,
            "the input is held for a frame after the stop"
        );
        assert_eq!(
            m.port_read(0x00FE) & 0x40,
            held_fe,
            "and so is port $FE bit 6"
        );

        m.advance_tstates(20);
        assert!(!m.speaker.ear, "one frame after the stop it is released");
        assert_eq!(
            m.port_read(0x00FE) & 0x40,
            idle_fe,
            "and port $FE bit 6 reads as it does with no tape"
        );
    }

    /// #1637: port `$FE` bit 6 reads the tape input as it is, 1 while the
    /// input is high and 0 while it is low, as the 48K's ULA does (Smith
    /// ch. 20 p. 222). Checked with the MIC bit both ways and the speaker
    /// bit clear, as the ROM loader writes them.
    #[test]
    fn port_fe_bit_6_follows_the_tape_input() {
        macro_rules! check_tape {
            ($make:expr) => {
                for written in [0x00, 0x08] {
                    let mut m = $make;
                    m.port_write(0x00FE, written);
                    m.load_tape_pulses(vec![1_000, 1_000_000]);
                    m.tape_play();
                    m.advance_tstates(500);
                    assert_eq!(
                        m.port_read(0x00FE) & 0x40,
                        0x00,
                        "{}, wrote {written:#04x}: the tape is low, so is bit 6",
                        stringify!($make)
                    );
                    m.advance_tstates(1_000);
                    assert_eq!(
                        m.port_read(0x00FE) & 0x40,
                        0x40,
                        "{}, wrote {written:#04x}: the tape is high, so is bit 6",
                        stringify!($make)
                    );
                }
            };
        }
        check_tape!(SpectrumPlus2A::new());
        check_tape!(SpectrumPlus2B::new());
        check_tape!(SpectrumPlus3::new());
    }

    /// #1637: with no tape signal, bit 6 reads 0 whatever was written. The
    /// 40077 takes MIC out and EAR in on separate pins, and the EAR input
    /// stage holds its pin low at rest (+2A/+3 circuit diagram). A tape
    /// that is loaded but not playing reads the same.
    #[test]
    fn port_fe_bit_6_with_no_tape_signal() {
        // (written to `$FE`, bit 6 read back)
        const IDLE: [(u8, u8); 4] = [(0x00, 0x00), (0x08, 0x00), (0x10, 0x00), (0x18, 0x00)];
        macro_rules! check_idle {
            ($make:expr) => {
                for (written, expected) in IDLE {
                    let mut m = $make;
                    m.port_write(0x00FE, written);
                    assert_eq!(
                        m.port_read(0x00FE) & 0x40,
                        expected,
                        "{}, no tape, wrote {written:#04x}",
                        stringify!($make)
                    );
                    m.load_tape_pulses(vec![1_000]);
                    m.advance_tstates(2_000);
                    assert_eq!(
                        m.port_read(0x00FE) & 0x40,
                        expected,
                        "{}, stopped tape, wrote {written:#04x}",
                        stringify!($make)
                    );
                }
            };
        }
        check_idle!(SpectrumPlus2A::new());
        check_idle!(SpectrumPlus2B::new());
        check_idle!(SpectrumPlus3::new());
    }

    type SpectrumPlus2A = SpectrumAmstradClassCore<Plus2AMarker>;
    type SpectrumPlus2B = SpectrumAmstradClassCore<Plus2BMarker>;
    type SpectrumPlus3 = SpectrumAmstradClassCore<Plus3Marker>;

    #[test]
    fn defaults_are_sane() {
        let m = SpectrumPlus2A::new();
        assert_eq!(m.model_id(), "sinclair-zx-spectrum-plus2a");
        assert_eq!(m.framebuffer.len(), SCREEN_WIDTH * SCREEN_HEIGHT);
        assert_eq!(m.keyboard, [0xFF; 8]);
    }

    /// The +3 decodes `$2FFD` (main status, read-only) and `$3FFD`
    /// (data) on a `0xF002` mask, so shadow addresses with the same
    /// `A15-A12` and `A1` bits alias. Moved here from the chip, which no
    /// longer knows the +3's ports.
    #[test]
    fn plus3_decodes_the_fdc_registers_on_its_mask() {
        type Plus3 = SpectrumAmstradClassCore<Plus3Marker>;
        assert_eq!(Plus3::fdc_register(0x2FFD), Some(FdcRegister::Status));
        assert_eq!(Plus3::fdc_register(0x3FFD), Some(FdcRegister::Data));
        assert_eq!(Plus3::fdc_register(0x2000), Some(FdcRegister::Status));
        assert_eq!(Plus3::fdc_register(0x3FFC), Some(FdcRegister::Data));
        assert_eq!(
            Plus3::fdc_register(0x3FFF),
            None,
            "A1 set falls outside the mask"
        );
        assert_eq!(Plus3::fdc_register(0x1FFD), None);
        assert_eq!(Plus3::fdc_register(0x4FFD), None);
    }

    /// A +2A or +2B has no drive connector: no port reaches the FDC.
    #[test]
    fn only_the_plus3_wires_the_fdc() {
        for port in [0x2FFD, 0x3FFD, 0x2000, 0x3FFC] {
            assert_eq!(
                SpectrumAmstradClassCore::<Plus2AMarker>::fdc_register(port),
                None
            );
            assert_eq!(
                SpectrumAmstradClassCore::<Plus2BMarker>::fdc_register(port),
                None
            );
        }
    }

    /// The +3 ticks the FDC once per CPU T-state, so that is the rate it
    /// states to the chip.
    #[test]
    fn plus3_ticks_the_fdc_at_its_cpu_clock() {
        let plus3 = SpectrumPlus3::new();
        assert_eq!(plus3.fdc.host_tick_hz(), 3_546_895);
    }

    /// Writes to the read-only main status register change nothing.
    #[test]
    fn writes_to_the_main_status_register_are_lost() {
        let mut plus3 = SpectrumPlus3::new();
        let before = plus3.fdc.read_status();
        plus3.io_write(0x2FFD, 0xAA);
        assert_eq!(
            plus3.fdc.read_status(),
            before,
            "MSR write must not change status"
        );
    }

    /// A port outside the FDC's decode never reaches it. `$BFFD` is the
    /// AY's data port; `$1FFD` would not do, since its motor bit really
    /// does change the FDC's READY input.
    #[test]
    fn a_port_outside_the_fdc_decode_never_reaches_it() {
        let mut plus3 = SpectrumPlus3::new();
        let before = fdc_state(&plus3.fdc);
        plus3.io_write(0xBFFD, 0x0F);
        assert_eq!(fdc_state(&plus3.fdc), before);
    }

    fn fdc_state(fdc: &Upd765a) -> String {
        serde_json::to_string(fdc).expect("FDC state serialises")
    }

    #[test]
    fn run_frame_returns_to_origin() {
        let mut m = SpectrumPlus3::new();
        m.run_frame();
        assert_eq!(m.hc_value(), 0);
    }

    #[test]
    fn write_7ffd_via_io_changes_paging() {
        let mut m = SpectrumPlus3::new();
        m.memory.ram_bank_mut(0)[0] = 0xAA;
        m.memory.ram_bank_mut(3)[0] = 0xBB;
        // Default: bank 0 at $C000.
        assert_eq!(m.memory.read(0xC000), 0xAA);

        // $7FFD = $03: bank 3 selected. Mask: A15=0, A14=1, A1=0.
        m.io_write(0x7FFD, 0x03);
        assert_eq!(m.memory.read(0xC000), 0xBB);
    }

    #[test]
    fn special_paging_via_1ffd_swaps_address_space() {
        let mut m = SpectrumPlus3::new();
        // Stash recognisable bytes in banks 0..3 and put RAM into
        // special mode 0 (banks 0,1,2,3 across the whole 64K).
        m.memory.ram_bank_mut(0)[0] = 0x10;
        m.memory.ram_bank_mut(1)[0] = 0x11;
        m.memory.ram_bank_mut(2)[0] = 0x12;
        m.memory.ram_bank_mut(3)[0] = 0x13;
        // $1FFD = $01: special mode 0. Mask: A15=0, A14=0, A12=1, A1=0.
        m.io_write(0x1FFD, 0x01);
        assert_eq!(m.memory.read(0x0000), 0x10);
        assert_eq!(m.memory.read(0x4000), 0x11);
        assert_eq!(m.memory.read(0x8000), 0x12);
        assert_eq!(m.memory.read(0xC000), 0x13);
    }

    /// `io_read` on `$FE` returns the standard ULA byte: bit 6 carries
    /// the EAR input (low when no tape is playing) and bits 0-4 are the
    /// active-low keyboard scan.
    #[test]
    fn io_read_fe_returns_keyboard_state() {
        let mut m = SpectrumPlus3::new();
        // All keys released → bits 0-4 of the result are all set.
        let val = m.io_read(0xFEFE);
        assert_eq!(val & 0x1F, 0x1F, "no keys pressed should read 0x1F");

        // Press key in row 0 (Shift/Z/X/C/V): clear bit in keyboard[0].
        m.keyboard[0] &= !0x02; // Z key
        let val = m.io_read(0xFEFE); // row 0 selected via low A8 (high byte $FE = 11111110)
        assert_eq!(val & 0x02, 0, "Z press should read low on bit 1");
    }

    /// `io_read` on the AY data port (`$FFFD`, masking `A15:A14 = 11`,
    /// `A1 = 0`) returns whichever AY register the chip's pointer
    /// currently selects.
    #[test]
    fn io_read_ay_data_port_returns_selected_register() {
        let mut m = SpectrumPlus3::new();
        // Write a known value into AY register 7 (mixer control) via
        // the standard select-then-write port pair.
        m.io_write(0xFFFD, 7); // select register 7
        m.io_write(0xBFFD, 0x3F); // write 0x3F into register 7
        // Now read back through $FFFD (matches $C000 mask).
        let val = m.io_read(0xFFFD);
        assert_eq!(val, 0x3F);
    }

    /// `io_read` on an unmapped port returns `0xFF` — no floating-bus
    /// emulation on the Amstrad gate array, and no Kempston since the
    /// rear-connector pinout doesn't fit one in 1987+.
    #[test]
    fn io_read_unmapped_port_returns_ff() {
        let mut m = SpectrumPlus3::new();
        // $1F is the canonical Kempston port — Amstrad-class doesn't
        // host one, so this must read $FF (not 0 from an attached-
        // but-empty Kempston peripheral).
        assert_eq!(m.io_read(0x001F), 0xFF);
        // Same for any other unmapped odd port. (An even port such as
        // $1234 is the gate array's `$FE`, not unmapped.)
        assert_eq!(m.io_read(0x1237), 0xFF);
    }

    /// `io_write` on `$FE` toggles the beeper line — the upper bits
    /// route to the ULA's border and tape-MIC outputs but the runtime
    /// only cares about bit 4 (the beeper) for audio. Catches a
    /// regression where the speaker state stops tracking writes.
    #[test]
    fn io_write_fe_toggles_beeper_state() {
        let mut m = SpectrumPlus3::new();
        let before = m.speaker.beeper;
        // Flip bit 4 of the $FE value to toggle the beeper.
        m.io_write(0x00FE, 0x10);
        assert_ne!(m.speaker.beeper, before);
        // Writing without bit 4 toggles it back.
        m.io_write(0x00FE, 0x00);
        assert_eq!(m.speaker.beeper, before);
    }

    /// `reset` re-initialises the Z80 + ULA + audio buffers without
    /// dropping ROM contents or RAM. Catches a regression where the
    /// soft-reset path forgets to clear a sub-component.
    #[test]
    fn reset_clears_machine_state_but_preserves_rom() {
        let mut m = SpectrumPlus3::new();
        // Stash a recognisable byte and run a frame so the Z80 walks.
        m.memory.ram_bank_mut(0)[0] = 0xAA;
        m.run_frame();
        assert!(m.hc_value() == 0); // run_frame returns to origin

        // Reset: PC should be back at $0000 (BASIC entry).
        m.reset();
        assert_eq!(m.z80.regs.pc, 0x0000);
        // RAM is preserved across soft reset.
        assert_eq!(m.memory.ram_bank(0)[0], 0xAA);
    }

    /// `tape_play` / `tape_stop` toggle the tape transport state. The
    /// runtime drives these from F9 / F10 keyboard shortcuts in the
    /// native binary.
    #[test]
    fn tape_play_then_stop_toggles_transport() {
        let mut m = SpectrumPlus3::new();
        assert!(!m.tape.is_playing(), "fresh machine has no tape playing");
        m.tape_play();
        // Without a loaded tape, play is a no-op — but it's safe
        // to call and shouldn't panic.
        m.tape_stop();
        assert!(!m.tape.is_playing());
    }

    /// `advance_tstates` advances the half-cycle counter by exactly
    /// `tstates × cpu_divisor` half-cycles. On the Amstrad-class
    /// (TIMING_PLUS2A) that's 5 half-cycles per T-state.
    #[test]
    fn advance_tstates_advances_hc_by_cpu_divisor() {
        let mut m = SpectrumPlus3::new();
        let before = m.hc_value();
        m.advance_tstates(100);
        let advanced = m.hc_value() - before;
        // cpu_divisor on the Amstrad gate array is 5, so 100 T-states
        // = 500 half-cycles.
        assert_eq!(advanced, 500);
    }

    /// Plus3 exposes `insert_disk` to mount a `DiskImage` into the
    /// FDC's drive 0. `eject_disk` removes it. Both should be safe to
    /// call without crashing on a freshly-constructed machine.
    #[test]
    fn plus3_insert_and_eject_disk_round_trip() {
        let mut m = SpectrumPlus3::new();
        // A minimal blank DSK image — single track, single side, zero
        // sectors — is enough to exercise the insert/eject path.
        let image = emu198x_nec_upd765a::DiskImage::default();
        assert!(!m.fdc.has_disk(0), "fresh +3 starts with no disk mounted");
        m.insert_disk(image);
        assert!(m.fdc.has_disk(0), "insert_disk must mount on drive 0");
        m.eject_disk();
        assert!(
            !m.fdc.has_disk(0),
            "eject_disk must remove the mounted image"
        );
    }

    /// `audio_controls` round-trips through `set_audio_controls`. Used
    /// by the native UI's audio menu to expose speaker channel state
    /// to the user.
    #[test]
    fn audio_controls_round_trip() {
        let mut m = SpectrumPlus3::new();
        let mut controls = m.audio_controls();
        controls.set_master_gain(0.42);
        m.set_audio_controls(controls);
        assert!((m.audio_controls().master_gain() - 0.42).abs() < 1e-6);
    }

    #[test]
    fn frame_position_survives_machine_serialization() {
        let mut machine = SpectrumPlus2A::new();
        machine.advance_halfcycles(137);
        let bytes = serde_json::to_vec(&machine).expect("serialize +2A machine");
        let restored: SpectrumPlus2A = serde_json::from_slice(&bytes).expect("restore +2A machine");
        assert_eq!(machine.frame_position(), restored.frame_position());
        machine.advance_halfcycles(23);
        let mut restored = restored;
        restored.advance_halfcycles(23);
        assert_eq!(machine.frame_position(), restored.frame_position());
    }

    #[test]
    fn frame_position_snapshot_round_trip_wraps_cleanly() {
        let mut machine = SpectrumPlus2A::new();
        machine.advance_halfcycles(TIMING_PLUS2A.halfcycles_per_frame - 4);
        let bytes = serde_json::to_vec(&machine).expect("serialize near frame boundary");
        let mut restored: SpectrumPlus2A =
            serde_json::from_slice(&bytes).expect("restore near frame boundary");
        machine.advance_halfcycles(9);
        restored.advance_halfcycles(9);
        assert_eq!(machine.frame_position(), restored.frame_position());
        assert_eq!(machine.frame_position().halfcycles(), 5);
    }
}

#[cfg(test)]
mod multiface_tests {
    use super::*;
    use crate::variant::Plus2AMarker;

    type SpectrumPlus2A = SpectrumAmstradClassCore<Plus2AMarker>;

    fn machine() -> SpectrumPlus2A {
        let mut rom = vec![0; 16 * 1024];
        rom[..3].copy_from_slice(&[0xF3, 0x18, 0xFE]); // DI; JR $
        let mut mf_rom = vec![0; 0x2000];
        // LD A,$5A; LD ($8000),A; JR $
        mf_rom[0x66..0x6D].copy_from_slice(&[0x3E, 0x5A, 0x32, 0x00, 0x80, 0x18, 0xFE]);
        let mut m = SpectrumPlus2A::new();
        m.memory.load_roms(&rom, &rom, &rom, &rom);
        m.attach_multiface(&mf_rom).expect("an 8 KB ROM attaches");
        m.run_frame();
        m
    }

    #[test]
    fn the_red_button_pages_the_multiface_3_in() {
        let mut m = machine();
        assert!(m.press_nmi_button());
        m.run_frame();
        assert!(m.multiface.is_paged());
        assert_eq!(m.memory.read(0x8000), 0x5A);
    }

    #[test]
    fn the_multiface_3_reads_back_the_paging_ports() {
        let mut m = machine();
        m.io_write(0x7FFD, 0x13);
        m.io_write(0x1FFD, 0x04);
        m.press_nmi_button();
        m.run_frame();
        assert_eq!(m.port_read(0x7F3F), 0xF3);
        assert_eq!(m.port_read(0x1F3F), 0xF4);
        m.port_read(0x00BF);
        assert!(!m.multiface.is_paged(), "A7 high pages a Multiface 3 out");
    }
}

#[cfg(test)]
mod divmmc_tests {
    use super::*;
    use crate::variant::Plus2AMarker;

    type Machine = SpectrumAmstradClassCore<Plus2AMarker>;

    #[test]
    fn the_fetch_from_0000_automaps_the_eeprom() {
        // DI in every ROM; the EEPROM, from $0001, stores $5A at $8000.
        let mut rom = vec![0; 16 * 1024];
        rom[0] = 0xF3;
        let mut eeprom = vec![0xFF; 0x2000];
        eeprom[1..8].copy_from_slice(&[0x3E, 0x5A, 0x32, 0x00, 0x80, 0x18, 0xFE]);
        let mut m = Machine::new();
        m.memory.load_roms(&rom, &rom, &rom, &rom);
        m.attach_divmmc(&eeprom).expect("an 8 KB EEPROM attaches");
        m.run_frame();
        assert!(m.divmmc.is_paged());
        assert_eq!(m.memory.read(0x8000), 0x5A);
    }
}
