//! Shared 128K-class machine composition.
//!
//! The Sinclair 128K and the Sinclair-branded Amstrad-built grey +2
//! share the same chip set, ULA, memory, AY, and timing. This type holds
//! the Z80 + Sinclair 7K010E ULA + paged memory + AY-3-8912 + beeper +
//! tape composition that's identical across them. The variant marker
//! `V: Class128kVariant` is a phantom — it changes the type identity
//! (so snapshots can't cross variants) but contributes no state.
//!
//! Variants outside the 128K-class — 48K-class, +2A/+2B/+3 (Amstrad gate
//! array), Pentagon, Scorpion, Timex — have different ULAs, paging, or
//! contention models and keep their own machine implementations.

use emu198x_common_sinclair_zx_spectrum::SpectrumTapePlayer;
use emu198x_common_sinclair_zx_spectrum::io_trace::{IoEvent, IoTrace};
use std::marker::PhantomData;

use emu198x_common_sinclair_zx_spectrum::audio::{BeeperAudio, SpeakerMixer};
use emu198x_common_sinclair_zx_spectrum::driver::SpectrumDriver;
use emu198x_common_sinclair_zx_spectrum::memory::MemoryBus;
use emu198x_common_sinclair_zx_spectrum::peripheral::{MemoryIntercept, Peripheral};
use emu198x_common_sinclair_zx_spectrum::snapshot::{
    Snapshot, apply_128k_bank_pages, apply_ay_registers, apply_z80_registers,
};
use emu198x_common_sinclair_zx_spectrum::tape::{StopRelease, TapeBlock, TapePlayer, TapeSpan};
use emu198x_common_sinclair_zx_spectrum::tape_recorder::TapeRecorder;
use emu198x_common_sinclair_zx_spectrum::timing::{
    FramePosition, FrameTiming, SCREEN_HEIGHT, SCREEN_WIDTH, TIMING_128K,
};
use emu198x_common_sinclair_zx_spectrum::ula::Ula;
use emu198x_gi_ay_3_8912::Ay3_8912;
use emu198x_peripheral_kempston_sinclair_zx_spectrum_joystick::KempstonJoystick;
use emu198x_peripheral_kempston_sinclair_zx_spectrum_mouse::KempstonMouse;
use emu198x_peripheral_romantic_robot_sinclair_zx_spectrum_multiface::{
    Multiface, MultifaceModel, MultifaceRomError,
};
use emu198x_peripheral_sinclair_zx_spectrum_divmmc::{DivMmc, DivMmcEepromError};
use emu198x_peripheral_sinclair_zx_spectrum_interface1::{Interface1, Interface1RomError};
use emu198x_sinclair_ula_7k010e::SinclairUla;
use emu198x_zilog_z80::{BusOp, Z80};

use crate::memory::Memory128K;
use crate::variant::Class128kVariant;

/// Audio output sample rate (44.1 kHz).
const AUDIO_SAMPLE_RATE: u32 = 44_100;

/// Pre-allocated samples-per-frame buffer for the AY downsampler. The
/// 128K's 50 Hz frame produces ~882 samples at 44.1 kHz.
const AUDIO_SAMPLES_PER_FRAME: usize = 882;

/// 128K-class machine state.
///
/// Shared between the Sinclair 128K (`V = Sinclair128KMarker`) and the
/// Amstrad-built grey +2 (`V = AmstradPlus2Marker`). The marker selects
/// catalogue identity and the variant interrupt phase, and keeps snapshots
/// type-bound.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Spectrum128kClassCore<V: Class128kVariant> {
    pub z80: Z80,
    /// Host-side capture of `IN`/`OUT` traffic, off unless a debugger
    /// turns it on. Outside the snapshot: a saved state carries the
    /// machine, not what a debugger happened to be collecting.
    #[serde(skip)]
    io_trace: IoTrace,
    pub ula: SinclairUla,
    pub memory: Memory128K,
    pub framebuffer: Vec<u8>,
    pub keyboard: [u8; 8],
    /// Kempston Interface joystick. Defaults to unattached; user code
    /// flips `attached = true` when the host plugs the interface in.
    pub kempston: KempstonJoystick,
    /// Kempston mouse interface. Unattached until mouse input arrives.
    pub kempston_mouse: KempstonMouse,
    /// Multiface 128. Unplugged until [`Self::attach_multiface`] supplies
    /// its ROM; while paged in it overlays the bottom 16 KB.
    pub multiface: Multiface,
    /// Interface 1 and its Microdrives. Unplugged until
    /// [`Self::attach_interface1`] supplies its ROM; while its shadow ROM
    /// is paged in it overlays the bottom 16 KB.
    pub interface1: Interface1,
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
    /// 48K-class core. See
    /// `emu198x-common-sinclair-zx-spectrum-48k-class::SpectrumMachineCore`
    /// for semantics.
    #[serde(default)]
    write_watch: Option<emu198x_common_sinclair_zx_spectrum::MemoryWriteWatch>,
    /// Optional AY register-write tracer. Captures every `OUT
    /// ($BFFD), data` with `(pc, register, value)`. `None` means no
    /// watch is active.
    #[serde(default)]
    ay_watch: Option<emu198x_common_sinclair_zx_spectrum::AyWriteWatch>,

    #[serde(skip)]
    _variant: PhantomData<V>,
}

