//! Timex TC2048 — 48K Spectrum-compatible with SCLD video modes.
//!
//! Source references:
//! - the project's local working notes (since retired)
//! - Adapted from `../Emu198x-Older/crates/emu198x-machine-timex-tc2048/src/lib.rs`
//!
//! Hardware:
//! - Z80 @ 3.5 MHz (master / 4) — same as the 48K Ferranti
//! - Timex SCLD (Semi-Custom Logic Device) — same contention as the
//!   48K Ferranti, plus port `$FF` for video mode + interrupt-disable
//! - 16 KB ROM + 48 KB RAM (flat 48K-style memory map)
//! - **No AY chip** — that's TC2068 / TS2068
//! - **Full I/O decoding** (exact low-byte match), unlike the partial
//!   decoding of the stock 48K
//!
//! Hi-res framebuffer width is 704 (vs the standard Spectrum's 352)
//! because the SCLD can output a 512×192 monochrome mode.

pub mod memory;

use emu198x_common_sinclair_zx_spectrum::SpectrumTapePlayer;
use emu198x_common_sinclair_zx_spectrum::audio::{BeeperAudio, SpeakerMixer};
use emu198x_common_sinclair_zx_spectrum::driver::SpectrumDriver;
use emu198x_common_sinclair_zx_spectrum::io_trace::{IoEvent, IoTrace};
use emu198x_common_sinclair_zx_spectrum::memory::MemoryBus;
use emu198x_common_sinclair_zx_spectrum::peripheral::Peripheral;
use emu198x_common_sinclair_zx_spectrum::snapshot::Snapshot;
use emu198x_common_sinclair_zx_spectrum::snapshot::apply_z80_registers;
use emu198x_common_sinclair_zx_spectrum::tape::{StopRelease, TapeBlock, TapePlayer, TapeSpan};
use emu198x_common_sinclair_zx_spectrum::tape_recorder::TapeRecorder;
use emu198x_common_sinclair_zx_spectrum::timing::{SCREEN_HEIGHT, SCREEN_WIDTH_HIRES, TIMING_48K};
use emu198x_common_sinclair_zx_spectrum::ula::Ula;
use emu198x_common_sinclair_zx_spectrum::ula_engine;
use emu198x_peripheral_kempston_sinclair_zx_spectrum_joystick::KempstonJoystick;
use emu198x_timex_scld::TimexScld;
use emu198x_zilog_z80::{BusOp, Z80};

use crate::memory::MemoryTC2048;

const AUDIO_SAMPLE_RATE: u32 = 44_100;

#[derive(serde::Serialize, serde::Deserialize)]
pub struct TimexTC2048 {
    pub z80: Z80,
    /// Host-side capture of `IN`/`OUT` traffic, off unless a debugger
    /// turns it on. Outside the snapshot: a saved state carries the
    /// machine, not what a debugger happened to be collecting.
    #[serde(skip)]
    io_trace: IoTrace,
    pub ula: TimexScld,
    pub memory: MemoryTC2048,
    pub framebuffer: Vec<u8>,
    pub keyboard: [u8; 8],
    /// Kempston Interface joystick. Defaults to unattached.
    pub kempston: KempstonJoystick,
    pub tape: TapePlayer,
    /// Holds the tape input for one frame after playback stops, then
    /// releases it to low, as FUSE's `tape_stop_mic_off` does.
    tape_release: StopRelease,
    /// Captures the MIC line during a SAVE for tape write-back (mirrors the 48K
    /// class). `#[serde(default)]` keeps pre-SAVE snapshots loadable.
    #[serde(default)]
    recorder: TapeRecorder,
    pub audio: BeeperAudio,
    pub audio_frame: Vec<f32>,

    pub(crate) hc: u32,
    speaker: SpeakerMixer,
}

