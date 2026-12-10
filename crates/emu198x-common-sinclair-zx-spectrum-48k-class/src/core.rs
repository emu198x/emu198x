//! Shared crystal-driven Spectrum composition with a fixed physical identity.
//! The independently serialized board tag is validated before runtime restore;
//! memory buffers must also match the selected RAM population.

use emu198x_common_sinclair_zx_spectrum::SpectrumTapePlayer;
use emu198x_common_sinclair_zx_spectrum::io_trace::{IoEvent, IoTrace};
use std::marker::PhantomData;

use emu198x_common_sinclair_zx_spectrum::audio::{
    AudioControls, BeeperAudio, SpeakerChannel, SpeakerMixer,
};
use emu198x_common_sinclair_zx_spectrum::driver::SpectrumDriver;
use emu198x_common_sinclair_zx_spectrum::error::RomImageError;
use emu198x_common_sinclair_zx_spectrum::keyboard::{KeyboardMatrix, ghosted_rows};
use emu198x_common_sinclair_zx_spectrum::memory::{
    MemoryBus, Spectrum16kMemory, Spectrum48kMemory,
};
use emu198x_common_sinclair_zx_spectrum::peripheral::{MemoryIntercept, Peripheral};
use emu198x_common_sinclair_zx_spectrum::snapshot::{
    Snapshot, apply_48k_pages, apply_z80_registers,
};
use emu198x_common_sinclair_zx_spectrum::tape::{StopRelease, TapeBlock, TapePlayer, TapeSpan};
use emu198x_common_sinclair_zx_spectrum::tape_recorder::TapeRecorder;
use emu198x_common_sinclair_zx_spectrum::timing::{
    FramePosition, FrameTiming, SCREEN_HEIGHT, SCREEN_WIDTH, TIMING_48K,
};
use emu198x_common_sinclair_zx_spectrum::ula::Ula;
use emu198x_ferranti_ula_6c001e::{FerrantiUla, UlaRevision};
use emu198x_peripheral_kempston_sinclair_zx_spectrum_joystick::KempstonJoystick;
use emu198x_peripheral_kempston_sinclair_zx_spectrum_mouse::KempstonMouse;
use emu198x_peripheral_romantic_robot_sinclair_zx_spectrum_multiface::{
    Multiface, MultifaceModel, MultifaceRomError,
};
use emu198x_peripheral_sinclair_zx_spectrum_divmmc::{DivMmc, DivMmcEepromError};
use emu198x_peripheral_sinclair_zx_spectrum_interface1::{Interface1, Interface1RomError};
use emu198x_zilog_z80::{BusOp, Z80};

use crate::tape_input::TapeInput;
use crate::variant::Variant48kClass;

const AUDIO_SAMPLE_RATE: u32 = 44_100;

fn cpu_hz() -> u32 {
    (TIMING_48K.master_hz / u64::from(TIMING_48K.cpu_divisor)) as u32
}

fn make_audio() -> BeeperAudio {
    BeeperAudio::new(AUDIO_SAMPLE_RATE, TIMING_48K.tstates_per_frame, cpu_hz())
}

/// Machine-local state for any 48K-class Spectrum (16K, 48K, Spectrum+).
///
/// Composed of a pin-level Z80, the Ferranti 6C001E ULA, a memory map
/// `M`, the shared keyboard matrix, the tape player + EAR line, and the
/// beeper / speaker mixer feeding a single `audio_frame`. The half-cycle
/// counter `hc` and the `framebuffer` are owned here; everything else is
/// re-used from `emu198x-common-sinclair-zx-spectrum`. The phantom `V` marker
/// distinguishes variants that share a memory map (48K vs Spectrum+) at
/// the type level.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct SpectrumMachineCore<M: MemoryBus, V: Variant48kClass> {
    board: crate::PhysicalBoard,
    z80: Z80,
    /// Host-side capture of `IN`/`OUT` traffic, off unless a debugger
    /// turns it on. Outside the snapshot: a saved state carries the
    /// machine, not what a debugger happened to be collecting.
    #[serde(skip)]
    io_trace: IoTrace,
    ula: FerrantiUla,
    memory: M,
    keyboard: KeyboardMatrix,
    /// Kempston Interface joystick. Defaults to unattached — the
    /// peripheral only claims the `$1F`-mirror port range when a real
    /// user plugs in the interface (matching real hardware, where a
    /// disconnected port reads floating bus, not zero).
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
    tape: TapePlayer,
    /// Holds the tape input for one frame after playback stops, then
    /// releases it to low, as FUSE's `tape_stop_mic_off` does.
    tape_release: StopRelease,
    /// Captures the MIC line during a `SAVE` so the signal can be flushed back
    /// to a writable tape file. `#[serde(default)]` keeps older snapshots
    /// (written before tape SAVE) loadable.
    #[serde(default)]
    recorder: TapeRecorder,
    tape_input: TapeInput,
    audio: BeeperAudio,
    audio_frame: Vec<f32>,
    speaker: SpeakerMixer,
    framebuffer: Vec<u8>,
    hc: u32,
    /// Optional CPU memory-write tracer. When `Some`, every Z80
    /// mreq+wr cycle whose target falls inside the configured
    /// range is captured into the watch's buffer along with the
    /// current PC. Inactive by default — see
    /// [`Self::start_memory_write_watch`] and
    /// [`Self::memory_write_watch_records`].
    #[serde(default)]
    write_watch: Option<emu198x_common_sinclair_zx_spectrum::MemoryWriteWatch>,

    #[serde(skip)]
    _variant: PhantomData<V>,
}

impl<M: MemoryBus, V: Variant48kClass> SpectrumMachineCore<M, V> {
    /// Creates a 48K-class machine for the requested ULA revision and
    /// caller-supplied memory map.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn with_revision_and_memory(revision: UlaRevision, memory: M) -> Self
    where
        V: crate::variant::LegacyUlaSelection,
    {
        Self::construct(revision, memory)
    }

    fn construct(revision: UlaRevision, memory: M) -> Self {
        let audio = make_audio();
        let audio_frame = vec![0.0; audio.samples_per_frame()];
        Self {
            board: V::BOARD,
            z80: Z80::new(),
            io_trace: IoTrace::default(),
            ula: FerrantiUla::new(revision),
            memory,
            keyboard: KeyboardMatrix::new(),
            kempston: KempstonJoystick::new(),
            kempston_mouse: KempstonMouse::new(),
            multiface: Multiface::default(),
            interface1: Interface1::new(),
            divmmc: DivMmc::new(),
            tape: TapePlayer::new(),
            tape_release: StopRelease::new(),
            recorder: TapeRecorder::new(),
            tape_input: TapeInput::new(),
            audio,
            audio_frame,
            speaker: SpeakerMixer::default(),
            framebuffer: vec![0; SCREEN_WIDTH * SCREEN_HEIGHT],
            hc: 0,
            write_watch: None,
            _variant: PhantomData,
        }
    }