impl<V: Class128kVariant> Spectrum128kClassCore<V> {
    #[inline(always)]
    fn frame_position(&self) -> FramePosition {
        FramePosition::new(self.hc, &TIMING_128K)
    }

    #[must_use]
    pub fn new() -> Self {
        let cpu_hz = (TIMING_128K.master_hz / u64::from(TIMING_128K.cpu_divisor)) as u32;
        let ay_hz = cpu_hz / 2;
        let mut ula = SinclairUla::new();
        V::configure_ula(&mut ula);
        Self {
            z80: Z80::new(),
            io_trace: IoTrace::default(),
            ula,
            memory: Memory128K::new(),
            framebuffer: vec![0u8; SCREEN_WIDTH * SCREEN_HEIGHT],
            keyboard: [0xFF; 8],
            kempston: KempstonJoystick::new(),
            kempston_mouse: KempstonMouse::new(),
            multiface: Multiface::default(),
            interface1: Interface1::new(),
            divmmc: DivMmc::new(),
            tape: TapePlayer::new(),
            tape_release: StopRelease::new(),
            recorder: TapeRecorder::new(),
            ay: {
                let mut ay = Ay3_8912::new(ay_hz, AUDIO_SAMPLE_RATE, AUDIO_SAMPLES_PER_FRAME);
                // Sinclair 128K wiring: AY port A bit 6 is the serial CTS
                // line, tied low on the motherboard. Reads of register 14
                // therefore mask with 0xBF — the signature late-Ocean
                // loaders (Rainbow Islands, Out Run, Bubble Bobble) probe
                // for to detect "this is a real Sinclair 128K".
                ay.set_port_a_input_mask(0xBF);
                ay
            },
            audio: BeeperAudio::new(AUDIO_SAMPLE_RATE, TIMING_128K.tstates_per_frame, cpu_hz),
            audio_frame: vec![0.0; AUDIO_SAMPLES_PER_FRAME],
            ay_frame: default_ay_frame(),
            hc: 0,
            speaker: SpeakerMixer::default(),
            write_watch: None,
            ay_watch: None,
            _variant: PhantomData,
        }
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
        let value = self.io_read(port);
        self.latch_paging(port, value);
        value
    }

    /// Bus-level port write — see `SpectrumMachineCore::port_write`.
    pub fn port_write(&mut self, port: u16, value: u8) {
        self.io_write(port, value);
    }

    /// Begin tracing every `OUT ($BFFD), data` write. Replaces any
    /// prior watch and clears the captured log.
    pub fn start_ay_write_watch(&mut self) {
        self.ay_watch = Some(emu198x_common_sinclair_zx_spectrum::AyWriteWatch::new());
    }

    /// Drop the AY watch entirely. After this call the records
    /// accessor returns `None` until `start_ay_write_watch` is
    /// called again.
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

    /// Returns mutable access to the Kempston joystick peripheral.
    ///
    /// The runtime layer's joystick input mapping reaches in here to
    /// flip button bits when a host gamepad event arrives. Mirrors the
    /// 48K-class accessor.
    #[must_use]
    pub fn kempston_mut(&mut self) -> &mut KempstonJoystick {
        &mut self.kempston
    }

    /// Returns mutable access to the Kempston mouse peripheral.
    pub fn kempston_mouse_mut(&mut self) -> &mut KempstonMouse {
        &mut self.kempston_mouse
    }