impl TimexTC2048 {
    #[must_use]
    pub fn new() -> Self {
        let cpu_hz = (TIMING_48K.master_hz / u64::from(TIMING_48K.cpu_divisor)) as u32;
        let samples_per_frame = (AUDIO_SAMPLE_RATE / 50) as usize;
        Self {
            z80: Z80::new(),
            io_trace: IoTrace::default(),
            ula: TimexScld::new(),
            memory: MemoryTC2048::new(),
            framebuffer: vec![0u8; SCREEN_WIDTH_HIRES * SCREEN_HEIGHT],
            keyboard: [0xFF; 8],
            kempston: KempstonJoystick::new(),
            tape: TapePlayer::new(),
            tape_release: StopRelease::new(),
            recorder: TapeRecorder::new(),
            audio: BeeperAudio::new(AUDIO_SAMPLE_RATE, TIMING_48K.tstates_per_frame, cpu_hz),
            audio_frame: vec![0.0; samples_per_frame],
            hc: 0,
            speaker: SpeakerMixer::default(),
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

    #[must_use]
    pub fn model_id(&self) -> &'static str {
        "timex-tc2048"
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

    /// Reset the CPU, timing, and audio state. Keeps ROM and RAM intact.
    pub fn reset(&mut self) {
        self.z80 = Z80::new();
        self.hc = 0;
        self.speaker = SpeakerMixer::default();
    }

    /// Reattach `&'static` references that don't survive serde's
    /// `#[serde(skip)]` round-trip, and rehydrate the Z80 walker
    /// sequence. Call once after restoring a postcard snapshot — the
    /// runtime wires this through `after_restore`. The TC2048 runs the
    /// 48K timing config; the SCLD is shared with the NTSC TS2068, so
    /// the config is passed in explicitly.
    pub fn restore_volatile_refs(&mut self) {
        self.z80.rehydrate_walker_sequence();
        self.ula.reattach_config(&ula_engine::CONFIG_TIMEX_PAL);
    }

    /// Apply a parsed `.z80` snapshot. TC2048 shares the 48K's flat
    /// 48K memory layout, so the page-to-base mapping is the standard
    /// 48K convention: 4 → $8000, 5 → $C000, 8 → $4000.
    pub fn apply_snapshot(&mut self, snap: &Snapshot) {
        apply_z80_registers(&mut self.z80, snap);
        self.ula.write_fe(snap.border);
        for (page, data) in &snap.pages {
            let base: u16 = match *page {
                4 => 0x8000,
                5 => 0xC000,
                8 => 0x4000,
                _ => continue,
            };
            for (i, &byte) in data.iter().enumerate() {
                self.memory.write(base.wrapping_add(i as u16), byte);
            }
        }
    }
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
        match self.z80.bus_request() {
            Some(BusOp::MemRead) => self.z80.data_in = self.memory.read(self.z80.addr),
            Some(BusOp::MemWrite) => self.memory.write(self.z80.addr, self.z80.data),
            Some(BusOp::IoRead) => self.z80.data_in = self.io_read(self.z80.addr),
            Some(BusOp::IoWrite) => self.io_write(self.z80.addr, self.z80.data),
            Some(BusOp::IntAck) => self.z80.data_in = 0xFF,
            None => {}
        }
    }

    fn io_read(&mut self, port: u16) -> u8 {
        let value = self.io_read_untraced(port);
        let pc = self.z80.regs.pc;
        self.io_trace.record(pc, port, value, false);
        value
    }

    fn io_read_untraced(&mut self, port: u16) -> u8 {
        // Kempston is a separate add-on board with its own (partial)
        // decoding — the SCLD's full decoding doesn't constrain it.
        if self.kempston.claims_port(port) {
            return self.kempston.read(port);
        }
        // TC2048 uses full low-byte I/O decoding (exact match).
        match port & 0xFF {
            0xFE => {
                let mut val = self.ula.read_fe(port, &self.keyboard);
                if self.tape.is_playing() || self.tape_release.pending() {
                    val = (val & !0x40) | if self.tape.ear_level() { 0x40 } else { 0x00 };
                }
                val
            }
            0xFF => self.ula.read_ff(),
            _ => 0xFF,
        }
    }

    fn io_write(&mut self, port: u16, data: u8) {
        let pc = self.z80.regs.pc;
        self.io_trace.record(pc, port, data, true);
        self.io_write_untraced(port, data);
    }

    fn io_write_untraced(&mut self, port: u16, data: u8) {
        match port & 0xFF {
            0xFE => {
                self.ula.write_fe(data);
                let beeper = data & 0x10 != 0;
                if beeper != self.speaker.beeper {
                    self.speaker.beeper = beeper;
                    let tstate = emu198x_common_sinclair_zx_spectrum::timing::FramePosition::new(
                        self.hc,
                        &TIMING_48K,
                    )
                    .tstate(&TIMING_48K);
                    self.audio.set_level(tstate, self.speaker.level());
                }
                // MIC (bit 3) carries the tape SAVE signal.
                self.recorder.set_mic_level(data & 0x08 != 0);
            }
            0xFF => self.ula.write_ff(data),
            _ => {}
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

    /// Start, or restart, capturing `IN`/`OUT` traffic.
    pub fn start_io_trace(&mut self) {
        self.io_trace.start();
    }

    /// Stop capturing and take the events collected since
    /// [`start_io_trace`](Self::start_io_trace).
    pub fn take_io_trace(&mut self) -> Vec<IoEvent> {
        self.io_trace.take()
    }

    /// Bus-level port read.
    pub fn port_read(&mut self, port: u16) -> u8 {
        self.io_read(port)
    }

    /// Bus-level port write.
    pub fn port_write(&mut self, port: u16, value: u8) {
        self.io_write(port, value);
    }
}

impl Default for TimexTC2048 {
    fn default() -> Self {
        Self::new()
    }
}

impl SpectrumDriver for TimexTC2048 {
    fn frame_timing(&self) -> &emu198x_common_sinclair_zx_spectrum::timing::FrameTiming {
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
        self.z80.tick();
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
        let ear = self.tape_release.input_level(&self.tape);
        if ear != self.speaker.ear {
            self.speaker.ear = ear;
            let tstate = emu198x_common_sinclair_zx_spectrum::timing::FramePosition::new(
                self.hc,
                &TIMING_48K,
            )
            .tstate(&TIMING_48K);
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
        let idle_fe = TimexTC2048::new().port_read(0x00FE) & 0x40;
        let mut m = TimexTC2048::new();
        let frame = TIMING_48K.tstates_per_frame;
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
        check_tape!(TimexTC2048::new());
    }

    /// #1637: with no tape signal, bit 6 reads 1 whatever was written, as
    /// FUSE's `$5F` for the Timex machines has it. A tape that is loaded
    /// but not playing reads the same.
    #[test]
    fn port_fe_bit_6_with_no_tape_signal() {
        // (written to `$FE`, bit 6 read back)
        const IDLE: [(u8, u8); 4] = [(0x00, 0x40), (0x08, 0x40), (0x10, 0x40), (0x18, 0x40)];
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
        check_idle!(TimexTC2048::new());
    }

    #[test]
    fn defaults_are_sane() {
        let m = TimexTC2048::new();
        assert_eq!(m.model_id(), "timex-tc2048");
        assert_eq!(m.framebuffer.len(), SCREEN_WIDTH_HIRES * SCREEN_HEIGHT);
    }

    #[test]
    fn run_frame_returns_to_origin() {
        let mut m = TimexTC2048::new();
        m.run_frame();
        assert_eq!(m.hc, 0);
    }

    #[test]
    fn write_to_port_ff_updates_video_mode() {
        let mut m = TimexTC2048::new();
        m.io_write(0x00FF, 0x02); // hi-colour
        assert_eq!(m.ula.video_mode(), 2);
    }

    #[test]
    fn held_io_write_is_dispatched_once() {
        let mut m = TimexTC2048::new();
        m.z80.addr = 0x00FF;
        m.z80.data = 0x02;
        m.z80.iorq = true;
        m.z80.wr = true;
        m.z80.m1 = false;

        m.handle_bus();
        assert_eq!(m.ula.video_mode(), 2);

        m.z80.data = 0x06;
        m.handle_bus();
        m.handle_bus();
        assert_eq!(m.ula.video_mode(), 2);

        m.z80.iorq = false;
        m.z80.wr = false;
        m.handle_bus();
        m.z80.iorq = true;
        m.z80.wr = true;
        m.handle_bus();
        assert_eq!(m.ula.video_mode(), 6);
    }

    #[test]
    fn audio_controls_passthrough_round_trips() {
        use emu198x_common_sinclair_zx_spectrum::audio::SpeakerChannel;
        let mut m = TimexTC2048::new();
        let initial = m.audio_controls();
        assert!(initial.channel(SpeakerChannel::Speaker).enabled());

        m.set_audio_channel_enabled(SpeakerChannel::Speaker, false);
        m.set_audio_channel_gain(SpeakerChannel::Speaker, 0.25);
        let after = m.audio_controls();
        assert!(!after.channel(SpeakerChannel::Speaker).enabled());
        assert!((after.channel(SpeakerChannel::Speaker).gain() - 0.25).abs() < f32::EPSILON);

        m.set_audio_controls(initial);
        assert!(
            m.audio_controls()
                .channel(SpeakerChannel::Speaker)
                .enabled()
        );
    }
}