    /// Fixed physical machine identifier supplied by the concrete owner.
    #[must_use]
    pub const fn physical_machine_id(&self) -> &'static str {
        V::MODEL_ID
    }

    /// Independently saved PCB and ULA fitting.
    #[must_use]
    pub const fn physical_board(&self) -> crate::PhysicalBoard {
        self.board
    }

    /// Whether the saved board and chip family agree with this fixed owner.
    #[must_use]
    pub fn has_expected_board(&self) -> bool {
        self.board == V::BOARD && self.revision() == V::BOARD.ula_family()
    }

    /// Begin tracing every Z80 memory write whose target falls
    /// inside `[addr, addr + len)`. Replaces any prior watch.
    pub fn start_memory_write_watch(&mut self, addr: u16, len: u16) {
        self.write_watch = Some(emu198x_common_sinclair_zx_spectrum::MemoryWriteWatch::new(
            addr, len,
        ));
    }

    /// Drop the current watch entirely. After this call,
    /// [`Self::memory_write_watch_records`] returns `None` until
    /// [`Self::start_memory_write_watch`] is called again.
    pub fn stop_memory_write_watch(&mut self) {
        self.write_watch = None;
    }

    /// Captured writes since the last `start_memory_write_watch`.
    /// `None` when no watch is configured.
    #[must_use]
    pub fn memory_write_watch_records(
        &self,
    ) -> Option<&[emu198x_common_sinclair_zx_spectrum::MemoryWriteRecord]> {
        self.write_watch.as_ref().map(|w| w.records())
    }

    /// Drop captured records without removing the watch range.
    pub fn clear_memory_write_watch_records(&mut self) {
        if let Some(w) = &mut self.write_watch {
            w.clear();
        }
    }

    /// Current watch range as `(addr, len)`, where `len = hi - lo`.
    /// Returns `None` when no watch is configured.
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

    /// Reads one Z80 I/O port directly through the bus-level handler.
    /// Mirrors what an `IN A,(C)` would observe but without driving
    /// the CPU through the synthetic instruction — used by debug /
    /// curriculum tools to inspect the ULA, Kempston, or AY data
    /// path without disturbing CPU timing.
    pub fn port_read(&mut self, port: u16) -> u8 {
        self.io_read(port)
    }

    /// Writes one Z80 I/O port directly through the bus-level
    /// handler. Equivalent in effect to an `OUT (C),A` (border colour,
    /// beeper level, paging, AY register select, …) without driving
    /// the CPU through the synthetic instruction.
    pub fn port_write(&mut self, port: u16, value: u8) {
        self.io_write(port, value);
    }

    /// Returns mutable access to the Kempston joystick peripheral.
    ///
    /// The runtime layer's joystick input mapping reaches in here to
    /// flip button bits when a host gamepad event arrives.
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

    /// Returns the configured ULA revision (5C vs 6C family).
    #[must_use]
    pub const fn revision(&self) -> UlaRevision {
        self.ula.revision()
    }

    /// Returns the memory map.
    #[must_use]
    pub fn memory(&self) -> &M {
        &self.memory
    }

    /// Returns mutable access to the memory map.
    #[must_use]
    pub fn memory_mut(&mut self) -> &mut M {
        &mut self.memory
    }

    /// Returns the pin-level Z80 core.
    #[must_use]
    pub fn z80(&self) -> &Z80 {
        &self.z80
    }

    /// Returns mutable access to the pin-level Z80 core.
    #[must_use]
    pub fn z80_mut(&mut self) -> &mut Z80 {
        &mut self.z80
    }

    /// Returns the Ferranti ULA. Used by waypoint tests that need
    /// to introspect floating bus, INT timing, and rendering pipeline
    /// state without going through the full machine surface.
    #[must_use]
    pub fn ula(&self) -> &FerrantiUla {
        &self.ula
    }

    /// Arm the half-cycle recorder without exposing replaceable chip hardware.
    #[doc(hidden)]
    pub fn start_ula_trace(&mut self) {
        self.ula.debug_trace_start();
    }

    /// Take the captured ULA pin observations.
    #[doc(hidden)]
    pub fn take_ula_trace(&mut self) -> Vec<emu198x_ferranti_ula_6c001e::UlaTick> {
        self.ula.debug_trace_take()
    }

    /// Reattaches `&'static` references that don't survive serde's
    /// `#[serde(skip)]` round-trip, and rehydrates the Z80 walker
    /// sequence from the preserved sequence identity and opcode. Call
    /// once after restoring a postcard snapshot.
    pub fn restore_volatile_refs(&mut self) {
        self.z80.rehydrate_walker_sequence();
        self.ula.reattach_config();
    }

    /// Returns the current framebuffer.
    #[must_use]
    pub fn framebuffer(&self) -> &[u8] {
        &self.framebuffer
    }

    /// Returns mutable framebuffer access.
    #[must_use]
    pub fn framebuffer_mut(&mut self) -> &mut [u8] {
        &mut self.framebuffer
    }

    /// Returns the current mono audio frame.
    #[must_use]
    pub fn audio_frame(&self) -> &[f32] {
        &self.audio_frame
    }

    /// Returns the output sample rate for the beeper/EAR mixer.
    #[must_use]
    pub const fn audio_sample_rate(&self) -> u32 {
        AUDIO_SAMPLE_RATE
    }

    /// Returns the number of mono samples emitted per video frame.
    #[must_use]
    pub fn audio_samples_per_frame(&self) -> usize {
        self.audio_frame.len()
    }

    /// Current host-side speaker audio controls.
    #[must_use]
    pub const fn audio_controls(&self) -> AudioControls {
        self.audio.audio_controls()
    }

    /// Replace all host-side speaker audio controls.
    pub fn set_audio_controls(&mut self, controls: AudioControls) {
        self.audio.set_audio_controls(controls);
    }

    /// Enable or disable the speaker in the host mixer.
    pub fn set_audio_channel_enabled(&mut self, channel: SpeakerChannel, enabled: bool) {
        self.audio.set_audio_channel_enabled(channel, enabled);
    }

    /// Set speaker host mixer gain.
    pub fn set_audio_channel_gain(&mut self, channel: SpeakerChannel, gain: f32) {
        self.audio.set_audio_channel_gain(channel, gain);
    }

    /// Returns the current half-cycle counter.
    #[must_use]
    pub const fn hc(&self) -> u32 {
        self.hc
    }

    /// Returns the current T-state position within the frame.
    #[must_use]
    pub fn tstate_in_frame(&self) -> u32 {
        self.frame_position().tstate(&TIMING_48K)
    }

    #[inline(always)]
    fn frame_position(&self) -> FramePosition {
        FramePosition::new(self.hc, &TIMING_48K)
    }

    /// Returns the keyboard matrix.
    #[must_use]
    pub fn keyboard(&self) -> &KeyboardMatrix {
        &self.keyboard
    }

    /// Returns mutable access to the keyboard matrix.
    #[must_use]
    pub fn keyboard_mut(&mut self) -> &mut KeyboardMatrix {
        &mut self.keyboard
    }

    /// Returns the current tape input line state.
    #[must_use]
    pub const fn tape_input(&self) -> TapeInput {
        self.tape_input
    }

    /// Sets whether the tape input is connected.
    pub fn set_tape_connected(&mut self, connected: bool) {
        self.tape_input.set_connected(connected);
        self.sync_ear_level();
    }

    /// Sets the current tape EAR level.
    pub fn set_tape_level(&mut self, level: bool) {
        self.tape_input.set_level(level);
        self.sync_ear_level();
    }

    /// Loads a raw pulse stream as the current tape media.
    pub fn load_tape_pulses(&mut self, pulses: Vec<u32>) {
        self.tape.load_pulses(pulses);
        self.sync_ear_level();
    }

    /// Loads a timing stream as the current tape media.
    pub fn load_tape_stream(&mut self, stream: Vec<TapeSpan>) {
        self.tape.load_stream(stream);
        self.sync_ear_level();
    }

    /// Loads standard-speed tape blocks as the current tape media.
    pub fn load_tape_blocks(&mut self, blocks: Vec<TapeBlock>) {
        self.tape.load_blocks(blocks);
        self.sync_ear_level();
    }

    /// Starts or resumes emulated tape playback.
    pub fn play_tape(&mut self) {
        self.tape.play();
        self.sync_ear_level();
    }

    /// Stops emulated tape playback without rewinding it.
    pub fn stop_tape(&mut self) {
        self.tape.stop();
        self.sync_ear_level();
    }

    /// Rewinds the tape to its start and stops it.
    pub fn rewind_tape(&mut self) {
        self.tape.rewind();
        self.sync_ear_level();
    }

    /// Moves the tape to the previous or next block; returns whether it moved.
    pub fn seek_tape_block(
        &mut self,
        direction: emu198x_common_sinclair_zx_spectrum::BlockSeek,
    ) -> bool {
        let moved = self.tape.seek_spectrum_block(direction);
        self.sync_ear_level();
        moved
    }

    /// Returns whether emulated tape media is currently loaded.
    #[must_use]
    pub fn tape_is_loaded(&self) -> bool {
        self.tape.has_tape()
    }

    /// Returns whether emulated tape playback is currently active.
    #[must_use]
    pub fn tape_is_playing(&self) -> bool {
        self.tape.is_playing()
    }

    /// Diagnostic accessor for tape playback state.
    #[must_use]
    pub fn tape(&self) -> &TapePlayer {
        &self.tape
    }

    /// The tape SAVE recorder capturing the MIC line.
    #[must_use]
    pub fn recorder(&self) -> &TapeRecorder {
        &self.recorder
    }

    /// Decodes any captured `SAVE` signal into standard-speed tape blocks.
    #[must_use]
    pub fn recorded_tape_blocks(&self) -> Vec<TapeBlock> {
        self.recorder.decode()
    }

    /// Discards captured `SAVE` signal (e.g. after flushing it to a file).
    pub fn clear_tape_recording(&mut self) {
        self.recorder.clear();
    }

    /// Returns the current border colour.
    #[must_use]
    pub fn border_color(&self) -> u8 {
        self.ula.border_color()
    }

    /// Writes to port `$FE`.
    pub fn write_fe(&mut self, value: u8) {
        self.ula.write_fe(value);
        self.sync_beeper_level(value);
        // MIC (bit 3) carries the tape SAVE signal. It only toggles during a
        // SAVE, so capturing every write is cheap; the recorder ignores
        // no-change writes and the runtime decides whether to flush it.
        self.recorder.set_mic_level(value & 0x08 != 0);
    }

    /// Reads port `$FE`.
    ///
    /// Bit 6 follows the tape input while a signal is present: high when
    /// the input is high. The ULA's EAR comparator is not inverting: a
    /// voltage above its 0.714 V threshold drives bit 6 high (Smith, *The
    /// ZX Spectrum ULA*, ch. 20 pp. 221–222; Dickens, *Spectrum Hardware
    /// Manual*, p. 34). With no signal, bit 6 is the ULA's read-back of
    /// the last bits 3 and 4 written, which differs between Issue 2 and
    /// Issue 3 (`FerrantiUla::read_fe`).
    ///
    /// The tape rides on the bias those bits set, so with the speaker bit
    /// written high it cannot pull bit 6 low. That bias is about 3.6 V
    /// (Table 20-2), and a tape signal is about 0.7 V in amplitude
    /// (p. 222), far short of reaching the 0.714 V threshold.
    #[must_use]
    pub fn read_fe(&self, port: u16) -> u8 {
        // The 48K's keyboard has no diodes, so held keys can ghost others.
        let wires = ghosted_rows(self.keyboard.rows());
        let mut value = self.ula.read_fe(port, &wires);
        if let Some(level) = self.current_tape_level() {
            let high = level || self.ula.speaker();
            value = (value & !0x40) | if high { 0x40 } else { 0x00 };
        }
        value
    }

    /// Resets the pin-level CPU and ULA while keeping the loaded ROM and RAM.
    pub fn reset(&mut self) {
        self.z80 = Z80::new();
        self.ula = FerrantiUla::new(V::BOARD.ula_family());
        self.multiface.reset();
        self.interface1.reset();
        self.divmmc.reset();
        self.audio = make_audio();
        self.audio_frame.fill(0.0);
        self.speaker = SpeakerMixer::default();
        self.hc = 0;
        self.framebuffer.fill(0);
        self.sync_ear_level();
    }

    /// Applies a parsed `.sna` / `.z80` snapshot. The 48K-mode page
    /// numbering (8/4/5 → $4000/$8000/$C000) is the .z80 v2/v3 spec's
    /// region-based scheme, distinct from 128K-class bank-numbered
    /// pages.
    pub fn apply_snapshot(&mut self, snap: &Snapshot) {
        apply_z80_registers(&mut self.z80, snap);
        self.ula.write_fe(snap.border);
        apply_48k_pages(snap, &mut self.memory);
    }

    /// Runs one native 48K video frame. Delegates to `SpectrumDriver::run_frame`.
    pub fn run_frame(&mut self) {
        <Self as SpectrumDriver>::run_frame(self);
    }

    /// Advances the machine by an exact number of master-clock half-cycles.
    pub fn advance_halfcycles(&mut self, halfcycles: u32) {
        <Self as SpectrumDriver>::advance_halfcycles(self, halfcycles);
    }

    /// Advances the machine by an exact number of CPU T-states.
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
                    None => V::BOARD.cpu_memory_address(addr, false).map_or_else(
                        || self.ula.floating_bus(),
                        |decoded| self.memory.read(decoded),
                    ),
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
                    && let Some(decoded) = V::BOARD.cpu_memory_address(self.z80.addr, true)
                {
                    self.memory.write(decoded, self.z80.data);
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
                self.z80.data_in = 0xff;
            }
            None => {}
        }
    }

    fn io_read(&mut self, port: u16) -> u8 {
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
        if port & 0x01 == 0 {
            self.read_fe(port)
        } else {
            self.ula.floating_bus()
        }
    }

    fn io_write(&mut self, port: u16, data: u8) {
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
        if port & 0x01 == 0 {
            self.write_fe(data);
        }
    }

    fn current_tape_level(&self) -> Option<bool> {
        if self.tape_input.connected() {
            Some(self.tape_input.level())
        } else if self.tape.is_playing() || self.tape_release.pending() {
            Some(self.tape.ear_level())
        } else {
            None
        }
    }

    fn current_tstate(&self) -> u32 {
        self.tstate_in_frame()
    }

    fn sync_beeper_level(&mut self, value: u8) {
        let beeper = value & 0x10 != 0;
        if beeper != self.speaker.beeper {
            self.speaker.beeper = beeper;
            self.audio
                .set_level(self.current_tstate(), self.speaker.level());
        }
    }

    fn sync_ear_level(&mut self) {
        let ear = self.current_tape_level().unwrap_or(false);
        if ear != self.speaker.ear {
            self.speaker.ear = ear;
            self.audio
                .set_level(self.current_tstate(), self.speaker.level());
        }
    }
}