    /// Plugs in a Multiface 128 with its 8 KB ROM image.
    ///
    /// # Errors
    ///
    /// Returns an error if the image is not 8 KB.
    pub fn attach_multiface(&mut self, rom: &[u8]) -> Result<(), MultifaceRomError> {
        self.multiface.attach(MultifaceModel::M128, rom)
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

    /// Plugs in a DivMMC with its 8 KB EEPROM image, such as esxDOS. Its
    /// SD card slot starts empty; [`Self::divmmc`] holds it.
    ///
    /// # Errors
    ///
    /// Returns an error if the image is not 8 KB.
    pub fn attach_divmmc(&mut self, eeprom: &[u8]) -> Result<(), DivMmcEepromError> {
        self.divmmc.attach(eeprom)
    }

    /// Plugs in an Interface 1 with its 8 KB ROM image. Its eight
    /// Microdrives start empty; [`Self::interface1`] holds them.
    ///
    /// # Errors
    ///
    /// Returns an error if the image is not 8 KB.
    pub fn attach_interface1(&mut self, rom: &[u8]) -> Result<(), Interface1RomError> {
        self.interface1.attach(rom)
    }

    /// Returns the current half-cycle counter within the frame.
    #[must_use]
    pub const fn hc_value(&self) -> u32 {
        self.hc
    }

    /// Reattaches `&'static` references that don't survive serde's
    /// `#[serde(skip)]` round-trip, and rehydrates the Z80 walker
    /// sequence from the preserved sequence identity and opcode. Call
    /// once after restoring a postcard snapshot. Without it the Sinclair
    /// 7K010E reverts to 48K timing on restore.
    pub fn restore_volatile_refs(&mut self) {
        self.z80.rehydrate_walker_sequence();
        V::configure_ula(&mut self.ula);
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

    /// Reset the CPU, paging latch and audio/timing state, keeping the
    /// loaded ROMs and RAM contents intact.
    pub fn reset(&mut self) {
        self.z80 = Z80::new();
        self.memory.reset_paging();
        self.multiface.reset();
        self.interface1.reset();
        self.divmmc.reset();
        self.hc = 0;
        self.speaker = SpeakerMixer::default();
    }

    /// Apply a parsed `.z80` snapshot. The 128K-family snapshot layout
    /// pages banks through `$7FFD`; the AY register file is replayed
    /// from the snapshot-captured values.
    pub fn apply_snapshot(&mut self, snap: &Snapshot) {
        apply_z80_registers(&mut self.z80, snap);
        self.ula.write_fe(snap.border);
        apply_128k_bank_pages(snap, &mut self.memory);
        self.memory.write_7ffd(snap.port_7ffd);
        apply_ay_registers(snap, &mut self.ay);
    }

    /// Run exactly one PAL frame. Delegates to `SpectrumDriver::run_frame`.
    pub fn run_frame(&mut self) {
        <Self as SpectrumDriver>::run_frame(self);
    }

    /// Advance the machine by an exact number of master-clock half-cycles.
    pub fn advance_halfcycles(&mut self, halfcycles: u32) {
        <Self as SpectrumDriver>::advance_halfcycles(self, halfcycles);
    }

    /// Advance the machine by an exact number of CPU T-states.
    pub fn advance_tstates(&mut self, tstates: u32) {
        <Self as SpectrumDriver>::advance_tstates(self, tstates);
    }

    fn handle_bus(&mut self) {
        // See `amstrad-class::handle_bus` for the rationale — Z80 bus
        // strobes are level-driven, so we use `bus_request` to collapse
        // them into one transaction per M-cycle.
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
                    self.interface1.on_m1(addr);
                    self.divmmc.on_m1(addr);
                }
                self.z80.data_in = match self
                    .multiface
                    .read_memory(addr)
                    .or_else(|| self.interface1.read_memory(addr))
                    .or_else(|| self.divmmc.read_memory(addr))
                {
                    Some(value) => value,
                    None => self.memory.read(addr),
                };
                if self.z80.m1 {
                    self.interface1.after_m1(addr);
                    self.divmmc.after_m1(addr);
                }
            }
            Some(BusOp::MemWrite) => {
                if let Some(w) = &mut self.write_watch {
                    w.maybe_record(self.z80.regs.pc, self.z80.addr, self.z80.data);
                }
                if !self.multiface.write_memory(self.z80.addr, self.z80.data)
                    && !self.interface1.write_memory(self.z80.addr, self.z80.data)
                    && !self.divmmc.write_memory(self.z80.addr, self.z80.data)
                {
                    self.memory.write(self.z80.addr, self.z80.data);
                }
            }
            Some(BusOp::IoRead) => {
                self.z80.data_in = if self.is_floating_bus_port(self.z80.addr) {
                    // This value can change before the CPU latches it. Record
                    // the completed read in tick_cpu_and_bus, not this edge.
                    self.ula.floating_bus()
                } else {
                    self.io_read(self.z80.addr)
                };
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

    pub(crate) fn io_read(&mut self, port: u16) -> u8 {
        let value = self.io_read_untraced(port);
        let pc = self.z80.regs.pc;
        self.io_trace.record(pc, port, value, false);
        value
    }

    /// Whether no peripheral drives this port, leaving the ULA display bus visible.
    fn is_floating_bus_port(&self, port: u16) -> bool {
        port & 1 != 0
            && !self.kempston_mouse.claims_port(port)
            && !self.kempston.claims_port(port)
            && !self.multiface.claims_port(port)
            && !self.interface1.claims_port(port)
            && !self.divmmc.claims_read(port)
            && port & 0xc002 != 0xc000
            && port != 0x001f
    }

    fn io_read_untraced(&mut self, port: u16) -> u8 {
        if self.divmmc.claims_read(port) {
            return self.divmmc.read(port);
        }
        if self.interface1.claims_port(port) {
            return self.interface1.read(port);
        }
        if self.multiface.claims_port(port) {
            return self.multiface.read(port);
        }
        // The mouse's ports fall inside the joystick's partial decode, so
        // the mouse answers first.
        if self.kempston_mouse.claims_port(port) {
            return self.kempston_mouse.read(port);
        }
        if self.kempston.claims_port(port) {
            return self.kempston.read(port);
        }
        if port & 0x0001 == 0 {
            // ULA port ($FE). Bit 6 picks up the tape EAR while it plays
            // and until its stop release. The 7K010E has the 48K's EAR
            // input, tied to its output pin (Smith ch. 24 p. 255), so as on
            // the 48K a speaker bit written high holds the comparator
            // above its threshold whatever the tape does (Smith ch. 20,
            // Table 20-2 and p. 222).
            let mut val = self.ula.read_fe(port, &self.keyboard);
            if self.tape.is_playing() || self.tape_release.pending() {
                let high = self.tape.ear_level() || self.ula.speaker();
                val = (val & !0x40) | if high { 0x40 } else { 0x00 };
            }
            val
        } else if port & 0xC002 == 0xC000 {
            // AY register read ($FFFD).
            self.ay.read_data()
        } else if port == 0x001F {
            // An unattached Kempston port floats high, independent of the
            // ULA's display-bus phase.
            0xFF
        } else {
            self.ula.floating_bus()
        }
    }

    // The 128/+2 PAL decodes both I/O read and write strobes for BANK.
    // Sinclair ZX Spectrum 128 Service Manual §4.12.11–12.
    fn latch_paging(&mut self, port: u16, data: u8) {
        if port & 0x8002 == 0 {
            self.memory.write_7ffd(data);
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
        if self.interface1.claims_port(port) {
            self.interface1.write(port, data);
        }
        if port & 0x0001 == 0 {
            self.ula.write_fe(data);
            let beeper = data & 0x10 != 0;
            if beeper != self.speaker.beeper {
                self.speaker.beeper = beeper;
                let tstate = self.frame_position().tstate(&TIMING_128K);
                self.audio.set_level(tstate, self.speaker.level());
            }
            // MIC (bit 3) carries the tape SAVE signal.
            self.recorder.set_mic_level(data & 0x08 != 0);
        }

        self.latch_paging(port, data);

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

impl<V: Class128kVariant> Default for Spectrum128kClassCore<V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V: Class128kVariant> SpectrumDriver for Spectrum128kClassCore<V> {
    fn frame_timing(&self) -> &FrameTiming {
        &TIMING_128K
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
        let io_read = self.z80.iorq && self.z80.rd && !self.z80.m1;
        let floating_read = io_read && self.is_floating_bus_port(self.z80.addr);
        let read_pc = self.z80.regs.pc;
        let read_port = self.z80.addr;
        if floating_read {
            // ULA has ticked on this master edge. Supply its current pins
            // before the CPU can latch them, including after contention.
            self.z80.data_in = self.ula.floating_bus();
        }
        let read_data = self.z80.data_in;
        self.z80.tick();
        if io_read && !self.z80.iorq {
            if floating_read {
                self.io_trace.record(read_pc, read_port, read_data, false);
            }
            // BANK latches on the trailing edge. Use the same data pins
            // the Z80 sampled, after the last possible ULA bus update.
            self.latch_paging(read_port, read_data);
        }
        self.handle_bus();
    }

    #[inline(always)]
    fn feed_irq(&mut self) {
        self.z80.irq = self.ula.interrupt_active();
    }

    #[inline(always)]
    fn on_tstate(&mut self, position: emu198x_common_sinclair_zx_spectrum::timing::FramePosition) {
        let release_after = TIMING_128K.tstates_per_frame;
        self.tape_release.advance(&mut self.tape, 1, release_after);
        self.recorder.advance(1);
        let tstate = position.tstate(&TIMING_128K);
        if tstate & 1 == 0 {
            self.ay.tick();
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
    use crate::variant::{AmstradPlus2Marker, Sinclair128KMarker};
    use emu198x_common_sinclair_zx_spectrum::audio::SpeakerChannel;

    /// #1633: a tape that ends with its input high must not leave the
    /// speaker's EAR input, or port `$FE` bit 6, latched there. FUSE's
    /// `tape_stop_mic_off` releases it one frame after the tape stops.
    #[test]
    fn tape_input_is_released_one_frame_after_the_tape_stops() {
        let idle_fe = Spectrum128K::new().port_read(0x00FE) & 0x40;
        let mut m = Spectrum128K::new();
        let frame = TIMING_128K.tstates_per_frame;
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
        check_tape!(Spectrum128K::new());
        check_tape!(SpectrumPlus2::new());
    }

    /// #1637: with the speaker bit written high, the tape cannot pull
    /// bit 6 low, as on the 48K whose EAR circuit the 7K010E carries
    /// (Smith ch. 24 p. 255; ch. 20 Table 20-2 and p. 222).
    #[test]
    fn port_fe_bit_6_stays_high_while_the_speaker_bit_is_set() {
        macro_rules! check_speaker {
            ($make:expr) => {
                for written in [0x10, 0x18] {
                    let mut m = $make;
                    m.port_write(0x00FE, written);
                    m.load_tape_pulses(vec![1_000, 1_000_000]);
                    m.tape_play();
                    m.advance_tstates(500);
                    assert_eq!(
                        m.port_read(0x00FE) & 0x40,
                        0x40,
                        "{}, wrote {written:#04x}: the tape is low, bit 6 stays high",
                        stringify!($make)
                    );
                }
            };
        }
        check_speaker!(Spectrum128K::new());
        check_speaker!(SpectrumPlus2::new());
    }

    /// #1637: with no tape signal, bit 6 reads back the last speaker bit
    /// written, as on an Issue 3 48K: the 128 PCB ties the 7K010E's EAR
    /// input to its output pin (Smith ch. 24 p. 255). A tape that is
    /// loaded but not playing reads the same.
    #[test]
    fn port_fe_bit_6_with_no_tape_signal() {
        // (written to `$FE`, bit 6 read back)
        const IDLE: [(u8, u8); 4] = [(0x00, 0x00), (0x08, 0x00), (0x10, 0x40), (0x18, 0x40)];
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
        check_idle!(Spectrum128K::new());
        check_idle!(SpectrumPlus2::new());
    }

    type Spectrum128K = Spectrum128kClassCore<Sinclair128KMarker>;
    type SpectrumPlus2 = Spectrum128kClassCore<AmstradPlus2Marker>;

    #[test]
    fn defaults_are_sane() {
        let m = Spectrum128K::new();
        assert_eq!(m.model_id(), "sinclair-zx-spectrum-128k");
        assert_eq!(m.framebuffer.len(), SCREEN_WIDTH * SCREEN_HEIGHT);
        assert_eq!(m.keyboard, [0xFF; 8]);
        assert!(!m.kempston.attached, "Kempston defaults to unattached");
        assert_eq!(m.kempston.state, 0);
    }

    #[test]
    fn plus2_advertises_distinct_model_id() {
        let m = SpectrumPlus2::new();
        assert_eq!(m.model_id(), "sinclair-zx-spectrum-plus2");
    }

    #[test]
    fn run_frame_returns_to_origin() {
        let mut m = Spectrum128K::new();
        m.run_frame();
        assert_eq!(m.hc, 0);
    }

    #[test]
    fn advance_tstates_tracks_halfcycle_position() {
        let mut m = Spectrum128K::new();
        m.advance_tstates(7);
        // 7 T-states × 5 hc/T = 35 half-cycles
        assert_eq!(m.hc, 35);
    }

    #[test]
    fn write_7ffd_via_io_changes_paging() {
        let mut m = Spectrum128K::new();
        // Distinct values in banks 0 and 3.
        m.memory.ram_bank_mut(0)[0] = 0xAA;
        m.memory.ram_bank_mut(3)[0] = 0xBB;
        // Default: bank 0 at $C000.
        assert_eq!(m.memory.read(0xC000), 0xAA);

        // Write 3 to $7FFD via io_write — bit 15 = 0, bit 1 = 0 satisfies the mask.
        m.io_write(0x7FFD, 0x03);
        assert_eq!(m.memory.current_bank(), 3);
        assert_eq!(m.memory.read(0xC000), 0xBB);
    }

    fn read_port_with_cpu<V: Class128kVariant>(m: &mut Spectrum128kClassCore<V>, port: u16) -> u8 {
        let [lo, hi] = port.to_le_bytes();
        // LD BC,port / IN A,(C) / HALT. Both ROMs carry the same program.
        let program = [0x01, lo, hi, 0xED, 0x78, 0x76];
        m.memory.load_roms(&program, &program);
        m.z80 = Z80::new();
        let mut read_started = false;
        for _ in 0..(256 * TIMING_128K.cpu_divisor) {
            m.advance_halfcycles(1);
            if read_started && !m.z80.iorq {
                return m.z80.regs.a();
            }
            read_started |= m.z80.iorq && m.z80.rd;
        }
        panic!("Z80 did not complete IN from {port:#06x}");
    }

    fn check_read_latches_idle_bus<V: Class128kVariant>(mut m: Spectrum128kClassCore<V>) {
        m.advance_tstates(1_000);
        assert_eq!(read_port_with_cpu(&mut m, 0x7FFD), 0xFF);
        assert_eq!(m.memory.current_bank(), 7);
        assert_eq!(m.memory.current_rom(), 1);
        assert_eq!(m.memory.screen_bank(), 7);
        assert!(m.memory.is_paging_locked());
    }

    #[test]
    fn read_7ffd_latches_idle_bus_on_128k() {
        check_read_latches_idle_bus(Spectrum128K::new());
    }

    #[test]
    fn read_7ffd_latches_idle_bus_on_grey_plus2() {
        check_read_latches_idle_bus(SpectrumPlus2::new());
    }

    #[test]
    fn read_7ffd_latches_the_display_byte_at_the_end_of_the_cycle() {
        let mut m = Spectrum128K::new();
        m.memory.ram_bank_mut(5)[..6912].fill(5);
        // The port read starts with the bus idle and ends on a display fetch.
        m.advance_tstates(14_344);
        assert_eq!(read_port_with_cpu(&mut m, 0x7FFD), 5);
        assert_eq!(m.memory.current_bank(), 5);
        assert!(!m.memory.is_paging_locked());
    }

    #[test]
    fn read_7ffd_mirror_latches_value_driven_by_the_keyboard_port() {
        let mut m = Spectrum128K::new();
        m.keyboard[0] = 0xF4;
        // A15, A1 and A0 are all low, so both BANK and the ULA respond.
        let value = read_port_with_cpu(&mut m, 0x7EFC);
        assert_eq!(value & 7, 4);
        assert_eq!(m.memory.current_bank(), 4);
    }

    #[test]
    fn read_7ffd_cannot_change_a_locked_latch() {
        let mut m = Spectrum128K::new();
        m.port_write(0x7FFD, 0x23);
        assert_eq!(read_port_with_cpu(&mut m, 0x7FFD), 0xFF);
        assert_eq!(m.memory.current_bank(), 3);
        assert!(m.memory.is_paging_locked());
    }

    #[test]
    fn reads_outside_the_paging_decode_leave_the_latch_alone() {
        for port in [0xFFFD, 0x7FFF] {
            let mut m = Spectrum128K::new();
            m.port_write(0x7FFD, 0x03);
            read_port_with_cpu(&mut m, port);
            assert_eq!(m.memory.current_bank(), 3, "port {port:#06x}");
            assert!(!m.memory.is_paging_locked(), "port {port:#06x}");
        }
    }

    #[test]
    fn direct_port_read_has_the_same_paging_side_effect() {
        let mut m = Spectrum128K::new();
        assert_eq!(m.port_read(0x7FFD), 0xFF);
        assert_eq!(m.memory.current_bank(), 7);
        assert!(m.memory.is_paging_locked());
    }

    #[test]
    fn ay_register_select_and_read_via_io() {
        let mut m = Spectrum128K::new();
        // Select AY register 8 ($FFFD with bit 14 = 1).
        m.io_write(0xFFFD, 0x08);
        // Write a value to that register ($BFFD with bit 14 = 1, bit 15 = 1).
        m.io_write(0xBFFD, 0x0A);
        // Read it back via $FFFD (port & 0xC002 == 0xC000).
        assert_eq!(m.io_read(0xFFFD), 0x0A);
    }

    #[test]
    fn plus2_shares_same_run_loop_as_128k() {
        // Smoke test confirming the +2 variant plugs into the same
        // SpectrumDriver loop as the 128K — same TIMING_128K, same
        // halfcycles-per-frame, same cadence.
        let mut m = SpectrumPlus2::new();
        m.run_frame();
        assert_eq!(m.hc, 0);
    }

    /// `io_read` on `$FE` returns the standard ULA byte: bit 6 is the
    /// EAR feedback (the last speaker bit written, when no tape is
    /// playing) and bits
    /// 0-4 carry the active-low keyboard scan for the row selected
    /// by the high byte of the port.
    #[test]
    fn io_read_fe_returns_keyboard_state() {
        let mut m = Spectrum128K::new();
        // All keys released → keyboard half-row reads 0x1F (all bits set).
        let val = m.io_read(0xFEFE);
        assert_eq!(val & 0x1F, 0x1F);

        // Press Z (row 0, bit 1).
        m.keyboard[0] &= !0x02;
        let val = m.io_read(0xFEFE);
        assert_eq!(val & 0x02, 0, "Z press should clear row 0 bit 1");
    }

    /// `io_read` on Kempston port `$1F` returns the joystick state byte
    /// once the peripheral is attached, and floats high (0xFF) before
    /// any input event flips `attached = true`. The 128K family does
    /// host a Kempston interface (unlike the Amstrad class).
    #[test]
    fn io_read_kempston_port_reads_state_when_attached() {
        let mut m = Spectrum128K::new();
        // Unattached: $1F reads $FF (floating bus convention).
        assert_eq!(m.io_read(0x001F), 0xFF);
        // Attach + press fire (bit 4).
        m.kempston.attached = true;
        m.kempston.state = 0b0001_0000;
        assert_eq!(m.io_read(0x001F), 0b0001_0000);
    }

    /// `io_write` to `$FE` toggles the beeper speaker state (bit 4).
    /// The runtime's audio mixer samples this at end-of-frame and
    /// emits PCM accordingly.
    #[test]
    fn the_kempston_mouse_answers_on_the_128k() {
        let mut m = Spectrum128K::new();
        m.kempston_mouse.attached = true;
        m.kempston_mouse.x = 7;
        assert_eq!(m.io_read(0xFBDF), 7);
        assert_eq!(m.io_read(0xFADF), 0xFF);
    }

    #[test]
    fn io_write_fe_toggles_beeper_state() {
        let mut m = Spectrum128K::new();
        let before = m.speaker.beeper;
        m.io_write(0x00FE, 0x10);
        assert_ne!(m.speaker.beeper, before);
        m.io_write(0x00FE, 0x00);
        assert_eq!(m.speaker.beeper, before);
    }

    /// `reset` re-initialises the Z80, paging latch and audio buffers and
    /// returns PC to $0000 without wiping the loaded ROMs or RAM.
    /// Catches soft-reset path regressions.
    #[test]
    fn reset_returns_pc_to_zero_and_preserves_ram() {
        let mut m = Spectrum128K::new();
        m.memory.ram_bank_mut(2)[0] = 0xCC;
        m.run_frame();
        m.reset();
        assert_eq!(m.z80.regs.pc, 0x0000);
        assert_eq!(
            m.memory.ram_bank(2)[0],
            0xCC,
            "RAM preserved across soft reset"
        );
    }

    /// Tape transport methods are no-ops when no tape is loaded but
    /// must not panic. Catches regressions in the tape-controller's
    /// guard clauses.
    #[test]
    fn tape_play_stop_safe_without_loaded_tape() {
        let mut m = Spectrum128K::new();
        assert!(!m.tape.is_playing());
        m.tape_play();
        m.tape_stop();
        assert!(!m.tape.is_playing());
    }

    /// `audio_controls` round-trips through `set_audio_controls` and
    /// `set_audio_channel_gain` / `set_audio_channel_enabled`. Used
    /// by the native UI's State / View menus.
    #[test]
    fn audio_controls_round_trip() {
        let mut m = Spectrum128K::new();
        let mut controls = m.audio_controls();
        controls.set_master_gain(0.42);
        m.set_audio_controls(controls);
        assert!((m.audio_controls().master_gain() - 0.42).abs() < 1e-6);

        m.set_audio_channel_enabled(SpeakerChannel::Speaker, false);
        assert!(
            !m.audio_controls()
                .channel(SpeakerChannel::Speaker)
                .enabled()
        );
        m.set_audio_channel_gain(SpeakerChannel::Speaker, 0.25);
        assert!((m.audio_controls().channel(SpeakerChannel::Speaker).gain() - 0.25).abs() < 1e-6,);
    }

    #[test]
    fn frame_position_survives_machine_serialization() {
        let mut machine = Spectrum128K::new();
        machine.advance_halfcycles(137);
        let bytes = serde_json::to_vec(&machine).expect("serialize 128K machine");
        let mut restored: Spectrum128K =
            serde_json::from_slice(&bytes).expect("restore 128K machine");
        restored.restore_volatile_refs();
        assert_eq!(machine.frame_position(), restored.frame_position());
        machine.advance_halfcycles(23);
        restored.advance_halfcycles(23);
        assert_eq!(machine.frame_position(), restored.frame_position());
    }

    #[test]
    fn frame_position_snapshot_round_trip_wraps_cleanly() {
        let mut machine = Spectrum128K::new();
        machine.advance_halfcycles(TIMING_128K.halfcycles_per_frame - 4);
        let bytes = serde_json::to_vec(&machine).expect("serialize near frame boundary");
        let mut restored: Spectrum128K =
            serde_json::from_slice(&bytes).expect("restore near frame boundary");
        restored.restore_volatile_refs();
        machine.advance_halfcycles(9);
        restored.advance_halfcycles(9);
        assert_eq!(machine.frame_position(), restored.frame_position());
        assert_eq!(machine.frame_position().halfcycles(), 5);
    }
}

#[cfg(test)]
mod multiface_tests {
    use super::*;
    use crate::variant::Sinclair128KMarker;

    type Spectrum128K = Spectrum128kClassCore<Sinclair128KMarker>;

    /// Both 128K ROMs disable interrupts and spin; neither has an NMI
    /// handler worth running.
    fn machine() -> Spectrum128K {
        let mut rom = vec![0; 16 * 1024];
        rom[..3].copy_from_slice(&[0xF3, 0x18, 0xFE]); // DI; JR $
        let mut mf_rom = vec![0; 0x2000];
        // LD A,$5A; LD ($8000),A; JR $
        mf_rom[0x66..0x6D].copy_from_slice(&[0x3E, 0x5A, 0x32, 0x00, 0x80, 0x18, 0xFE]);
        let mut m = Spectrum128K::new();
        m.memory.load_roms(&rom, &rom);
        m.attach_multiface(&mf_rom).expect("an 8 KB ROM attaches");
        m.run_frame();
        m
    }

    #[test]
    fn the_red_button_pages_the_multiface_over_the_128k_rom() {
        let mut m = machine();
        assert!(m.press_nmi_button());
        m.run_frame();
        assert!(m.multiface.is_paged());
        assert_eq!(m.memory.read(0x8000), 0x5A);
    }

    #[test]
    fn the_page_in_read_reports_the_shown_screen() {
        let mut m = machine();
        m.press_nmi_button();
        m.run_frame();
        m.io_write(0x7FFD, 0x08);
        assert_eq!(m.port_read(0x00BF), 0xFF);
        m.io_write(0x7FFD, 0x00);
        assert_eq!(m.port_read(0x00BF), 0x7F);
        assert!(m.multiface.claims_port(0x00BF));
    }
}

#[cfg(test)]
mod interface1_tests {
    use super::*;
    use crate::variant::Sinclair128KMarker;

    type Spectrum128K = Spectrum128kClassCore<Sinclair128KMarker>;

    #[test]
    fn rst_8_pages_the_shadow_rom_over_the_128k_rom() {
        // DI; RST 8 in both ROMs, with no handler of their own.
        let mut rom = vec![0; 16 * 1024];
        rom[..2].copy_from_slice(&[0xF3, 0xCF]);
        // The shadow ROM's handler stores $5A at $8000 and spins.
        let mut if1_rom = vec![0; 0x2000];
        if1_rom[0x08..0x0F].copy_from_slice(&[0x3E, 0x5A, 0x32, 0x00, 0x80, 0x18, 0xFE]);
        let mut m = Spectrum128K::new();
        m.memory.load_roms(&rom, &rom);
        m.attach_interface1(&if1_rom).expect("an 8 KB ROM attaches");
        m.run_frame();
        assert!(m.interface1.is_paged());
        assert_eq!(m.memory.read(0x8000), 0x5A);
    }
}

#[cfg(test)]
mod divmmc_tests {
    use super::*;
    use crate::variant::Sinclair128KMarker;

    type Machine = Spectrum128kClassCore<Sinclair128KMarker>;

    #[test]
    fn the_fetch_from_0000_automaps_the_eeprom() {
        // DI in every ROM; the EEPROM, from $0001, stores $5A at $8000.
        let mut rom = vec![0; 16 * 1024];
        rom[0] = 0xF3;
        let mut eeprom = vec![0xFF; 0x2000];
        eeprom[1..8].copy_from_slice(&[0x3E, 0x5A, 0x32, 0x00, 0x80, 0x18, 0xFE]);
        let mut m = Machine::new();
        m.memory.load_roms(&rom, &rom);
        m.attach_divmmc(&eeprom).expect("an 8 KB EEPROM attaches");
        m.run_frame();
        assert!(m.divmmc.is_paged());
        assert_eq!(m.memory.read(0x8000), 0x5A);
    }
}