impl<M: MemoryBus, V: Variant48kClass> SpectrumDriver for SpectrumMachineCore<M, V> {
    fn frame_timing(&self) -> &FrameTiming {
        &TIMING_48K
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
        // Without the spider, A0 never reaches the ULA's /IOREQ pin, so it
        // treats every I/O cycle as its own when deciding contention.
        let addr = if !V::SPIDER && self.z80.iorq {
            self.z80.addr & !1
        } else {
            self.z80.addr
        };
        self.ula.tick(
            &self.memory,
            addr,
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
        let floating_read = self.z80.iorq
            && self.z80.rd
            && !self.z80.m1
            && self.is_floating_bus_port(self.z80.addr);
        let read_pc = self.z80.regs.pc;
        let read_port = self.z80.addr;
        if floating_read {
            // ULA has ticked on this master edge. Supply its current pins
            // before the CPU can latch them, including after contention.
            self.z80.data_in = self.ula.floating_bus();
        }
        let read_data = self.z80.data_in;
        self.z80.tick();
        if floating_read && !self.z80.iorq {
            self.io_trace.record(read_pc, read_port, read_data, false);
        }
        self.handle_bus();
    }

    #[inline(always)]
    fn feed_irq(&mut self) {
        self.z80.irq = self.ula.interrupt_active();
    }

    #[inline(always)]
    fn on_tstate(&mut self, _position: emu198x_common_sinclair_zx_spectrum::timing::FramePosition) {
        let release_after = TIMING_48K.tstates_per_frame;
        self.tape_release.advance(&mut self.tape, 1, release_after);
        self.recorder.advance(1);
        self.sync_ear_level();
    }

    #[inline(always)]
    fn end_frame_ula(&mut self) {
        self.ula.end_frame();
    }

    #[inline(always)]
    fn on_end_frame(&mut self) {
        self.audio.end_frame(&mut self.audio_frame);
    }
}

impl<M: MemoryBus, V: Variant48kClass> MemoryBus for SpectrumMachineCore<M, V> {
    fn read(&self, addr: u16) -> u8 {
        self.memory.read(addr)
    }

    fn write(&mut self, addr: u16, value: u8) {
        self.memory.write(addr, value);
    }

    fn is_contended(&self, addr: u16) -> bool {
        self.memory.is_contended(addr)
    }

    fn read_screen(&self, addr: u16) -> u8 {
        self.memory.read_screen(addr)
    }
}

// 48 KiB population of each fixed physical board.
impl<V: Variant48kClass> SpectrumMachineCore<Spectrum48kMemory, V> {
    /// Construct this fixed board with the supplied ROM; its ULA is not selectable.
    #[must_use]
    pub fn with_board_rom(rom: [u8; 16 * 1024]) -> Self {
        Self::construct(V::BOARD.ula_family(), Spectrum48kMemory::with_rom(rom))
    }

    /// Validate independent saved identity and the actual fitted memory buffers.
    #[must_use]
    pub fn has_valid_hardware(&self) -> bool {
        self.has_expected_board()
            && self.memory.rom().len() == 16384
            && self.memory.ram().len() == 49152
    }

    /// Creates this fixed board with 48 KiB RAM and deterministic startup state.
    #[must_use]
    pub fn new() -> Self {
        Self::construct(V::BOARD.ula_family(), Spectrum48kMemory::new())
    }

    /// Creates a 48K-class machine for the requested ULA revision.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn with_revision(revision: UlaRevision) -> Self
    where
        V: crate::variant::LegacyUlaSelection,
    {
        Self::with_revision_and_memory(revision, Spectrum48kMemory::new())
    }

    /// Creates a 48K-class machine with the supplied 16 KiB ROM image.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn with_rom(revision: UlaRevision, rom: [u8; 16 * 1024]) -> Self
    where
        V: crate::variant::LegacyUlaSelection,
    {
        Self::with_revision_and_memory(revision, Spectrum48kMemory::with_rom(rom))
    }

    /// Loads a 16 KiB ROM image.
    ///
    /// # Errors
    ///
    /// Returns an error if the ROM is not exactly 16 KiB.
    pub fn load_rom_bytes(&mut self, bytes: &[u8]) -> Result<(), RomImageError> {
        self.memory.load_rom_bytes(bytes)
    }
}

impl<V: Variant48kClass> Default for SpectrumMachineCore<Spectrum48kMemory, V> {
    fn default() -> Self {
        Self::new()
    }
}

// 16 KiB is a RAM population of each fixed physical board.
impl<V: Variant48kClass> SpectrumMachineCore<Spectrum16kMemory, V> {
    /// Construct this fixed board with the supplied ROM; its ULA is not selectable.
    #[must_use]
    pub fn with_board_rom(rom: [u8; 16 * 1024]) -> Self {
        Self::construct(V::BOARD.ula_family(), Spectrum16kMemory::with_rom(rom))
    }

    /// Validate independent saved identity and the actual fitted memory buffers.
    #[must_use]
    pub fn has_valid_hardware(&self) -> bool {
        self.has_expected_board()
            && self.memory.rom().len() == 16384
            && self.memory.ram().len() == 16384
    }

    /// Creates a Ferranti 6C 16K machine (Issue 3+) with deterministic
    /// startup state.
    #[must_use]
    pub fn new() -> Self {
        Self::construct(V::BOARD.ula_family(), Spectrum16kMemory::new())
    }

    /// Creates a 16K machine with the supplied 16 KiB ROM image.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn with_rom(revision: UlaRevision, rom: [u8; 16 * 1024]) -> Self
    where
        V: crate::variant::LegacyUlaSelection,
    {
        Self::with_revision_and_memory(revision, Spectrum16kMemory::with_rom(rom))
    }

    /// Loads a 16 KiB ROM image.
    ///
    /// # Errors
    ///
    /// Returns an error if the ROM is not exactly 16 KiB.
    pub fn load_rom_bytes(&mut self, bytes: &[u8]) -> Result<(), RomImageError> {
        self.memory.load_rom_bytes(bytes)
    }
}

impl<V: Variant48kClass> Default for SpectrumMachineCore<Spectrum16kMemory, V> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #1633: a tape that ends with its input high must not leave the
    /// speaker's EAR input, or port `$FE` bit 6, latched there. FUSE's
    /// `tape_stop_mic_off` releases it one frame after the tape stops.
    #[test]
    fn tape_input_is_released_one_frame_after_the_tape_stops() {
        let idle_fe = Spectrum48k::new().read_fe(0x00FE) & 0x40;
        let mut m = Spectrum48k::new();
        let frame = TIMING_48K.tstates_per_frame;
        m.load_tape_pulses(vec![1_000]);
        m.play_tape();
        m.advance_tstates(1_010);
        assert!(
            m.speaker.ear,
            "the single pulse drained the tape and left the input high"
        );
        let held_fe = m.read_fe(0x00FE) & 0x40;

        m.advance_tstates(frame - 20);
        assert!(
            m.speaker.ear,
            "the input is held for a frame after the stop"
        );
        assert_eq!(
            m.read_fe(0x00FE) & 0x40,
            held_fe,
            "and so is port $FE bit 6"
        );

        m.advance_tstates(20);
        assert!(!m.speaker.ear, "one frame after the stop it is released");
        assert_eq!(
            m.read_fe(0x00FE) & 0x40,
            idle_fe,
            "and port $FE bit 6 reads as it does with no tape"
        );
    }

    /// #1637: port `$FE` bit 6 reads the tape input as it is, 1 while the
    /// input is high and 0 while it is low. The ULA's EAR comparator does
    /// not invert (Smith ch. 20 p. 222; Dickens p. 34). Checked on both
    /// ULA families and with the MIC bit both ways; the ROM loader writes
    /// it set, the speaker bit clear.
    #[test]
    fn port_fe_bit_6_follows_the_tape_input() {
        for revision in [UlaRevision::Ferranti5C, UlaRevision::Ferranti6C] {
            for written in [0x00, 0x08] {
                let mut m = Spectrum48k::with_revision(revision);
                m.write_fe(written);
                m.load_tape_pulses(vec![1_000, 1_000_000]);
                m.play_tape();
                m.advance_tstates(500);
                assert_eq!(
                    m.read_fe(0x00FE) & 0x40,
                    0x00,
                    "{revision:?}, wrote {written:#04x}: the tape is low, so is bit 6"
                );
                m.advance_tstates(1_000);
                assert_eq!(
                    m.read_fe(0x00FE) & 0x40,
                    0x40,
                    "{revision:?}, wrote {written:#04x}: the tape is high, so is bit 6"
                );
            }
        }
    }

    /// #1637: with the speaker bit written high, the tape cannot pull
    /// bit 6 low. Junction A sits at about 3.6 V (Smith Table 20-2), and a
    /// tape signal of about 0.7 V amplitude (p. 222) cannot take it down
    /// to the 0.714 V threshold.
    #[test]
    fn port_fe_bit_6_stays_high_while_the_speaker_bit_is_set() {
        for revision in [UlaRevision::Ferranti5C, UlaRevision::Ferranti6C] {
            for written in [0x10, 0x18] {
                let mut m = Spectrum48k::with_revision(revision);
                m.write_fe(written);
                m.load_tape_pulses(vec![1_000, 1_000_000]);
                m.play_tape();
                m.advance_tstates(500);
                assert_eq!(
                    m.read_fe(0x00FE) & 0x40,
                    0x40,
                    "{revision:?}, wrote {written:#04x}: the tape is low, bit 6 stays high"
                );
                m.advance_tstates(1_000);
                assert_eq!(
                    m.read_fe(0x00FE) & 0x40,
                    0x40,
                    "{revision:?}, wrote {written:#04x}: the tape is high"
                );
            }
        }
    }

    /// #1637: with no tape signal, bit 6 is the ULA's read-back of the
    /// last bits 3 and 4 written. The bias they set at the EAR comparator
    /// crosses its 0.714 V threshold for MIC alone on a 5C ULA (0.728 V,
    /// Issue 2) but not on a 6C (0.652 V, Issue 3): Smith ch. 20,
    /// Table 20-2 and p. 222; Dickens p. 34. A tape that is loaded but not
    /// playing reads the same.
    #[test]
    fn port_fe_bit_6_reads_back_the_last_write_with_no_tape_signal() {
        // (written, Issue 2 / 5C, Issue 3 / 6C)
        let cases = [
            (0x00, 0x00, 0x00),
            (0x08, 0x40, 0x00),
            (0x10, 0x40, 0x40),
            (0x18, 0x40, 0x40),
        ];
        for (written, issue2, issue3) in cases {
            for (revision, expected) in [
                (UlaRevision::Ferranti5C, issue2),
                (UlaRevision::Ferranti6C, issue3),
            ] {
                let mut m = Spectrum48k::with_revision(revision);
                m.write_fe(written);
                assert_eq!(
                    m.read_fe(0x00FE) & 0x40,
                    expected,
                    "{revision:?}, no tape, wrote {written:#04x}"
                );
                m.load_tape_pulses(vec![1_000]);
                m.advance_tstates(2_000);
                assert_eq!(
                    m.read_fe(0x00FE) & 0x40,
                    expected,
                    "{revision:?}, stopped tape, wrote {written:#04x}"
                );
            }
        }
    }

    use crate::variant::Spectrum48kMarker;

    type Spectrum48k = SpectrumMachineCore<Spectrum48kMemory, Spectrum48kMarker>;

    #[derive(Clone, Copy, Debug)]
    struct CpuTraceSample {
        hc: u32,
        addr: u16,
        mreq: bool,
        iorq: bool,
        rd: bool,
        wr: bool,
        m1: bool,
    }

    fn configure_machine_for_timing_test(machine: &mut Spectrum48k, pc: u16) {
        machine.advance_tstates(TIMING_48K.contention_start_tstate);
        machine.z80 = Z80::new();
        machine.z80.regs.pc = pc;
        machine.z80.regs.sp = 0xffff;
    }

    fn trace_until_fetch(
        machine: &mut Spectrum48k,
        fetch_addr: u16,
        max_halfcycles: u32,
    ) -> Vec<CpuTraceSample> {
        let mut trace = Vec::new();

        for _ in 0..max_halfcycles {
            if let Some(sample) = advance_halfcycle_with_trace(machine) {
                trace.push(sample);
                if sample.m1 && sample.addr == fetch_addr {
                    return trace;
                }
            }
        }

        panic!(
            "timed out waiting for opcode fetch at {fetch_addr:#06x}; captured {} CPU samples",
            trace.len()
        );
    }

    fn advance_halfcycle_with_trace(machine: &mut Spectrum48k) -> Option<CpuTraceSample> {
        let mut sample = None;

        if machine.hc & 1 == 0 {
            machine.ula.tick(
                &machine.memory,
                machine.z80.addr,
                machine.z80.mreq,
                machine.z80.iorq,
                machine.z80.rfsh,
                &mut machine.framebuffer,
            );

            if machine.ula.cpu_clock_active() {
                machine.z80.tick();
                machine.handle_bus();
                sample = Some(CpuTraceSample {
                    hc: machine.hc,
                    addr: machine.z80.addr,
                    mreq: machine.z80.mreq,
                    iorq: machine.z80.iorq,
                    rd: machine.z80.rd,
                    wr: machine.z80.wr,
                    m1: machine.z80.m1,
                });
            }

            machine.z80.irq = machine.ula.interrupt_active();

            if machine.hc % 4 == 2 {
                machine
                    .tape_release
                    .advance(&mut machine.tape, 1, TIMING_48K.tstates_per_frame);
                machine.sync_ear_level();
            }
        }

        machine.hc += 1;
        if machine.hc >= TIMING_48K.halfcycles_per_frame {
            machine.end_frame_ula();
            machine.on_end_frame();
            machine.hc -= TIMING_48K.halfcycles_per_frame;
        }

        sample
    }

    #[test]
    fn contended_ram_fetch_inserts_cpu_clock_gaps_during_active_display() {
        let mut contended = Spectrum48k::new();
        configure_machine_for_timing_test(&mut contended, 0x4000);
        for addr in 0x4000..=0x4004 {
            contended.write(addr, 0x00);
        }

        let contended_trace = trace_until_fetch(&mut contended, 0x4004, 2_048);

        let mut uncontended = Spectrum48k::new();
        configure_machine_for_timing_test(&mut uncontended, 0x8000);
        for addr in 0x8000..=0x8004 {
            uncontended.write(addr, 0x00);
        }

        let uncontended_trace = trace_until_fetch(&mut uncontended, 0x8004, 2_048);

        assert!(
            contended_trace
                .windows(2)
                .any(|pair| pair[1].hc.saturating_sub(pair[0].hc) > 2),
            "expected contended instruction fetch to stall the CPU clock"
        );
        assert!(
            uncontended_trace
                .windows(2)
                .all(|pair| pair[1].hc.saturating_sub(pair[0].hc) == 2),
            "expected uncontended instruction fetch to advance on every CPU half-cycle"
        );
    }

    /// Physical counter coordinates, not an instruction-level emulator's
    /// read-port timestamp: C3 gates the four fetches at C=8,10,12,14.
    #[test]
    fn live_bus_follows_counter_bits_across_every_pixel_of_the_frame() {
        let mut machine = Spectrum48k::new();
        for address in 0x4000..0x5b00 {
            machine.write(address, ((address ^ (address >> 8)) & 0x7f) as u8);
        }
        machine.write(0x8000, 0x76);
        machine.z80.regs.pc = 0x8000;
        for y in 0..312u16 {
            for x in 0..448u16 {
                machine.advance_halfcycles(2);
                let expected = if y < 192 && (8..264).contains(&x) && x & 8 != 0 {
                    let column = ((x - 8) / 16) * 2 + ((x & 4) >> 2);
                    let address = if x & 2 == 0 {
                        0x4000 | ((y & 0xc0) << 5) | ((y & 7) << 8) | ((y & 0x38) << 2) | column
                    } else {
                        0x5800 | ((y >> 3) << 5) | column
                    };
                    machine.read(address)
                } else {
                    0xff
                };
                assert_eq!(machine.ula.floating_bus(), expected, "scan={y} counter={x}");
                assert_eq!(
                    machine.io_read(0xffff),
                    expected,
                    "debug read is the live bus"
                );
            }
        }
    }

    #[test]
    fn floating_input_and_trace_take_the_live_byte_at_the_latch() {
        let mut changing_reads = 0;
        let mut stalled_reads = 0;
        for port in [0x00ff, 0x40ff] {
            for arrival in 0..32 {
                let mut machine = Spectrum48k::new();
                for address in 0x4000..0x5b00 {
                    machine.write(address, ((address ^ (address >> 8)) & 0x7f) as u8);
                }
                machine.write(0x8000, 0xed); // IN A,(C)
                machine.write(0x8001, 0x78);
                machine.advance_halfcycles(arrival * 2);
                machine.z80 = Z80::new();
                machine.z80.regs.pc = 0x8000;
                machine.z80.regs.bc = port;
                machine.start_io_trace();
                let mut requested = None;
                let mut finished = false;
                for _ in 0..256 {
                    let was_read = machine.z80.iorq && machine.z80.rd;
                    machine.advance_halfcycles(1);
                    if machine.z80.iorq && machine.z80.rd {
                        requested.get_or_insert(machine.ula.floating_bus());
                        if !machine.ula.cpu_clock_active() {
                            stalled_reads += 1;
                        }
                    }
                    if was_read && !machine.z80.iorq {
                        let expected = machine.ula.floating_bus();
                        changing_reads += usize::from(requested != Some(expected));
                        assert_eq!(
                            machine.z80.regs.a(),
                            expected,
                            "port={port:04x} arrival={arrival}"
                        );
                        let trace = machine.take_io_trace();
                        assert_eq!(trace.len(), 1);
                        assert_eq!(trace[0].value, expected);
                        finished = true;
                        break;
                    }
                }
                assert!(finished, "the IN must complete");
            }
        }
        assert!(changing_reads > 0, "exercise a byte transition during IN");
        assert!(
            stalled_reads > 0,
            "exercise raster progress while the CPU is stalled"
        );
    }

    #[test]
    fn not_taken_djnz_reads_the_displacement_it_discards() {
        let mut machine = Spectrum48k::new();
        configure_machine_for_timing_test(&mut machine, 0x4000);
        machine.z80.regs.set_b(1);
        machine.write(0x4000, 0x10);
        machine.write(0x4001, 0xfd);
        machine.write(0x4002, 0x00);

        let trace = trace_until_fetch(&mut machine, 0x4002, 1024);

        assert!(
            trace.iter().any(|sample| {
                sample.addr == 0x4001 && sample.mreq && sample.rd && !sample.wr && !sample.iorq
            }),
            "expected DJNZ fallthrough to read the displacement address"
        );
        assert!(
            !trace
                .iter()
                .any(|sample| sample.addr == 0x4001 && sample.wr),
            "the displacement cycle is a read, never a write"
        );
    }

    #[test]
    fn not_taken_jr_cc_reads_the_displacement_it_discards() {
        let mut machine = Spectrum48k::new();
        configure_machine_for_timing_test(&mut machine, 0x4000);
        machine.z80.regs.set_f(0x00);
        machine.write(0x4000, 0x28);
        machine.write(0x4001, 0x02);
        machine.write(0x4002, 0x00);

        let trace = trace_until_fetch(&mut machine, 0x4002, 1024);

        assert!(
            trace.iter().any(|sample| {
                sample.addr == 0x4001 && sample.mreq && sample.rd && !sample.wr && !sample.iorq
            }),
            "expected not-taken JR cc to read the displacement address"
        );
        // The byte is fetched and thrown away: PC lands after the
        // displacement rather than at the branch target.
        assert_eq!(
            machine.z80.regs.pc, 0x4002,
            "the fetched displacement must not be applied"
        );
    }

    #[test]
    fn odd_port_outside_kempston_range_reads_floating_bus() {
        // $FFFF has A5 set, so it's outside the Kempston decode mask, so
        // the read falls through to the floating bus regardless of whether
        // a Kempston is attached. At the reset beam position (frame T-state
        // 0, display line 0) advance to bitmap column 0
        // ($4000) once the ULA has fetched it.
        let mut machine = Spectrum48k::new();
        machine.write(0x4000, 0xAB);
        // Counter pixels 8/9 carry the first bitmap byte.
        machine.advance_tstates(5);
        assert_eq!(machine.io_read(0xffff), 0xAB);
    }

    #[test]
    fn unattached_kempston_does_not_claim_port_one_f() {
        // Default state: no Kempston plugged in. A port read at $1F falls
        // through to the floating bus (bitmap column 0 at the reset beam).
        let mut machine = Spectrum48k::new();
        machine.write(0x4000, 0xAB);
        machine.advance_tstates(5);
        assert_eq!(machine.io_read(0x1F), 0xAB);
    }

    #[test]
    fn attached_kempston_returns_state_byte_at_one_f() {
        let mut machine = Spectrum48k::new();
        machine.kempston.attached = true;
        machine.kempston.state = 0b0001_0001; // right + fire
        assert_eq!(machine.io_read(0x1F), 0b0001_0001);
        // Any port with A5=0 and A0=1 mirrors the read.
        assert_eq!(machine.io_read(0x001F), 0b0001_0001);
        assert_eq!(machine.io_read(0xFF1F), 0b0001_0001);
    }

    #[test]
    fn the_kempston_mouse_answers_its_ports_before_the_joystick() {
        let mut machine = Spectrum48k::new();
        machine.kempston.attached = true;
        machine.kempston.state = 0b0001_0000;
        let mouse = machine.kempston_mouse_mut();
        mouse.attached = true;
        mouse.x = 0x40;
        mouse.y = 0x80;
        assert_eq!(machine.io_read(0xFBDF), 0x40);
        assert_eq!(machine.io_read(0xFFDF), 0x80);
        assert_eq!(machine.io_read(0xFADF), 0xFF, "no buttons held");
        // The joystick still answers its own port.
        assert_eq!(machine.io_read(0x001F), 0b0001_0000);
    }

    #[test]
    fn an_unplugged_kempston_mouse_leaves_its_ports_floating() {
        let machine = Spectrum48k::new();
        assert!(machine.is_floating_bus_port(0xFBDF));
    }

    #[test]
    fn kempston_mut_writes_through_to_io_read() {
        let mut machine = Spectrum48k::new();
        machine.kempston_mut().attached = true;
        machine.kempston_mut().state = 0b0000_1000; // up
        assert_eq!(machine.io_read(0x1F), 0b0000_1000);
    }

    /// `Spectrum48k::with_rom` builds a fully-initialised machine
    /// with the supplied ROM image already mapped at $0000-$3FFF.
    /// Avoids the two-step `new()` + `load_rom_bytes` dance for tests
    /// that need ROM-backed setup.
    #[test]
    fn with_rom_constructs_machine_with_rom_mapped() {
        let mut rom = [0u8; 16 * 1024];
        rom[0] = 0xAB;
        rom[0x3FFF] = 0xCD;
        let machine = Spectrum48k::with_rom(UlaRevision::Ferranti6C, rom);
        assert_eq!(machine.read(0x0000), 0xAB);
        assert_eq!(machine.read(0x3FFF), 0xCD);
        // Verify the revision wasn't silently overridden.
        assert_eq!(machine.revision(), UlaRevision::Ferranti6C);
    }

    /// `Spectrum48k::default()` produces the same machine as `new()`.
    /// Locks the trait impl against a regression that would drift
    /// the default revision or memory state.
    #[test]
    fn default_matches_new() {
        let from_new = Spectrum48k::new();
        let from_default: Spectrum48k = Default::default();
        assert_eq!(from_new.revision(), from_default.revision());
        assert_eq!(from_new.border_color(), from_default.border_color());
        assert_eq!(
            from_new.framebuffer().len(),
            from_default.framebuffer().len()
        );
    }

    /// `load_rom_bytes` rejects a ROM image that isn't exactly 16 KiB.
    /// Catches a regression where the size check disappears and we'd
    /// silently truncate / pad — both of which can produce a quiet
    /// boot failure with no diagnostic.
    #[test]
    fn load_rom_bytes_rejects_wrong_size() {
        let mut machine = Spectrum48k::new();
        // Too short.
        assert!(machine.load_rom_bytes(&[0u8; 8 * 1024]).is_err());
        // Too long.
        assert!(machine.load_rom_bytes(&[0u8; 32 * 1024]).is_err());
        // Exact size succeeds.
        assert!(machine.load_rom_bytes(&[0u8; 16 * 1024]).is_ok());
    }

    /// Test-only ULA selection exercises the shared 16 KiB memory composition.
    /// Shipping owners expose only their fixed board constructor.
    #[test]
    fn spectrum_16k_constructors_round_trip() {
        use crate::variant::Spectrum16kMarker;
        type Spectrum16k = SpectrumMachineCore<Spectrum16kMemory, Spectrum16kMarker>;

        let mut rom = [0u8; 16 * 1024];
        rom[0] = 0x55;
        let machine = Spectrum16k::with_rom(UlaRevision::Ferranti5C, rom);
        assert_eq!(machine.read(0x0000), 0x55);
        assert_eq!(machine.revision(), UlaRevision::Ferranti5C);

        // Default::default() uses the fixed test marker's board.
        let defaulted: Spectrum16k = Default::default();
        assert_eq!(defaulted.revision(), UlaRevision::Ferranti6C);
    }

    /// 16K wrapper's `load_rom_bytes` accepts a 16 KiB image and
    /// rejects anything else, same contract as the 48K case.
    #[test]
    fn spectrum_16k_load_rom_bytes_validates_size() {
        use crate::variant::Spectrum16kMarker;
        type Spectrum16k = SpectrumMachineCore<Spectrum16kMemory, Spectrum16kMarker>;
        let mut machine = Spectrum16k::new();
        assert!(machine.load_rom_bytes(&[0u8; 1024]).is_err());
        assert!(machine.load_rom_bytes(&[0u8; 16 * 1024]).is_ok());
    }

    #[test]
    fn audio_sample_rate_matches_constant() {
        let machine = Spectrum48k::new();
        assert_eq!(machine.audio_sample_rate(), AUDIO_SAMPLE_RATE);
    }

    #[test]
    fn frame_position_survives_machine_serialization() {
        let mut machine = Spectrum48k::new();
        machine.advance_halfcycles(137);
        let bytes = serde_json::to_vec(&machine).expect("serialize 48K machine");
        let mut restored: Spectrum48k =
            serde_json::from_slice(&bytes).expect("restore 48K machine");
        restored.restore_volatile_refs();
        assert_eq!(machine.frame_position(), restored.frame_position());
        machine.advance_halfcycles(23);
        restored.advance_halfcycles(23);
        assert_eq!(machine.frame_position(), restored.frame_position());
    }

    #[test]
    fn frame_position_snapshot_round_trip_wraps_cleanly() {
        let mut machine = Spectrum48k::new();
        machine.advance_halfcycles(TIMING_48K.halfcycles_per_frame - 4);
        let bytes = serde_json::to_vec(&machine).expect("serialize near frame boundary");
        let mut restored: Spectrum48k =
            serde_json::from_slice(&bytes).expect("restore near frame boundary");
        restored.restore_volatile_refs();
        machine.advance_halfcycles(9);
        restored.advance_halfcycles(9);
        assert_eq!(machine.frame_position(), restored.frame_position());
        assert_eq!(machine.frame_position().halfcycles(), 5);
    }
}

#[cfg(test)]
mod io_trace_tests {
    use super::*;

    use crate::variant::Spectrum48kMarker;

    type Spectrum48k = SpectrumMachineCore<Spectrum48kMemory, Spectrum48kMarker>;

    /// Every ULA function shares port `$FE`, so a trace is the only way
    /// to tell a border write from a speaker write from a tape write —
    /// `port_read` can only sample, it cannot say what the program did.
    #[test]
    fn tracing_records_ula_writes_with_their_pc() {
        let mut machine = Spectrum48k::new();
        machine.start_io_trace();
        machine.port_write(0x00FE, 0x02);
        machine.port_write(0x00FE, 0x07);
        let events = machine.take_io_trace();
        assert_eq!(events.len(), 2, "both writes recorded");
        assert!(events.iter().all(|e| e.port == 0x00FE && e.write));
        assert_eq!(events[0].value, 0x02);
        assert_eq!(events[1].value, 0x07);
    }

    #[test]
    fn reads_are_recorded_with_the_byte_the_bus_returned() {
        let mut machine = Spectrum48k::new();
        machine.start_io_trace();
        let observed = machine.port_read(0x00FE);
        let events = machine.take_io_trace();
        assert_eq!(events.len(), 1);
        assert!(!events[0].write, "an IN, not an OUT");
        assert_eq!(
            events[0].value, observed,
            "the trace must carry what the bus actually returned"
        );
    }

    #[test]
    fn nothing_is_recorded_until_tracing_starts() {
        let mut machine = Spectrum48k::new();
        machine.port_write(0x00FE, 0x02);
        assert!(machine.take_io_trace().is_empty());
    }

    /// The buffer is host-side and deliberately outside the snapshot.
    #[test]
    fn tracing_does_not_survive_a_snapshot_round_trip() {
        let mut machine = Spectrum48k::new();
        machine.start_io_trace();
        machine.port_write(0x00FE, 0x02);
        let encoded = serde_json::to_vec(&machine).expect("encode");
        let mut restored: Spectrum48k = serde_json::from_slice(&encoded).expect("decode");
        assert!(
            restored.take_io_trace().is_empty(),
            "a saved state carries the machine, not a debugger's buffer"
        );
    }
}

#[cfg(test)]
mod multiface_tests {
    use super::*;

    use crate::variant::Spectrum48kMarker;

    type Spectrum48k = SpectrumMachineCore<Spectrum48kMemory, Spectrum48kMarker>;

    /// A Spectrum ROM that disables interrupts and spins at `$0001`, with
    /// an NMI handler that stores `$A5` at `$8000`. It only runs if the
    /// Multiface fails to page in.
    fn spectrum_rom() -> [u8; 16 * 1024] {
        let mut rom = [0; 16 * 1024];
        rom[..3].copy_from_slice(&[0xF3, 0x18, 0xFE]); // DI; JR $
        rom[0x66..0x6D].copy_from_slice(&[0x3E, 0xA5, 0x32, 0x00, 0x80, 0x18, 0xFE]);
        rom
    }

    /// A stand-in for the Multiface firmware. Its NMI handler stores `$5A`
    /// at `$8000` and in its own RAM at `$2000`, then spins.
    fn multiface_rom() -> Vec<u8> {
        let mut rom = vec![0; 0x2000];
        rom[0x66..0x70].copy_from_slice(&[
            0x3E, 0x5A, // LD A,$5A
            0x32, 0x00, 0x80, // LD ($8000),A
            0x32, 0x00, 0x20, // LD ($2000),A
            0x18, 0xFE, // JR $
        ]);
        rom
    }

    fn machine() -> Spectrum48k {
        let mut m = Spectrum48k::with_rom(UlaRevision::Ferranti6C, spectrum_rom());
        m.attach_multiface(&multiface_rom())
            .expect("an 8 KB ROM attaches");
        m.run_frame();
        m
    }

    #[test]
    fn the_red_button_runs_the_multiface_rom() {
        let mut m = machine();
        assert!(m.press_nmi_button());
        m.run_frame();
        assert!(m.multiface.is_paged());
        assert_eq!(m.memory().read(0x8000), 0x5A, "the Multiface's handler ran");
        assert_eq!(m.multiface.ram()[0], 0x5A, "and wrote its own RAM");
        assert_eq!(m.memory().read(0x2000), 0x00, "which the ROM hides");
    }

    #[test]
    fn without_a_multiface_the_button_does_nothing() {
        let mut m = Spectrum48k::with_rom(UlaRevision::Ferranti6C, spectrum_rom());
        assert!(!m.press_nmi_button());
        m.run_frame();
        assert_eq!(m.memory().read(0x8000), 0x00);
    }

    #[test]
    fn the_ports_page_it_out_and_back_in() {
        let mut m = machine();
        m.press_nmi_button();
        m.run_frame();
        m.port_read(0x003F);
        assert!(!m.multiface.is_paged());
        m.port_read(0x00BF);
        assert!(m.multiface.is_paged());
    }

    #[test]
    fn a_hidden_multiface_still_answers_its_port() {
        let m = machine();
        assert!(!m.is_floating_bus_port(0x00BF));
        assert!(m.is_floating_bus_port(0x00FF));
    }

    #[test]
    fn reset_pages_it_out() {
        let mut m = machine();
        m.press_nmi_button();
        m.run_frame();
        m.reset();
        assert!(!m.multiface.is_paged());
    }
}

#[cfg(test)]
mod interface1_tests {
    use super::*;

    use crate::variant::Spectrum48kMarker;

    type Spectrum48k = SpectrumMachineCore<Spectrum48kMemory, Spectrum48kMarker>;

    /// `DI; RST 8`, then a handler at `$0008` that stores `$A5` at `$8000`
    /// and only runs without the Interface 1, and code at `$0701` that
    /// stores `$77` at `$8001` and spins.
    fn spectrum_rom() -> [u8; 16 * 1024] {
        let mut rom = [0; 16 * 1024];
        rom[..2].copy_from_slice(&[0xF3, 0xCF]);
        rom[0x08..0x0F].copy_from_slice(&[0x3E, 0xA5, 0x32, 0x00, 0x80, 0x18, 0xFE]);
        rom[0x701..0x708].copy_from_slice(&[0x3E, 0x77, 0x32, 0x01, 0x80, 0x18, 0xFE]);
        rom
    }

    /// A stand-in for the shadow ROM: its `$0008` handler stores `$5A` at
    /// `$8000` and jumps to `$0700`, where a `NOP` is the last opcode it
    /// supplies.
    fn interface1_rom() -> Vec<u8> {
        let mut rom = vec![0; 0x2000];
        rom[0x08..0x10].copy_from_slice(&[0x3E, 0x5A, 0x32, 0x00, 0x80, 0xC3, 0x00, 0x07]);
        rom
    }

    #[test]
    fn rst_8_runs_the_shadow_rom_until_0700() {
        let mut m = Spectrum48k::with_rom(UlaRevision::Ferranti6C, spectrum_rom());
        m.attach_interface1(&interface1_rom())
            .expect("an 8 KB ROM attaches");
        m.run_frame();
        assert_eq!(
            m.memory().read(0x8000),
            0x5A,
            "the shadow ROM's handler ran"
        );
        assert_eq!(
            m.memory().read(0x8001),
            0x77,
            "then the Spectrum ROM from $0701"
        );
        assert!(!m.interface1.is_paged());
    }

    #[test]
    fn without_an_interface_1_the_spectrum_rom_handles_rst_8() {
        let mut m = Spectrum48k::with_rom(UlaRevision::Ferranti6C, spectrum_rom());
        m.run_frame();
        assert_eq!(m.memory().read(0x8000), 0xA5);
        assert!(m.is_floating_bus_port(0x00EF));
    }

    #[test]
    fn the_status_port_answers_once_attached() {
        let mut m = Spectrum48k::with_rom(UlaRevision::Ferranti6C, spectrum_rom());
        m.attach_interface1(&interface1_rom())
            .expect("an 8 KB ROM attaches");
        assert!(!m.is_floating_bus_port(0x00EF));
        assert_eq!(m.port_read(0x00EF), 0xE7);
    }
}

#[cfg(test)]
mod divmmc_tests {
    use super::*;

    use crate::variant::Spectrum48kMarker;

    type Spectrum48k = SpectrumMachineCore<Spectrum48kMemory, Spectrum48kMarker>;

    /// A Spectrum ROM whose only code is `DI` at `$0000`. Everything after
    /// it must come from the DivMMC.
    fn spectrum_rom() -> [u8; 16 * 1024] {
        let mut rom = [0; 16 * 1024];
        rom[0] = 0xF3;
        rom
    }

    /// A stand-in for esxDOS. The fetch from `$0000` pages it in, so it
    /// runs from `$0001`: select the card, send CMD0, CMD8, CMD55,
    /// ACMD41 and CMD17 for block 1, skip the R1 and data token, and read
    /// the 512 bytes to `$8000`.
    fn eeprom() -> Vec<u8> {
        let mut eeprom = vec![0xFF; 0x2000];
        let program = [
            0x3E, 0xFE, // LD A,$FE
            0xD3, 0xE7, // OUT ($E7),A: card 0 selected
            0x21, 0x1D, 0x00, // LD HL,commands
            0x01, 0xEB, 0x1E, // LD BC,$1EEB: 30 bytes to the SPI port
            0xED, 0xB3, // OTIR
            0xDB, 0xEB, // IN A,($EB): R1
            0xDB, 0xEB, // IN A,($EB): data token
            0x21, 0x00, 0x80, // LD HL,$8000
            0x01, 0xEB, 0x00, // LD BC,$00EB: 256 bytes
            0xED, 0xB2, // INIR
            0xED, 0xB2, // INIR
            0x18, 0xFE, // JR $
        ];
        eeprom[1..1 + program.len()].copy_from_slice(&program);
        let commands = [
            0x40, 0x00, 0x00, 0x00, 0x00, 0x95, // CMD0
            0x48, 0x00, 0x00, 0x01, 0xAA, 0x87, // CMD8
            0x77, 0x00, 0x00, 0x00, 0x00, 0x01, // CMD55
            0x69, 0x40, 0x00, 0x00, 0x00, 0x01, // ACMD41, HCS
            0x51, 0x00, 0x00, 0x00, 0x01, 0x01, // CMD17, block 1
        ];
        eeprom[0x1D..0x1D + commands.len()].copy_from_slice(&commands);
        eeprom
    }

    fn card() -> Vec<u8> {
        let mut card = vec![0; emu198x_peripheral_sinclair_zx_spectrum_divmmc::SD_IMAGE_UNIT];
        for (i, byte) in card[512..1024].iter_mut().enumerate() {
            *byte = (i as u8) ^ 0x5A;
        }
        card
    }

    #[test]
    fn the_eeprom_reads_a_block_from_the_card() {
        let mut m = Spectrum48k::with_rom(UlaRevision::Ferranti6C, spectrum_rom());
        m.attach_divmmc(&eeprom()).expect("an 8 KB EEPROM attaches");
        m.divmmc.card.insert(card()).expect("512 KB");
        m.run_frame();
        assert!(m.divmmc.is_paged(), "automapped by the fetch from $0000");
        let read: Vec<u8> = (0..512).map(|i| m.memory().read(0x8000 + i)).collect();
        assert_eq!(read, card()[512..1024]);
    }

    #[test]
    fn without_a_divmmc_its_ports_float() {
        let m = Spectrum48k::with_rom(UlaRevision::Ferranti6C, spectrum_rom());
        assert!(m.is_floating_bus_port(0x00EB));
    }

    #[test]
    fn the_write_only_ports_still_float_when_attached() {
        let mut m = Spectrum48k::with_rom(UlaRevision::Ferranti6C, spectrum_rom());
        m.attach_divmmc(&eeprom()).expect("an 8 KB EEPROM attaches");
        assert!(m.is_floating_bus_port(0x00E3));
        assert!(!m.is_floating_bus_port(0x00EB));
    }

    #[test]
    fn reset_pages_it_out() {
        let mut m = Spectrum48k::with_rom(UlaRevision::Ferranti6C, spectrum_rom());
        m.attach_divmmc(&eeprom()).expect("an 8 KB EEPROM attaches");
        m.run_frame();
        m.reset();
        assert!(!m.divmmc.is_paged());
    }
}
