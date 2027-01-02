//! Runtime wrapper around an Amiga machine variant.
//!
//! `AmigaRuntime<M: AmigaMachine>` implements `MachineCore` so the
//! shell can drive any Amiga variant through a common interface. The
//! runtime owns variant-agnostic state (configuration, time, frame counters,
//! audio buffers, RGBA framebuffer, boot heuristic), and delegates
//! per-frame ticking, framebuffer access, audio sampling,
//! and chip-state queries to the machine through the `AmigaMachine`
//! trait.
//!
//! Per-concern siblings — `queries.rs`, `snapshot.rs`, `input.rs` —
//! are also generic over `M` and own the pieces of the surface that
//! don't belong in lifecycle. `variants.rs` carries the trait + the
//! per-variant impls + the public type aliases (`AmigaA500Rev5PalRuntime`).

use common_commodore_amiga::{ParallelPort, PrinterHandshake};
use common_commodore_amiga_ecs::{Configuration as EcsConfiguration, EcsCore};
use emu198x_shell::audio::band_limited::{BandLimitedHistory, BandLimitedStereo, DELAY};

use common_commodore_amiga_aga::{A1200Core, Configuration as A1200Configuration};
use common_commodore_amiga_ecs::{
    AudioControls as EcsAudioControls, PaulaChannel as EcsPaulaChannel,
};
use common_commodore_amiga_ocs::{
    AudioControls, AutoconfigBoard, Configuration as OcsConfiguration, FB_HEIGHT, FB_WIDTH,
    OcsBoard, OcsCore, PaulaChannel, RamConfig,
};
use emu198x_peripheral_commodore_amiga_floppy::MAX_DRIVES;
use emu198x_shell::{
    AudioPacket, CapabilitySet, ControlCommand, FirmwareSet, FramePacket, HostIo, MachineCore,
    MachineError, MachineProfile, MachineTime, MediaKind, MediaSet, ResetKind, RunResult,
    StopReason,
};

use crate::disk_image::{FloppyImage, open_floppy};
use crate::drive_sounds::DriveSounds;
use crate::hard_disk::HDF_SLOT;
use crate::input::apply_input_event;
use crate::live_access::AmigaLiveAccess;
use crate::memory_options::with_a530_ram;
use crate::printer::PrinterOutput;
use crate::snapshot;
use crate::variants::AmigaMachine;
use crate::variants::PCMCIA_SLOT;
use crate::{
    Accelerator, AmigaConfig, ChipsetKind, CpuConfig, ECS_AGA_CHIP_RAM_BYTES,
    FAT_AGNUS_CHIP_RAM_BYTES, FATTER_AGNUS_CHIP_RAM_BYTES, KIB, Model, OCS_AGNUS_CHIP_RAM_BYTES,
    profile_for,
};
use emu198x_shell::display::{Display, NTSC_ACTIVE_LINES, PAL_ACTIVE_LINES, PictureArea};
use motorola_68000::CpuModel;

pub(crate) const KICKSTART_ROM_ID: &str = "commodore-amiga-kickstart-rom";
pub(crate) const A1000_BOOTSTRAP_ROM_ID: &str = "commodore-amiga-a1000-bootstrap-rom";
const VALID_KICKSTART_SIZES: &[usize] = &[256 * 1024, 512 * 1024];
const VALID_A1000_BOOTSTRAP_SIZES: &[usize] = &[64 * 1024];
pub(crate) const AUDIO_SAMPLE_RATE_HZ: u32 = 48_000;
pub(crate) const AUDIO_CHANNELS: u8 = 2;

/// OCS/ECS framebuffer width. Lisa retains twice this many samples.
/// Host integrations use `AmigaLiveAccess::framebuffer_dims` or the generic
/// runtime's `framebuffer_dimensions` for the selected chipset.
pub const DISPLAY_WIDTH: u32 = FB_WIDTH;
/// Machine framebuffer height (= `FB_HEIGHT`).
pub const DISPLAY_HEIGHT: u32 = FB_HEIGHT;

/// Firmware-backed Amiga runtime. Generic over an `M: AmigaMachine`
/// so ECS / AGA / SAGA / Vampire / PiStorm / RTG variants can plug
/// in by adding new `impl AmigaMachine for X` blocks plus a public
/// type alias next to `AmigaA500Rev5PalRuntime` in `variants.rs`.
pub struct AmigaRuntime<M: AmigaMachine> {
    profile: MachineProfile,
    /// Immutable machine-construction intent. Held separately from the
    /// machine snapshot so reset and restore rebuild the same region, RAM,
    /// processor, and accelerator configuration.
    config: AmigaConfig,
    // pub(crate) so the `cpu_trace` sibling module's `tick_traced` can
    // take disjoint field borrows of `machine` (read) and `cpu_trace`
    // (write) in one method — accessor methods would borrow all of
    // `self` and block the split.
    pub(crate) machine: M,
    time: MachineTime,
    firmware_rom: Vec<u8>,
    /// Host bytes last loaded into each drive, DF0 to DF3.
    floppy_bytes: [Option<Vec<u8>>; MAX_DRIVES],
    /// Host write permission associated with each `floppy_bytes` entry.
    /// Meaningful only while that drive contains media; empty drives keep
    /// the canonical `false`.
    floppy_writable: [bool; MAX_DRIVES],
    rgba_framebuffer: Vec<u8>,
    frame_count: u64,
    /// Pixel counts from the most recently emitted frame — drives the
    /// `boot.*` query set.
    non_black_pixels: u32,
    non_white_pixels: u32,
    first_active_row: Option<u32>,
    /// Fractional 48 kHz resampler phase. The source advances once
    /// per machine tick (master/4); audio output itself only changes
    /// on CCK boundaries, but sampling at the finer runtime tick keeps
    /// this phase stable across frame boundaries.
    audio_sample_accumulator: u64,
    /// Pending band-limited output, driven by the existing host phase.
    audio_resampler: BandLimitedStereo,
    /// Last 48 sampled LED controls, aligned with the resampler delay.
    audio_led_history: u64,
    /// Channel output last given to the resampler, if nothing but time has
    /// passed since.
    audio_levels: Option<u64>,
    audio_buffer: Vec<f32>,
    drive_sounds: Option<Box<DriveSounds>>,
    /// The printer in the parallel port. Part of the host's setup, like the
    /// sounds: a saved state doesn't change it.
    printer: Option<PrinterOutput>,
    /// Tick rate in Hz (= 2 × cck_hz). Cached at construction so the
    /// audio resampler doesn't query the machine every tick.
    tick_hz: u64,
    /// Instruction-boundary CPU trace, armed via the MCP `cpu_trace_*`
    /// tools and captured by `tick_traced`. See [`crate::cpu_trace`].
    /// `pub(crate)` for the same disjoint-borrow reason as `machine`.
    pub(crate) cpu_trace: crate::cpu_trace::CpuTrace,
    /// Paula's analog output filter chain (RC low-pass + switchable LED
    /// filter + DC-blocking high-pass), applied to each host sample.
    /// Coefficients come from `model`; signal history is snapshotted.
    audio_filter: crate::audio_filter::AmigaAudioFilter,
    /// Sprite 0's arming count when it last changed, and the frame it changed
    /// on. Lets [`crate::AmigaRuntimeKind::mouse_pointer`] tell a pointer
    /// still on screen from one the guest has taken away. Not saved.
    pub(crate) pointer_seen: std::cell::Cell<(u32, u64)>,
}

// =====================================================================
// Generic methods — work for every `M: AmigaMachine`.
// =====================================================================

impl<M: AmigaMachine> AmigaRuntime<M> {
    /// This runtime's save in the version-68 layout, without the 68000's
    /// prefetch interrupt latch and Paula's IPL stage. Tests compare it with
    /// the original bytes of a migrated save.
    #[doc(hidden)]
    pub fn snapshot_in_v68_layout(&self) -> Result<Vec<u8>, MachineError> {
        snapshot::encode_in_v68_layout(self)
    }

    /// This runtime's save as Emu198x wrote it before version 81, which holds
    /// Denise's unused raster framebuffer. Tests compare it with frozen saves.
    #[doc(hidden)]
    pub fn snapshot_in_v78_layout(&self) -> Result<Vec<u8>, MachineError> {
        snapshot::encode_in_v78_layout(self)
    }

    // The host descriptor and emitted signal describe the same native samples.
    fn output_pixel_clock_hz(&self) -> f64 {
        self.tick_hz as f64 * 2.0 * f64::from(M::CHIPSET_FB_WIDTH) / f64::from(DISPLAY_WIDTH)
    }

    /// Read-only access to the wrapped machine.
    #[must_use]
    pub fn machine(&self) -> &M {
        &self.machine
    }

    /// Mutable access to the wrapped machine. Only for tests /
    /// integrations that need to drive the tick loop directly (e.g.
    /// autoconfig boot tests that run the machine outside `run_until`).
    pub fn machine_mut(&mut self) -> &mut M {
        &mut self.machine
    }

    /// Active model represented by the canonical construction configuration.
    ///
    /// The model selects profile metadata and machine internals including the
    /// chipset stack, video region, processor, RAM defaults, and accelerator.
    #[must_use]
    pub fn model(&self) -> Model {
        self.config.model()
    }

    /// Canonical immutable machine-construction configuration.
    #[must_use]
    pub const fn config(&self) -> AmigaConfig {
        self.config
    }

    /// Complete bounded view of the runtime-owned analog output filter.
    ///
    /// Reading this snapshot does not advance the filter or alter its IIR
    /// history. The effective LED-stage flag includes the machine's current
    /// power-LED line and the A1000's always-on wiring.
    #[must_use]
    pub fn audio_filter_diagnostic_snapshot(
        &self,
    ) -> crate::audio_filter::AmigaAudioFilterDiagnosticSnapshot {
        self.audio_filter
            .diagnostic_snapshot(self.machine.led_filter_engaged())
    }

    /// Native chipset framebuffer dimensions at its retained sample clock.
    #[must_use]
    pub const fn framebuffer_dimensions() -> (u32, u32) {
        (M::CHIPSET_FB_WIDTH, M::CHIPSET_FB_HEIGHT)
    }

    /// Copy the machine's ARGB framebuffer into the RGBA frame
    /// packet buffer the shell expects. ARGB → RGBA is a simple
    /// byte reorder. Side-effect: refreshes the pixel-based boot
    /// heuristic (`non_black_pixels` / `non_white_pixels` /
    /// `first_active_row`) so the next `boot.detected` query reads
    /// consistent values.
    fn update_rgba_framebuffer(&mut self) {
        let fb = self.machine.chipset_framebuffer();
        let expected = (M::CHIPSET_FB_WIDTH * M::CHIPSET_FB_HEIGHT) as usize;
        debug_assert_eq!(fb.len(), expected);
        if self.rgba_framebuffer.len() != expected * 4 {
            self.rgba_framebuffer.resize(expected * 4, 0);
        }

        // Whole pixels, and counts without branches, so that the compiler can
        // convert several at once: this runs over every pixel of every frame.
        const RGB: u32 = 0x00FF_FFFF;
        let mut non_black = 0u32;
        let mut non_white = 0u32;
        let (rgba, _) = self.rgba_framebuffer.as_chunks_mut::<4>();
        for (out, &argb) in rgba.iter_mut().zip(fb) {
            *out = argb.rotate_left(8).to_be_bytes();
            non_black += u32::from(argb & RGB != 0);
            non_white += u32::from(argb & RGB != RGB);
        }

        self.non_black_pixels = non_black;
        self.non_white_pixels = non_white;
        self.first_active_row = fb
            .iter()
            .position(|&argb| argb & RGB != 0)
            .map(|first| first as u32 / M::CHIPSET_FB_WIDTH);
    }

    // -----------------------------------------------------------------
    // pub(crate) accessors for the queries / snapshot sibling modules
    // -----------------------------------------------------------------

    /// Frame counter. Used by the `amiga.machine.frame_count` query
    /// and by the snapshot envelope.
    #[must_use]
    pub(crate) fn frame_count(&self) -> u64 {
        self.frame_count
    }

    /// Non-black pixel count from the most recent frame. Drives the
    /// boot-status heuristic and the snapshot envelope.
    #[must_use]
    pub(crate) fn non_black_pixels(&self) -> u32 {
        self.non_black_pixels
    }

    /// Non-white pixel count from the most recent frame.
    #[must_use]
    pub(crate) fn non_white_pixels(&self) -> u32 {
        self.non_white_pixels
    }

    /// Topmost active scanline from the most recent frame.
    #[must_use]
    pub(crate) fn first_active_row(&self) -> Option<u32> {
        self.first_active_row
    }

    /// Bytes inserted in the drive at `unit` (if any) — used by the
    /// snapshot envelope so a restore can re-mount the same image.
    #[must_use]
    pub(crate) fn floppy_bytes(&self, unit: usize) -> Option<&[u8]> {
        self.floppy_bytes.get(unit)?.as_deref()
    }

    /// Whether the persisted image in the drive at `unit` was mounted
    /// writable.
    #[must_use]
    pub(crate) fn floppy_writable(&self, unit: usize) -> bool {
        self.floppy_writable.get(unit).copied().unwrap_or(false)
    }

    /// The image in the drive at `unit` and its write permission, as a
    /// snapshot or reset carries them: the live image, with completed
    /// guest writes, or else the bytes last loaded.
    pub(crate) fn floppy_media(&self, unit: usize) -> (Option<Vec<u8>>, bool) {
        match self.machine.floppy_image_bytes(unit) {
            Some(bytes) => {
                let writable = self
                    .machine
                    .floppy_image_writable(unit)
                    .unwrap_or_else(|| self.floppy_writable(unit));
                (Some(bytes), writable)
            }
            None => (
                self.floppy_bytes(unit).map(<[u8]>::to_vec),
                self.floppy_writable(unit),
            ),
        }
    }

    /// Fit empty drives so the machine has `count` drives, DF0 included.
    /// A drive already fitted stays, with any disk in it. Kickstart counts
    /// drives at reset, so drives fitted after boot are seen from the
    /// next reset.
    ///
    /// # Errors
    ///
    /// Returns an error when `count` is outside 1 to 4.
    pub fn fit_floppy_drives(&mut self, count: usize) -> Result<(), MachineError> {
        if !(1..=MAX_DRIVES).contains(&count) {
            return Err(MachineError::InvalidRequest {
                reason: format!("an Amiga takes 1 to {MAX_DRIVES} floppy drives, not {count}"),
            });
        }
        for unit in 1..count {
            self.machine.fit_floppy_drive(unit);
        }
        Ok(())
    }

    /// Whether a drive is fitted at `unit` (0 = DF0).
    #[must_use]
    pub fn floppy_drive_fitted(&self, unit: usize) -> bool {
        self.machine.floppy_drive_fitted(unit)
    }

    /// Firmware used to construct this runtime's machine. Snapshot restore
    /// builds its candidate machine from the same immutable image.
    #[must_use]
    pub(crate) fn firmware_rom(&self) -> &[u8] {
        &self.firmware_rom
    }

    /// 48 kHz resampler phase. Held in the snapshot so a restore picks
    /// up sampling at exactly the same fractional offset.
    #[must_use]
    pub(crate) fn audio_sample_accumulator(&self) -> u64 {
        self.audio_sample_accumulator
    }

    pub(crate) fn audio_resampler_history(&self) -> BandLimitedHistory {
        self.audio_resampler.history()
    }

    pub(crate) const fn audio_led_history(&self) -> u64 {
        self.audio_led_history
    }

    pub(crate) fn audio_filter_history(&self) -> crate::audio_filter::AudioFilterHistory {
        self.audio_filter.history()
    }

    /// What an A1000's own filter holds, and `None` on another model.
    pub(crate) fn a1000_filter_history(&self) -> Option<crate::audio_filter::A1000FilterHistory> {
        self.audio_filter.a1000_history()
    }

    pub(crate) fn restore_audio_signal(
        &mut self,
        resampler: BandLimitedStereo,
        led_history: u64,
        filter: crate::audio_filter::AmigaAudioFilter,
    ) {
        self.audio_resampler = resampler;
        self.audio_led_history = led_history;
        self.audio_filter = filter;
    }

    /// Number of interleaved host-audio samples currently buffered.
    #[must_use]
    pub(crate) fn audio_buffer_samples(&self) -> usize {
        self.audio_buffer.len()
    }

    /// Number of bytes in the host-facing RGBA framebuffer mirror.
    #[must_use]
    pub(crate) fn rgba_framebuffer_bytes(&self) -> usize {
        self.rgba_framebuffer.len()
    }

    /// Authoritative machine-tick rate used by the audio resampler.
    #[must_use]
    pub(crate) const fn tick_hz(&self) -> u64 {
        self.tick_hz
    }

    /// Current machine time, exposed by name distinct from the
    /// `MachineCore::time` trait method so internal modules don't have
    /// to import the trait.
    #[must_use]
    pub(crate) const fn time_value(&self) -> MachineTime {
        self.time
    }

    pub(crate) fn set_time(&mut self, time: MachineTime) {
        self.time = time;
    }

    pub(crate) fn set_config(&mut self, config: AmigaConfig) {
        self.config = config;
    }

    /// Replace the live machine after an independently restored candidate has
    /// passed all snapshot validation.
    pub(crate) fn replace_machine(&mut self, mut machine: M) {
        machine.keep_pcmcia_card_from(&mut self.machine);
        self.write_printed();
        self.machine = machine;
    }

    /// Plug in a printer, in place of anything else in the parallel port.
    pub(crate) fn connect_printer(&mut self, output: PrinterOutput) {
        self.disconnect_printer();
        self.printer = Some(output);
        self.plug_printer_in();
    }

    pub(crate) fn disconnect_printer(&mut self) -> Option<PrinterOutput> {
        self.write_printed();
        let output = self.printer.take()?;
        self.machine.change_parallel_port(ParallelPort::unplug);
        Some(output)
    }

    pub(crate) fn printer_error(&self) -> Option<&str> {
        self.printer.as_ref()?.error()
    }

    /// Plug the session's printer, if it has one, into a new machine.
    pub(crate) fn plug_printer_in(&mut self) {
        if let Some(output) = &self.printer {
            let offline = output.error().is_some();
            self.machine.change_parallel_port(|port| {
                port.connect_printer();
                port.set_printer_offline(offline);
            });
        }
    }

    /// The same, part-way through a saved state's handshake.
    pub(crate) fn restore_printer(&mut self, handshake: PrinterHandshake) {
        self.plug_printer_in();
        self.machine
            .change_parallel_port(|port| port.restore_printer_handshake(handshake));
    }

    /// Write out what the printer has printed. If that fails, it goes off line
    /// for the machine to see.
    fn write_printed(&mut self) {
        let Some(output) = &mut self.printer else {
            return;
        };
        let printed = self
            .machine
            .change_parallel_port(ParallelPort::take_printed);
        if !printed.is_empty() && !output.write(&printed) {
            self.machine
                .change_parallel_port(|port| port.set_printer_offline(true));
        }
    }

    pub(crate) fn set_frame_count(&mut self, frame_count: u64) {
        self.frame_count = frame_count;
        self.pointer_seen.set((0, 0));
    }

    pub(crate) fn set_non_black_pixels(&mut self, count: u32) {
        self.non_black_pixels = count;
    }

    pub(crate) fn set_non_white_pixels(&mut self, count: u32) {
        self.non_white_pixels = count;
    }

    pub(crate) fn set_first_active_row(&mut self, row: Option<u32>) {
        self.first_active_row = row;
    }

    pub(crate) fn set_audio_sample_accumulator(&mut self, accum: u64) {
        self.audio_sample_accumulator = accum;
    }

    pub(crate) fn set_floppy_media(&mut self, unit: usize, bytes: Option<Vec<u8>>, writable: bool) {
        if let (Some(slot), Some(flag)) = (
            self.floppy_bytes.get_mut(unit),
            self.floppy_writable.get_mut(unit),
        ) {
            *slot = bytes;
            *flag = writable;
        }
    }

    pub(crate) fn clear_audio_buffer(&mut self) {
        self.audio_buffer.clear();
    }

    /// Rebuild the analog-filter chain with zero history on machine reset.
    pub(crate) fn reset_audio_filter(&mut self) {
        self.audio_filter = crate::audio_filter::AmigaAudioFilter::for_model(self.model());
    }

    #[cfg(test)]
    pub(crate) fn filter_audio_for_test(
        &mut self,
        mut left: f32,
        mut right: f32,
        led_bright: bool,
    ) -> (f32, f32) {
        self.audio_filter.apply(&mut left, &mut right, led_bright);
        (left, right)
    }

    /// Drop instruction trace entries after a successful snapshot restore.
    ///
    /// Trace data is observational runtime state rather than emulated machine
    /// state, so it must not span a restore boundary. Arm state and filters
    /// remain in place for the continuing debug session.
    pub(crate) fn clear_cpu_trace_after_restore(&mut self) {
        self.cpu_trace.clear_on_reset();
    }

    /// Repack the machine's framebuffer into the runtime's RGBA8888
    /// buffer. Called by the snapshot module after a restore so the
    /// next frame draw sees the post-snapshot contents instead of
    /// stale RGB data.
    pub(crate) fn refresh_rgba_framebuffer(&mut self) {
        self.update_rgba_framebuffer();
    }
}

// The tick funnel reads CPU state for the trace, so it needs the
// `AmigaLiveAccess` bound (every concrete Amiga machine satisfies it).
// Kept off the bulk `impl<M: AmigaMachine>` block so the bound doesn't
// cascade onto the query / snapshot siblings.
impl<M: AmigaMachine + AmigaLiveAccess> AmigaRuntime<M> {
    pub(crate) fn parallel_joysticks_fitted(&self) -> bool {
        self.machine.extra_joysticks().parallel.is_some()
    }

    pub(crate) fn controller_ports_empty(&self) -> bool {
        self.machine.pot_charge().pull_ups() == 0
    }

    pub(crate) fn set_controller_ports_empty(&mut self, empty: bool) {
        self.machine.set_controller_ports_empty(empty);
    }

    pub(crate) fn set_parallel_joysticks(&mut self, fitted: bool) {
        if fitted {
            self.disconnect_printer();
        }
        self.machine.set_parallel_joysticks(fitted);
    }

    pub(crate) fn drive_sounds_enabled(&self) -> bool {
        self.drive_sounds.is_some()
    }

    pub(crate) fn set_drive_sounds(&mut self, enabled: bool) {
        if enabled != self.drive_sounds_enabled() {
            self.drive_sounds = enabled.then(Box::default);
            self.sync_drive_sounds();
        }
    }

    fn sync_drive_sounds(&mut self) {
        if let Some(sounds) = &mut self.drive_sounds {
            sounds.sync(self.machine.drives());
        }
    }

    /// Advance the host-audio resampler after one completed Amiga system tick.
    fn sample_audio_after_tick(&mut self) {
        // Observe the same completed-tick level at its original integer phase.
        // Only changed levels add work to the finite correction ring.
        let rate = u64::from(AUDIO_SAMPLE_RATE_HZ);
        debug_assert!(self.tick_hz > rate);
        let levels = Some(self.machine.audio_output_levels());
        if levels != self.audio_levels {
            self.audio_levels = levels;
            let (left, right) = self.machine.mix_audio_stereo();
            self.audio_resampler.observe(
                [f64::from(left), f64::from(right)],
                self.audio_sample_accumulator,
                self.tick_hz,
            );
        }
        self.audio_sample_accumulator += rate;
        if self.audio_sample_accumulator >= self.tick_hz {
            self.audio_sample_accumulator -= self.tick_hz;
            let [left, right] = self.audio_resampler.emit();
            let led_bright = self.audio_led_history & (1 << (DELAY - 1)) != 0;
            self.audio_led_history = ((self.audio_led_history << 1)
                | u64::from(self.machine.led_filter_engaged()))
                & ((1 << DELAY) - 1);
            let (mut left, mut right) = (left as f32, right as f32);
            self.audio_filter.apply(&mut left, &mut right, led_bright);
            if let Some(sounds) = &mut self.drive_sounds {
                let mechanical = sounds.sample(self.machine.drives());
                left += mechanical;
                right += mechanical;
            }
            self.audio_buffer.push(left.clamp(-1.0, 1.0));
            self.audio_buffer.push(right.clamp(-1.0, 1.0));
        }
    }

    fn tick_and_sample_audio(&mut self) {
        // Route through the trace funnel so an armed CPU trace captures
        // every instruction boundary the run loop crosses — same path
        // the per-tick `step` / `run_until_*` tools use.
        self.tick_traced();
        self.sample_audio_after_tick();
    }

    /// Account for complete system ticks crossed by exact CPU stepping.
    ///
    /// A faster CPU can stop part-way through a system tick. Audio and time
    /// account only for complete ticks; the caller refreshes derived display
    /// output once its exact stepping span ends.
    pub(crate) fn account_debug_progress(&mut self, completed_ticks: u64) {
        self.audio_levels = None;
        for _ in 0..completed_ticks {
            self.sample_audio_after_tick();
        }
        self.time = self.time.saturating_add(completed_ticks);
        self.write_printed();
    }
}

impl<M: AmigaMachine + AmigaLiveAccess> AmigaRuntime<M> {
    fn run_window(
        &mut self,
        target: MachineTime,
        one_frame: bool,
        host: &mut HostIo<'_>,
    ) -> Result<RunResult, MachineError> {
        // Host audio controls may have changed since the last window.
        self.audio_levels = None;
        // Apply queued input at the top of the run window. Keyboard,
        // mouse, and joystick are wired through the generic
        // `apply_input_event`; unknown event kinds are silently
        // dropped.
        for event in host.input_events {
            apply_input_event(&mut self.machine, event);
        }

        while self.time < target {
            // Run to the display pipeline's next completed video field. A
            // nominal PAL field is the 142,102-tick long field, but LOF
            // decides each field's length and interlace toggles it, so a
            // field may be one line shorter than the budget.
            // The variant's completed-field projection also holds Agnus's
            // raw increment back while Denise finishes the preceding raster
            // row across horizontal counter wrap.
            let starting_field = self.machine.video_field_count();
            // Read the field being rendered, before Agnus advances LOF at
            // raw wrap. Denise completes its carried final row afterwards.
            let source_field = self.machine.agnus().vbl_count;
            let source_lace = self.machine.agnus().bplcon0 & 4 != 0;
            let source_lof = self.machine.agnus().lof;
            let mut stable_field = self.machine.agnus().vpos == 0;
            let mut field_ticks = 0_u64;
            self.audio_buffer.clear();
            self.machine.set_display_deferral(true);
            // One emulated second is a host safety policy, not a raster length.
            while self.machine.video_field_count() == starting_field
                && (!one_frame || field_ticks < self.tick_hz)
            {
                let agnus = self.machine.agnus();
                if agnus.vbl_count == source_field {
                    stable_field &=
                        (agnus.bplcon0 & 4 != 0) == source_lace && agnus.lof == source_lof;
                }
                self.tick_and_sample_audio();
                field_ticks = field_ticks.saturating_add(1);
            }
            // The completed-field projection advances on the first half of a
            // CCK. Finish the second half before exposing the field so both
            // hires pixels at the display boundary have been processed and
            // the next run starts on a complete CCK boundary.
            self.tick_and_sample_audio();
            field_ticks = field_ticks.saturating_add(1);
            self.machine.set_display_deferral(false);
            let completed = self.machine.video_field_count() != starting_field;
            self.frame_count = self.frame_count.saturating_add(u64::from(completed));
            self.time = self.time.saturating_add(field_ticks);
            self.write_printed();
            self.update_rgba_framebuffer();

            if !one_frame || completed {
                host.frame_sink.push_frame(FramePacket {
                    signal: Some(emu198x_shell::SignalFrame {
                        field: (source_lace && stable_field).then_some(emu198x_shell::VideoField {
                            sequence: source_field,
                            // The board renderer maps long fields to row 0.
                            parity: if source_lof {
                                emu198x_shell::FieldParity::Even
                            } else {
                                emu198x_shell::FieldParity::Odd
                            },
                        }),
                        encoding: emu198x_shell::SignalEncoding::Rgb,
                        timing: emu198x_shell::SignalTiming {
                            pixel_hz: self.output_pixel_clock_hz(),
                            carrier_hz: 0.0,
                            line_pixels: M::CHIPSET_FB_WIDTH,
                            first_pixel: 0,
                            first_line: 0,
                            phase_cycles: 0.0,
                        },
                        codes: &[],
                        levels: &[],
                    }),
                    timestamp: self.time,
                    format: emu198x_shell::PixelFormat::Rgba8888,
                    width: M::CHIPSET_FB_WIDTH,
                    height: M::CHIPSET_FB_HEIGHT,
                    palette: None,
                    pixels: &self.rgba_framebuffer,
                })?;
            }

            host.audio_sink.push_audio(AudioPacket {
                timestamp: self.time,
                sample_rate: AUDIO_SAMPLE_RATE_HZ,
                channels: AUDIO_CHANNELS,
                samples: &self.audio_buffer,
            })?;
            if one_frame {
                return Ok(RunResult::new(
                    self.time,
                    if completed {
                        StopReason::ReachedTarget
                    } else {
                        StopReason::NoFrame
                    },
                ));
            }
        }
        Ok(RunResult::new(self.time, StopReason::ReachedTarget))
    }
}

impl<M: AmigaMachine + AmigaLiveAccess> MachineCore for AmigaRuntime<M> {
    fn profile(&self) -> &MachineProfile {
        &self.profile
    }

    fn time(&self) -> MachineTime {
        self.time
    }

    fn reset(&mut self, _kind: ResetKind) {
        // The variant rebuilds itself in place via `AmigaMachine::
        // rebuild(firmware, config)`. After the new chip stack
        // exists, re-fit the drives, re-mount any cached images, zero
        // the time / frame counters, and refresh the RGBA mirror so the
        // next frame draw sees the post-reset contents.
        let fitted: Vec<usize> = (1..MAX_DRIVES)
            .filter(|&unit| self.machine.floppy_drive_fitted(unit))
            .collect();
        let media: Vec<(Option<Vec<u8>>, bool)> = (0..MAX_DRIVES)
            .map(|unit| self.floppy_media(unit))
            .collect();
        let four_joysticks = self.parallel_joysticks_fitted();
        let ports_empty = self.controller_ports_empty();
        self.write_printed();
        self.machine.rebuild(&self.firmware_rom, self.config);
        self.machine.set_parallel_joysticks(four_joysticks);
        self.plug_printer_in();
        self.machine.set_controller_ports_empty(ports_empty);
        for unit in fitted {
            self.machine.fit_floppy_drive(unit);
        }
        for (unit, (bytes, writable)) in media.into_iter().enumerate() {
            if let Some(bytes) = bytes {
                self.insert_floppy_bytes(unit, &bytes, writable, self.model().is_a1000())
                    .expect("re-mounting a cached floppy image should not fail");
            }
        }
        self.time = MachineTime::default();
        self.frame_count = 0;
        self.pointer_seen.set((0, 0));
        self.audio_sample_accumulator = 0;
        self.audio_resampler = BandLimitedStereo::default();
        self.audio_led_history = 0;
        self.audio_buffer.clear();
        self.reset_audio_filter();
        self.sync_drive_sounds();
        // Drop pre-reset trace entries so they don't bleed into
        // post-reset analysis (arm-state + filter are kept).
        self.cpu_trace.clear_on_reset();
        self.update_rgba_framebuffer();
    }

    fn load_media(&mut self, media: &MediaSet<'_>) -> Result<(), MachineError> {
        for image in &media.images {
            let unit = floppy_unit(image.slot.as_ref())?;
            if image.kind != MediaKind::Disk {
                return Err(MachineError::UnsupportedMediaKind { kind: image.kind });
            }
            // Before execution, preserve the firmware's startup mount policy.
            // A live insertion must leave /DSKCHANGE for the guest to observe;
            // only the drive's selected step pulse acknowledges that change.
            let change_pending = self.time.get() != 0 || self.model().is_a1000();
            self.insert_floppy_bytes(unit, image.bytes, image.writable, change_pending)?;
            if let Some(sounds) = &mut self.drive_sounds {
                sounds.insert(unit);
            }
        }
        Ok(())
    }

    fn export_media(&self, slot: &str, format: &str) -> Result<Vec<u8>, MachineError> {
        if format == "adf" {
            let unit = floppy_unit(slot)?;
            return self
                .floppy_media(unit)
                .0
                .ok_or_else(|| MachineError::InvalidMedia {
                    slot: slot.into(),
                    reason: "there is no disk in the drive".into(),
                });
        }
        if format != "hdf" {
            return Err(MachineError::UnsupportedOperation {
                operation: "export_media: a floppy exports as adf, and an A600 or A1200's hard disk or CompactFlash card as hdf",
            });
        }
        if slot == PCMCIA_SLOT {
            return self
                .machine
                .compact_flash()
                .and_then(|card| card.export())
                .map(<[u8]>::to_vec)
                .ok_or_else(|| MachineError::InvalidMedia {
                    slot: slot.into(),
                    reason:
                        "there is no writable CompactFlash card, or a write to it is in progress"
                            .into(),
                });
        }
        if slot != HDF_SLOT {
            return Err(MachineError::UnknownMediaSlot { slot: slot.into() });
        }
        self.machine
            .export_writable_ide()
            .map(<[u8]>::to_vec)
            .ok_or_else(|| MachineError::InvalidMedia {
                slot: slot.into(),
                reason: "there is no writable hard disk, or a write to it is in progress".into(),
            })
    }

    fn eject_media(&mut self, slot: &str) -> Result<(), MachineError> {
        let unit = floppy_unit(slot)?;
        self.machine.eject_floppy(unit);
        self.set_floppy_media(unit, None, false);
        Ok(())
    }

    fn run_frame(&mut self, host: &mut HostIo<'_>) -> Result<RunResult, MachineError> {
        self.run_window(MachineTime::new(u64::MAX), true, host)
    }

    fn run_until(
        &mut self,
        target: MachineTime,
        host: &mut HostIo<'_>,
    ) -> Result<RunResult, MachineError> {
        self.run_window(target, false, host)
    }

    fn snapshot(&self) -> Result<Vec<u8>, MachineError> {
        snapshot::encode(self)
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<(), MachineError> {
        snapshot::decode(self, bytes)?;
        self.sync_drive_sounds();
        Ok(())
    }

    fn command(&mut self, command: &ControlCommand) -> Result<(), MachineError> {
        Err(MachineError::UnsupportedOperation {
            operation: command.operation_name(),
        })
    }

    fn display(&self) -> Option<Display> {
        let (region, active_lines) = if self.model().is_ntsc() {
            (emu198x_shell::machine::Region::Ntsc, NTSC_ACTIVE_LINES)
        } else {
            (emu198x_shell::machine::Region::Pal, PAL_ACTIVE_LINES)
        };
        Some(Display::Television {
            region,
            pixel_clock_hz: self.output_pixel_clock_hz(),
            // The retained framebuffer contains both interlaced fields.
            lines_per_tv_height: active_lines * 2.0,
        })
    }

    /// The standard 320-pixel display with equal border either side.
    ///
    /// Denise blanks the line from 19 lores pixels past the standard
    /// display's right edge, so that is all the border there is to show on
    /// the right; the left is trimmed to match. The framebuffer itself starts
    /// 22 lores pixels earlier, where tests and saved captures measure from.
    fn picture_area(&self) -> Option<PictureArea> {
        let (width, height) = AmigaLiveAccess::framebuffer_dims(&self.machine);
        let samples_per_lores = width / FRAMEBUFFER_LORES_WIDTH;
        Some(PictureArea {
            x: PICTURE_FIRST_LORES * samples_per_lores,
            y: 0,
            width: PICTURE_LORES_WIDTH * samples_per_lores,
            height,
        })
    }

    fn capabilities(&self) -> CapabilitySet {
        self.profile.capabilities.clone()
    }
}

/// Lores pixels across the framebuffer, whatever its sample rate.
const FRAMEBUFFER_LORES_WIDTH: u32 = 384;
/// First lores pixel of the framebuffer a window and a recording show.
const PICTURE_FIRST_LORES: u32 = 22;
/// Lores pixels they show: the 320 of a standard display, and 19 of border on
/// each side.
const PICTURE_LORES_WIDTH: u32 = 358;

/// Media slot of the drive at `unit`: `floppy-0` (DF0) to `floppy-3` (DF3).
pub(crate) const FLOPPY_SLOTS: [&str; MAX_DRIVES] =
    ["floppy-0", "floppy-1", "floppy-2", "floppy-3"];

/// The drive a media slot names.
fn floppy_unit(slot: &str) -> Result<usize, MachineError> {
    FLOPPY_SLOTS
        .iter()
        .position(|&name| name == slot)
        .ok_or_else(|| MachineError::UnknownMediaSlot {
            slot: slot.to_owned(),
        })
}

/// Generic floppy-bytes insertion. Decodes the ADF or DMS, asks the variant
/// (via `AmigaMachine::insert_floppy`) to mount it with the right
/// disk-change-pending bookkeeping and host write permission, fitting the
/// drive if its position is empty, and caches the ADF bytes for reset and
/// snapshot replay.
impl<M: AmigaMachine> AmigaRuntime<M> {
    fn insert_floppy_bytes(
        &mut self,
        unit: usize,
        bytes: &[u8],
        writable: bool,
        change_pending: bool,
    ) -> Result<(), MachineError> {
        let slot = FLOPPY_SLOTS[unit];
        if bytes.starts_with(b"CAPS") {
            return Err(MachineError::InvalidMedia {
                slot: slot.to_owned(),
                reason: "IPF disk images are not supported yet (identified by CAPS magic)"
                    .to_owned(),
            });
        }
        let FloppyImage { adf, bytes } =
            open_floppy(bytes.to_vec()).map_err(|reason| MachineError::InvalidMedia {
                slot: slot.to_owned(),
                reason,
            })?;
        self.machine
            .insert_floppy(unit, adf, change_pending, writable);
        self.set_floppy_media(unit, Some(bytes), writable);
        Ok(())
    }
}

// =====================================================================
// Fixed OCS-shaped owner construction and audio controls. Board and region
// are supplied by C; optional RAM and add-ons remain runtime configuration.
// =====================================================================

impl<C: OcsConfiguration> AmigaRuntime<OcsCore<C>> {
    /// Construct a runtime from owned model-specific firmware bytes,
    /// using the model's preset RAM layout.
    ///
    /// # Errors
    ///
    /// Returns an error if the firmware size is not valid for the
    /// selected model.
    pub fn new(model: Model, firmware_rom: Vec<u8>) -> Result<Self, MachineError> {
        Self::with_config(model.config(), firmware_rom)
    }

    /// Construct a runtime with an explicit RAM layout, bypassing the
    /// model's preset. Useful for matching custom hardware profiles
    /// (e.g. A500 + custom Zorro-II fast-RAM size) or driving tests
    /// over ranges the enum doesn't cover. The model still determines
    /// the profile metadata (display name, firmware, media slots).
    ///
    /// # Errors
    ///
    /// Returns an error if the ROM size is invalid, the RAM layout is
    /// unsupported, or the selected Agnus cannot address the requested chip
    /// RAM.
    pub fn with_ram_config(
        model: Model,
        firmware_rom: Vec<u8>,
        ram_config: RamConfig,
    ) -> Result<Self, MachineError> {
        Self::with_config(model.config().with_ram(ram_config), firmware_rom)
    }

    /// Construct from a complete canonical configuration.
    pub fn with_config(config: AmigaConfig, firmware_rom: Vec<u8>) -> Result<Self, MachineError> {
        let model = config.model();
        validate_config(config, ChipsetKind::Ocs)?;
        validate_ocs_owner::<C>(model)?;
        validate_firmware_rom(model, &firmware_rom)?;
        let machine = build_amiga_ocs::<C>(config, &firmware_rom);
        let tick_hz = AmigaMachine::cck_hz(&machine).saturating_mul(2);
        let mut runtime = Self {
            profile: profile_for(model),
            config,
            machine,
            time: MachineTime::default(),
            firmware_rom,
            floppy_bytes: [None, None, None, None],
            floppy_writable: [false; MAX_DRIVES],
            rgba_framebuffer: vec![
                0;
                (Self::framebuffer_dimensions().0 * Self::framebuffer_dimensions().1 * 4)
                    as usize
            ],
            frame_count: 0,
            pointer_seen: std::cell::Cell::new((0, 0)),
            non_black_pixels: 0,
            non_white_pixels: 0,
            first_active_row: None,
            audio_sample_accumulator: 0,
            audio_resampler: BandLimitedStereo::default(),
            audio_led_history: 0,
            audio_levels: None,
            drive_sounds: None,
            printer: None,
            audio_buffer: Vec::with_capacity(audio_buffer_capacity_for_frame(tick_hz)),
            tick_hz,
            cpu_trace: crate::cpu_trace::CpuTrace::default(),
            audio_filter: crate::audio_filter::AmigaAudioFilter::for_model(model),
        };
        runtime.update_rgba_framebuffer();
        Ok(runtime)
    }

    /// Construct from the profile's firmware set.
    ///
    /// # Errors
    ///
    /// Returns an error if firmware is missing or invalid.
    pub fn from_firmware(model: Model, firmware: &FirmwareSet<'_>) -> Result<Self, MachineError> {
        let profile = profile_for(model);
        firmware.validate_for_profile(&profile)?;
        let firmware_id = firmware_id_for_model(model);
        let image = firmware
            .bytes(firmware_id)
            .ok_or_else(|| MachineError::MissingFirmware {
                id: firmware_id.to_owned(),
            })?;
        Self::new(model, image.to_vec())
    }

    /// Construct with a zero-filled placeholder model-specific ROM.
    #[must_use]
    pub fn blank() -> Self {
        Self::blank_with_config(default_ocs_model::<C>().config())
            .expect("fixed owner's canonical blank profile")
    }

    /// Construct a blank RAM/add-on profile belonging to this fixed board.
    pub fn blank_with_config(config: AmigaConfig) -> Result<Self, MachineError> {
        Self::with_config(config, blank_firmware_rom(config.model()))
    }

    /// RAM layout currently installed — read back for diagnostics or
    /// for tests asserting a preset was honoured. This is the RAM
    /// portion of the runtime's canonical construction configuration.
    #[must_use]
    pub fn ram_config(&self) -> RamConfig {
        self.config.ram()
    }

    /// Current host-side Paula audio controls. OCS-specific because
    /// `AudioControls` and `PaulaChannel` are defined in the OCS
    /// machine crate; future variants with different audio surfaces
    /// add their own impl block here.
    #[must_use]
    pub fn audio_controls(&self) -> AudioControls {
        self.machine.audio_controls()
    }

    /// Replace all host-side Paula audio controls.
    pub fn set_audio_controls(&mut self, controls: AudioControls) {
        self.machine.set_audio_controls(controls);
    }

    /// Enable or disable one Paula channel in host output.
    pub fn set_audio_channel_enabled(&mut self, channel: PaulaChannel, enabled: bool) {
        self.machine.set_audio_channel_enabled(channel, enabled);
    }

    /// Set one Paula channel's host-side gain.
    pub fn set_audio_channel_gain(&mut self, channel: PaulaChannel, gain: f32) {
        self.machine.set_audio_channel_gain(channel, gain);
    }
}

// =====================================================================
// Fixed ECS construction + audio control surface.
// Parallels the OcsCore block above. A500+ and A600 variants route
// through here; A3000 joins them once Ramsey and Fat Gary are ported.
// =====================================================================

impl<C: EcsConfiguration> AmigaRuntime<EcsCore<C>> {
    /// Construct an ECS runtime from owned firmware bytes, using the
    /// model's preset RAM layout.
    pub fn new(model: Model, firmware_rom: Vec<u8>) -> Result<Self, MachineError> {
        Self::with_config(model.config(), firmware_rom)
    }

    /// Construct an ECS runtime with an explicit RAM layout.
    pub fn with_ram_config(
        model: Model,
        firmware_rom: Vec<u8>,
        ram_config: RamConfig,
    ) -> Result<Self, MachineError> {
        Self::with_config(model.config().with_ram(ram_config), firmware_rom)
    }

    /// Construct an ECS runtime from a complete canonical configuration.
    pub fn with_config(config: AmigaConfig, firmware_rom: Vec<u8>) -> Result<Self, MachineError> {
        let model = config.model();
        validate_config(config, ChipsetKind::Ecs)?;
        if profile_for(model).machine_id.as_str() != C::MACHINE_ID {
            return Err(MachineError::InvalidRequest {
                reason: "selected profile does not match fixed ECS owner".into(),
            });
        }
        validate_firmware_rom(model, &firmware_rom)?;
        let machine = build_amiga_ecs::<C>(config, &firmware_rom);
        let tick_hz = AmigaMachine::cck_hz(&machine).saturating_mul(2);
        let mut runtime = Self {
            profile: profile_for(model),
            config,
            machine,
            time: MachineTime::default(),
            firmware_rom,
            floppy_bytes: [None, None, None, None],
            floppy_writable: [false; MAX_DRIVES],
            rgba_framebuffer: vec![
                0;
                (Self::framebuffer_dimensions().0 * Self::framebuffer_dimensions().1 * 4)
                    as usize
            ],
            frame_count: 0,
            pointer_seen: std::cell::Cell::new((0, 0)),
            non_black_pixels: 0,
            non_white_pixels: 0,
            first_active_row: None,
            audio_sample_accumulator: 0,
            audio_resampler: BandLimitedStereo::default(),
            audio_led_history: 0,
            audio_levels: None,
            drive_sounds: None,
            printer: None,
            audio_buffer: Vec::with_capacity(audio_buffer_capacity_for_frame(tick_hz)),
            tick_hz,
            cpu_trace: crate::cpu_trace::CpuTrace::default(),
            audio_filter: crate::audio_filter::AmigaAudioFilter::for_model(model),
        };
        runtime.update_rgba_framebuffer();
        Ok(runtime)
    }

    /// Construct an ECS runtime from a profile firmware set.
    pub fn from_firmware(model: Model, firmware: &FirmwareSet<'_>) -> Result<Self, MachineError> {
        let profile = profile_for(model);
        firmware.validate_for_profile(&profile)?;
        let firmware_id = firmware_id_for_model(model);
        let image = firmware
            .bytes(firmware_id)
            .ok_or_else(|| MachineError::MissingFirmware {
                id: firmware_id.to_owned(),
            })?;
        Self::new(model, image.to_vec())
    }

    /// Construct an ECS runtime with a zero-filled placeholder ROM.
    #[must_use]
    pub fn blank() -> Self {
        let model = match (C::HAS_GAYLE, C::REGION) {
            (false, common_commodore_amiga_ocs::AgnusRegion::Pal) => Model::A500PlusEcsPal,
            (false, common_commodore_amiga_ocs::AgnusRegion::Ntsc) => Model::A500PlusEcsNtsc,
            (true, common_commodore_amiga_ocs::AgnusRegion::Pal) => Model::A600EcsPal,
            (true, common_commodore_amiga_ocs::AgnusRegion::Ntsc) => Model::A600EcsNtsc,
        };
        Self::new(model, blank_firmware_rom(model))
            .expect("fixed ECS placeholder firmware is valid")
    }

    /// RAM layout currently installed.
    #[must_use]
    pub fn ram_config(&self) -> RamConfig {
        self.config.ram()
    }

    /// Current host-side Paula audio controls. The ECS machine crate
    /// re-exports the same `AudioControls` / `PaulaChannel` types as
    /// OCS via the shared Paula crate, but keeps a local alias so the
    /// two impls don't share a concrete type signature here.
    #[must_use]
    pub fn audio_controls(&self) -> EcsAudioControls {
        self.machine.audio_controls()
    }

    /// Replace all host-side Paula audio controls.
    pub fn set_audio_controls(&mut self, controls: EcsAudioControls) {
        self.machine.set_audio_controls(controls);
    }

    /// Enable or disable one Paula channel in host output.
    pub fn set_audio_channel_enabled(&mut self, channel: EcsPaulaChannel, enabled: bool) {
        self.machine.set_audio_channel_enabled(channel, enabled);
    }

    /// Set one Paula channel's host-side gain.
    pub fn set_audio_channel_gain(&mut self, channel: EcsPaulaChannel, gain: f32) {
        self.machine.set_audio_channel_gain(channel, gain);
    }
}

// =====================================================================
// AmigaA1200-specific construction + audio control surface.
// Parallels the OcsCore / EcsCore blocks above. The A1200 reuses the
// shared Paula 8364, so `AudioControls` / `PaulaChannel` are the same
// OCS-crate types the OCS impl uses.
// =====================================================================

impl<C: A1200Configuration> AmigaRuntime<A1200Core<C>> {
    /// Construct a runtime from owned model-specific firmware bytes,
    /// using the model's preset RAM layout (2 MiB chip for stock
    /// A1200).
    ///
    /// # Errors
    /// Returns an error if the firmware size is not valid for the
    /// selected model (A1200 expects a 512 KiB Kickstart 3.0/3.1).
    pub fn new(model: Model, firmware_rom: Vec<u8>) -> Result<Self, MachineError> {
        Self::with_config(model.config(), firmware_rom)
    }

    /// Construct a runtime with an explicit RAM layout, bypassing the
    /// model's preset. Useful for testing fast-RAM expansion configs
    /// (trapdoor accelerator + fast RAM) without baking those into
    /// the model catalogue.
    ///
    /// # Errors
    /// Returns an error if the ROM size is invalid.
    pub fn with_ram_config(
        model: Model,
        firmware_rom: Vec<u8>,
        ram_config: RamConfig,
    ) -> Result<Self, MachineError> {
        Self::with_config(model.config().with_ram(ram_config), firmware_rom)
    }

    /// Construct an AGA runtime from a complete canonical configuration.
    pub fn with_config(config: AmigaConfig, firmware_rom: Vec<u8>) -> Result<Self, MachineError> {
        let model = config.model();
        validate_config(config, ChipsetKind::Aga)?;
        if model.is_ntsc() != matches!(C::REGION, common_commodore_amiga_ocs::AgnusRegion::Ntsc)
            || profile_for(model).machine_id.as_str() != C::MACHINE_ID
        {
            return Err(MachineError::InvalidRequest {
                reason: "selected profile does not match fixed A1200 owner".into(),
            });
        }
        validate_firmware_rom(model, &firmware_rom)?;
        let machine = build_amiga_a1200::<C>(config, &firmware_rom);
        let tick_hz = AmigaMachine::cck_hz(&machine).saturating_mul(2);
        let mut runtime = Self {
            profile: profile_for(model),
            config,
            machine,
            time: MachineTime::default(),
            firmware_rom,
            floppy_bytes: [None, None, None, None],
            floppy_writable: [false; MAX_DRIVES],
            rgba_framebuffer: vec![
                0;
                (Self::framebuffer_dimensions().0 * Self::framebuffer_dimensions().1 * 4)
                    as usize
            ],
            frame_count: 0,
            pointer_seen: std::cell::Cell::new((0, 0)),
            non_black_pixels: 0,
            non_white_pixels: 0,
            first_active_row: None,
            audio_sample_accumulator: 0,
            audio_resampler: BandLimitedStereo::default(),
            audio_led_history: 0,
            audio_levels: None,
            drive_sounds: None,
            printer: None,
            audio_buffer: Vec::with_capacity(audio_buffer_capacity_for_frame(tick_hz)),
            tick_hz,
            cpu_trace: crate::cpu_trace::CpuTrace::default(),
            audio_filter: crate::audio_filter::AmigaAudioFilter::for_model(model),
        };
        runtime.update_rgba_framebuffer();
        Ok(runtime)
    }

    /// Construct from the profile's firmware set.
    ///
    /// # Errors
    /// Returns an error if firmware is missing or invalid.
    pub fn from_firmware(model: Model, firmware: &FirmwareSet<'_>) -> Result<Self, MachineError> {
        let profile = profile_for(model);
        firmware.validate_for_profile(&profile)?;
        let firmware_id = firmware_id_for_model(model);
        let image = firmware
            .bytes(firmware_id)
            .ok_or_else(|| MachineError::MissingFirmware {
                id: firmware_id.to_owned(),
            })?;
        Self::new(model, image.to_vec())
    }

    /// Construct with a zero-filled placeholder firmware.
    #[must_use]
    pub fn blank() -> Self {
        let model = match C::REGION {
            common_commodore_amiga_ocs::AgnusRegion::Pal => Model::A1200AgaPal,
            common_commodore_amiga_ocs::AgnusRegion::Ntsc => Model::A1200AgaNtsc,
        };
        Self::new(model, blank_firmware_rom(model))
            .expect("fixed A1200 placeholder firmware is valid")
    }

    /// RAM layout currently installed.
    #[must_use]
    pub fn ram_config(&self) -> RamConfig {
        self.config.ram()
    }

    /// Current host-side Paula audio controls.
    #[must_use]
    pub fn audio_controls(&self) -> AudioControls {
        self.machine.audio_controls()
    }

    pub fn set_audio_controls(&mut self, controls: AudioControls) {
        self.machine.set_audio_controls(controls);
    }

    pub fn set_audio_channel_enabled(&mut self, channel: PaulaChannel, enabled: bool) {
        self.machine.set_audio_channel_enabled(channel, enabled);
    }

    pub fn set_audio_channel_gain(&mut self, channel: PaulaChannel, gain: f32) {
        self.machine.set_audio_channel_gain(channel, gain);
    }
}

pub(crate) fn build_amiga_a1200<C: A1200Configuration>(
    config: AmigaConfig,
    firmware_rom: &[u8],
) -> A1200Core<C> {
    A1200Core::<C>::with_ram_config(firmware_rom.to_vec(), config.ram())
}

pub(crate) fn build_amiga_ecs<C: EcsConfiguration>(
    config: AmigaConfig,
    firmware_rom: &[u8],
) -> EcsCore<C> {
    EcsCore::<C>::with_ram_config(firmware_rom.to_vec(), config.ram())
}

pub(crate) fn build_amiga_ocs<C: OcsConfiguration>(
    config: AmigaConfig,
    firmware_rom: &[u8],
) -> OcsCore<C> {
    if let Some(Accelerator::GvpA530(board_config)) = config.accelerator() {
        OcsCore::<C>::with_gvp_a530_config(firmware_rom.to_vec(), config.ram(), board_config)
    } else {
        let mut ram = config.ram();
        if config.has_several_fast_boards() {
            // The core fits one board itself, so fit all of them here.
            ram.fast_kb = 0;
        }
        let mut machine = OcsCore::<C>::with_ram_config(firmware_rom.to_vec(), ram);
        if config.has_several_fast_boards() {
            for size_kb in config.fast_boards_kb() {
                machine.fit_autoconfig_board(AutoconfigBoard::fast_ram(size_kb));
            }
        }
        if config.cpu().model() == CpuModel::M68010 {
            machine.fit_mc68010();
        }
        machine
    }
}
fn validate_ocs_owner<C: OcsConfiguration>(model: Model) -> Result<(), MachineError> {
    let board = match model {
        Model::A1000OcsPal | Model::A1000OcsNtsc => Some(OcsBoard::A1000),
        Model::A500OcsPal
        | Model::A500OcsNtsc
        | Model::A500OcsPalA501
        | Model::A500OcsNtscA501
        | Model::A500OcsPalGvpA530
        | Model::A500OcsNtscGvpA530 => Some(OcsBoard::A500Rev5),
        Model::A500OcsPalMaxed | Model::A500OcsNtscMaxed => Some(OcsBoard::A500Rev6A),
        Model::A2000OcsPal | Model::A2000OcsNtsc => Some(OcsBoard::A2000CrRev6),
        _ => None,
    };
    if board != Some(C::BOARD)
        || model.is_ntsc() != (C::REGION == common_commodore_amiga_ocs::AgnusRegion::Ntsc)
    {
        return Err(MachineError::InvalidRequest {
            reason: format!(
                "profile {model:?} does not match fixed OCS-shaped owner {}",
                C::MACHINE_ID
            ),
        });
    }
    Ok(())
}
fn default_ocs_model<C: OcsConfiguration>() -> Model {
    use common_commodore_amiga_ocs::AgnusRegion::{Ntsc, Pal};
    match (C::BOARD, C::REGION) {
        (OcsBoard::A1000, Pal) => Model::A1000OcsPal,
        (OcsBoard::A1000, Ntsc) => Model::A1000OcsNtsc,
        (OcsBoard::A500Rev5, Pal) => Model::A500OcsPal,
        (OcsBoard::A500Rev5, Ntsc) => Model::A500OcsNtsc,
        (OcsBoard::A500Rev6A, Pal) => Model::A500OcsPalMaxed,
        (OcsBoard::A500Rev6A, Ntsc) => Model::A500OcsNtscMaxed,
        (OcsBoard::A2000CrRev6, Pal) => Model::A2000OcsPal,
        (OcsBoard::A2000CrRev6, Ntsc) => Model::A2000OcsNtsc,
    }
}

/// Validate construction intent before a machine constructor can observe it.
///
/// Custom RAM layouts remain supported. The processor and accelerator stay
/// those of the selected catalogue model, so profile identity cannot silently
/// describe different hardware, except for a processor that fits the
/// model's own socket (see [`is_socket_replacement`]).
pub(crate) fn validate_config(
    config: AmigaConfig,
    expected_chipset: ChipsetKind,
) -> Result<(), MachineError> {
    if config.model().chipset() != expected_chipset {
        return Err(MachineError::InvalidRequest {
            reason: format!(
                "model {:?} uses {:?}, not {:?}",
                config.model(),
                config.model().chipset(),
                expected_chipset
            ),
        });
    }
    if !config.ram().is_valid() {
        return Err(MachineError::InvalidRequest {
            reason: format!("unsupported Amiga RAM layout: {:?}", config.ram()),
        });
    }
    let model = config.model();
    let chip_ram_ceiling = if model.is_a1000() {
        FATTER_AGNUS_CHIP_RAM_BYTES
    } else {
        match expected_chipset {
            ChipsetKind::Ocs if model.uses_fat_agnus_8372a() => FAT_AGNUS_CHIP_RAM_BYTES,
            ChipsetKind::Ocs => OCS_AGNUS_CHIP_RAM_BYTES,
            ChipsetKind::Ecs | ChipsetKind::Aga => ECS_AGA_CHIP_RAM_BYTES,
        }
    };
    let chip_ram_bytes = config.ram().chip_kb as usize * KIB;
    if chip_ram_bytes > chip_ram_ceiling {
        return Err(MachineError::InvalidRequest {
            reason: format!(
                "model {model:?} addresses at most {} KiB chip RAM, not {} KiB",
                chip_ram_ceiling / KIB,
                config.ram().chip_kb
            ),
        });
    }
    let canonical = config.model().config();
    let accelerator_matches = is_same_accelerator(config.accelerator(), canonical.accelerator());
    if accelerator_matches && is_socket_replacement(config.cpu(), canonical.cpu(), expected_chipset)
    {
        return Ok(());
    }
    if config.cpu() != canonical.cpu() || !accelerator_matches {
        return Err(MachineError::InvalidRequest {
            reason: format!(
                "processor or accelerator does not match model {:?}",
                config.model()
            ),
        });
    }
    Ok(())
}

/// Whether `fitted` is the model's own accelerator, whatever RAM is on it.
fn is_same_accelerator(fitted: Option<Accelerator>, stock: Option<Accelerator>) -> bool {
    match (fitted, stock) {
        (Some(Accelerator::GvpA530(fitted)), Some(Accelerator::GvpA530(stock))) => {
            fitted == with_a530_ram(stock, fitted.ram_size())
        }
        (fitted, stock) => fitted == stock,
    }
}

/// Whether `cpu` can replace the model's `stock` processor in its socket.
///
/// The MC68010 is pin-compatible with the MC68000 and runs from the same
/// clock, and owners of the socketed A1000, A500 and A2000 fitted one in its
/// place. The A500+ and A600 runtimes don't offer the swap yet.
fn is_socket_replacement(cpu: CpuConfig, stock: CpuConfig, chipset: ChipsetKind) -> bool {
    chipset == ChipsetKind::Ocs
        && stock.model() == CpuModel::M68000
        && cpu.model() == CpuModel::M68010
        && cpu.clock_hz() == stock.clock_hz()
}

pub(crate) fn firmware_id_for_model(model: Model) -> &'static str {
    if model.is_a1000() {
        A1000_BOOTSTRAP_ROM_ID
    } else {
        KICKSTART_ROM_ID
    }
}

pub(crate) fn blank_standard_kickstart_rom() -> Vec<u8> {
    let mut kickstart = vec![0u8; 256 * 1024];
    kickstart[0] = 0x00;
    kickstart[1] = 0x08;
    kickstart[2] = 0x00;
    kickstart[3] = 0x00;
    kickstart[4] = 0x00;
    kickstart[5] = 0xF8;
    kickstart[6] = 0x00;
    kickstart[7] = 0x08;
    kickstart[8] = 0x60;
    kickstart[9] = 0xFE;
    kickstart
}

pub(crate) fn blank_a1000_bootstrap_rom() -> Vec<u8> {
    let mut rom = vec![0u8; 64 * 1024];
    rom[0] = 0x11;
    rom[1] = 0x11;
    rom[2] = 0x4E;
    rom[3] = 0xF9;
    rom[4] = 0x00;
    rom[5] = 0xF8;
    rom[6] = 0x00;
    rom[7] = 0x08;
    rom[8] = 0x60;
    rom[9] = 0xFE;
    rom
}

fn blank_firmware_rom(model: Model) -> Vec<u8> {
    if model.is_a1000() {
        blank_a1000_bootstrap_rom()
    } else {
        blank_standard_kickstart_rom()
    }
}

fn validate_firmware_rom(model: Model, firmware_rom: &[u8]) -> Result<(), MachineError> {
    let (valid_sizes, firmware_id) = if model.is_a1000() {
        (VALID_A1000_BOOTSTRAP_SIZES, A1000_BOOTSTRAP_ROM_ID)
    } else {
        (VALID_KICKSTART_SIZES, KICKSTART_ROM_ID)
    };
    if valid_sizes.contains(&firmware_rom.len()) {
        return Ok(());
    }
    Err(MachineError::InvalidFirmware {
        id: firmware_id.to_owned(),
        reason: format!(
            "expected one of {:?} bytes, got {}",
            valid_sizes,
            firmware_rom.len()
        ),
    })
}

fn audio_sample_frames_for_ticks(ticks: u64, tick_hz: u64) -> usize {
    if tick_hz == 0 {
        return 0;
    }
    usize::try_from((ticks.saturating_mul(u64::from(AUDIO_SAMPLE_RATE_HZ))) / tick_hz)
        .unwrap_or(usize::MAX)
}

fn audio_buffer_capacity_for_frame(tick_hz: u64) -> usize {
    // An upper bound for one native field at 48 kHz, so the buffer doesn't
    // grow at runtime under either region. The PAL long field (142,102
    // ticks, 49.92 Hz) is the longest fixed-timing field in ticks, and a
    // PAL tick is the slower one, so it bounds NTSC as well.
    audio_sample_frames_for_ticks(crate::A500_PAL_FRAME_TICKS, tick_hz)
        .saturating_add(1)
        .saturating_mul(usize::from(AUDIO_CHANNELS))
}

#[cfg(test)]
#[path = "bandwidth_probe.rs"]
mod bandwidth_probe;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::A500_PAL_CCK_HZ;
    use crate::variants::AmigaRuntimeKind;

    fn pulse_cases<
        M: AmigaMachine + AmigaLiveAccess + common_commodore_amiga::driver::AmigaDriver,
    >(
        mut runtime: AmigaRuntime<M>,
    ) -> (usize, usize) {
        use common_commodore_amiga::driver::AmigaDriver;
        for (offset, value) in [(0xa6, 1000), (0xa8, 64), (0xaa, 0x4040)] {
            AmigaDriver::dispatch_custom_write(runtime.machine_mut(), offset, value);
        }
        let full = runtime.machine.mix_audio_stereo();
        assert!(full.1 > 0.0, "fixture must produce a nonzero held sample");
        let rate = u64::from(AUDIO_SAMPLE_RATE_HZ);
        let hz = runtime.tick_hz;
        let mut failures = 0;
        let mut cases = 0;
        for phase in [0, 1, hz - rate * 3 / 2, hz - rate, hz - rate / 2, hz - 1] {
            runtime.audio_sample_accumulator = phase;
            runtime.audio_resampler = BandLimitedStereo::default();
            runtime.audio_led_history = 0;
            runtime.audio_buffer.clear();
            runtime.reset_audio_filter();
            AmigaDriver::dispatch_custom_write(runtime.machine_mut(), 0xa8, 64);
            runtime.sample_audio_after_tick();
            AmigaDriver::dispatch_custom_write(runtime.machine_mut(), 0xa8, 0);
            while runtime.audio_buffer.len() < 196 {
                runtime.sample_audio_after_tick();
            }
            // Direct continuous-kernel convolution, independently integrated
            // over the pulse. No lookup table, edge ring or phase stepping.
            let mut filter = crate::audio_filter::AmigaAudioFilter::for_model(runtime.model());
            let mut expected = Vec::new();
            for n in 1..=98 {
                let end = f64::from(n) - phase as f64 / hz as f64;
                let weight =
                    super::bandwidth_probe::pulse_weight(end - rate as f64 / hz as f64, end);
                let mut left = (f64::from(full.0) * weight) as f32;
                let mut right = (f64::from(full.1) * weight) as f32;
                filter.apply(&mut left, &mut right, runtime.machine.led_filter_engaged());
                expected.extend([left, right]);
            }
            assert_eq!(runtime.audio_buffer.len(), expected.len());
            assert!(expected.iter().any(|value| value.abs() > 1e-5));
            let worst = runtime
                .audio_buffer
                .iter()
                .zip(&expected)
                .map(|(actual, expected)| (actual - expected).abs())
                .fold(0.0_f32, f32::max);
            println!("pulse,{:?},{phase},max_error,{worst:.10}", runtime.model());
            // The agreed 256-phase linear table approximates the continuous
            // kernel. Require the same 0.1% amplitude accuracy as the spectral
            // controls, relative to this short pulse's peak (not full scale).
            // Exact pulse area is independently checked in the shared helper.
            let peak = expected.iter().map(|v| v.abs()).fold(0.0_f32, f32::max);
            failures += usize::from(worst > peak * 0.001);
            cases += 1;
        }
        (cases, failures)
    }

    #[test]
    fn audio_sampling_preserves_pulses_between_and_across_host_boundaries() {
        let mut cases = 0;
        let mut failures = 0;
        for (count, failed) in [
            pulse_cases(
                crate::AmigaA500Rev5PalRuntime::blank_with_config(Model::A500OcsPal.config())
                    .expect("matching fixed owner"),
            ),
            pulse_cases(
                crate::AmigaA500Rev5NtscRuntime::blank_with_config(Model::A500OcsNtsc.config())
                    .expect("matching fixed owner"),
            ),
            pulse_cases(crate::AmigaA500PlusPalRuntime::blank()),
            pulse_cases(crate::AmigaA500PlusNtscRuntime::blank()),
            pulse_cases(crate::AmigaA1200PalRuntime::blank()),
            pulse_cases(crate::AmigaA1200NtscRuntime::blank()),
        ] {
            cases += count;
            failures += failed;
        }
        assert_eq!(cases, 36);
        assert_eq!(
            failures, 0,
            "lost or misweighted pulse windows across {cases} cases"
        );
    }

    fn replay_audio<
        M: AmigaMachine + AmigaLiveAccess + common_commodore_amiga::driver::AmigaDriver,
    >(
        mut source: AmigaRuntime<M>,
        mut restored: AmigaRuntime<M>,
    ) -> usize {
        use common_commodore_amiga::driver::AmigaDriver;
        for (offset, value) in [
            (0xa6, 8),
            (0xa8, 32),
            (0xaa, 0x40c0),
            (0xb6, 13),
            (0xb8, 63),
            (0xba, 0x2050),
        ] {
            AmigaDriver::dispatch_custom_write(source.machine_mut(), offset, value);
        }
        let mut checkpoints = 0;
        for gap in [1, 2, 147, 148, 299, 300] {
            AmigaDriver::dispatch_custom_write(
                source.machine_mut(),
                0xb8,
                if checkpoints % 2 == 0 { 31 } else { 63 },
            );
            source.machine.cia_a_mut().write(2, 2);
            source
                .machine
                .cia_a_mut()
                .write(0, if checkpoints % 2 == 0 { 0 } else { 2 });
            for _ in 0..gap {
                source.tick_and_sample_audio();
            }
            assert!(
                source
                    .audio_resampler
                    .history()
                    .pending
                    .iter()
                    .flatten()
                    .any(|value| *value != 0.0)
            );
            // A warm destination must not contribute its old signal history.
            let _ = restored.filter_audio_for_test(-0.75, 0.5, true);
            let saved = source.snapshot().expect("save partial audio interval");
            restored
                .restore(&saved)
                .expect("restore partial audio interval");
            assert_eq!(saved, restored.snapshot().expect("save restored interval"));
            source.audio_buffer.clear();
            for tick in 0..20_000 {
                if tick == 7001 {
                    source.machine.cia_a_mut().write(0, 2);
                    restored.machine.cia_a_mut().write(0, 2);
                }
                source.tick_and_sample_audio();
                restored.tick_and_sample_audio();
            }
            assert!(source.audio_buffer.iter().any(|sample| sample.abs() > 1e-5));
            assert_eq!(source.audio_buffer, restored.audio_buffer);
            assert_eq!(
                source.snapshot().expect("continued source"),
                restored.snapshot().expect("continued restore")
            );
            checkpoints += 1;
        }
        // Machine reset must also clear the pending signal and control tails.
        source.reset(ResetKind::Hard);
        assert_eq!(
            source.audio_resampler.history(),
            BandLimitedStereo::default().history()
        );
        assert_eq!(source.audio_led_history, 0);
        checkpoints
    }

    #[test]
    fn audio_sampling_and_filter_history_replay_across_all_chipsets() {
        let mut checkpoints = 0;
        checkpoints += replay_audio(
            crate::AmigaA1000PalRuntime::blank(),
            crate::AmigaA1000PalRuntime::blank(),
        );
        checkpoints += replay_audio(
            crate::AmigaA1000NtscRuntime::blank(),
            crate::AmigaA1000NtscRuntime::blank(),
        );
        checkpoints += replay_audio(
            crate::AmigaA500Rev5PalRuntime::blank(),
            crate::AmigaA500Rev5PalRuntime::blank(),
        );
        checkpoints += replay_audio(
            crate::AmigaA500Rev5NtscRuntime::blank(),
            crate::AmigaA500Rev5NtscRuntime::blank(),
        );
        checkpoints += replay_audio(
            crate::AmigaA500PlusPalRuntime::blank(),
            crate::AmigaA500PlusPalRuntime::blank(),
        );
        checkpoints += replay_audio(
            crate::AmigaA500PlusNtscRuntime::blank(),
            crate::AmigaA500PlusNtscRuntime::blank(),
        );
        checkpoints += replay_audio(
            crate::AmigaA1200PalRuntime::blank(),
            crate::AmigaA1200PalRuntime::blank(),
        );
        checkpoints += replay_audio(
            crate::AmigaA1200NtscRuntime::blank(),
            crate::AmigaA1200NtscRuntime::blank(),
        );
        assert_eq!(checkpoints, 48);
    }

    #[test]
    fn audio_sampling_matches_instruction_boundary_stepping() {
        let mut regular = crate::AmigaA1200PalRuntime::blank();
        use common_commodore_amiga::driver::AmigaDriver;
        for (offset, value) in [(0xa6, 2), (0xa8, 32), (0xaa, 0x40c0)] {
            AmigaDriver::dispatch_custom_write(regular.machine_mut(), offset, value);
        }
        let saved = regular.snapshot().expect("initial audio setup");
        let mut stepped = crate::AmigaA1200PalRuntime::blank();
        stepped.restore(&saved).expect("copy initial setup");
        for _ in 0..2000 {
            regular.tick_and_sample_audio();
        }
        for _ in 0..20_000 {
            if AmigaLiveAccess::tick_count(stepped.machine()) >= 2000 {
                break;
            }
            stepped.advance_to_cpu_boundary_traced();
        }
        assert_eq!(AmigaLiveAccess::tick_count(stepped.machine()), 2000);
        assert!(
            regular
                .audio_buffer
                .iter()
                .any(|sample| sample.abs() > 1e-5)
        );
        assert_eq!(regular.audio_buffer, stepped.audio_buffer);
        assert_eq!(
            regular.audio_resampler.history(),
            stepped.audio_resampler.history()
        );
        assert_eq!(regular.audio_led_history, stepped.audio_led_history);
        assert_eq!(
            regular.audio_sample_accumulator,
            stepped.audio_sample_accumulator
        );
    }

    #[test]
    fn deferred_debug_steps_keep_machine_progress_without_repacking_the_frame() {
        for model in [
            Model::A500OcsPal,
            Model::A600EcsPal,
            Model::A1200AgaPal,
            Model::A500OcsPalGvpA530,
        ] {
            let mut regular = AmigaRuntimeKind::blank(model);
            let mut deferred = AmigaRuntimeKind::blank(model);
            macro_rules! prime_audio {
                ($runtime:expr) => {
                    match $runtime {
                        AmigaRuntimeKind::A1000Pal(inner) => {
                            inner.audio_sample_accumulator =
                                inner.tick_hz - u64::from(AUDIO_SAMPLE_RATE_HZ)
                        }
                        AmigaRuntimeKind::A1000Ntsc(inner) => {
                            inner.audio_sample_accumulator =
                                inner.tick_hz - u64::from(AUDIO_SAMPLE_RATE_HZ)
                        }
                        AmigaRuntimeKind::A500Rev5Pal(inner) => {
                            inner.audio_sample_accumulator =
                                inner.tick_hz - u64::from(AUDIO_SAMPLE_RATE_HZ)
                        }
                        AmigaRuntimeKind::A500Rev5Ntsc(inner) => {
                            inner.audio_sample_accumulator =
                                inner.tick_hz - u64::from(AUDIO_SAMPLE_RATE_HZ)
                        }
                        AmigaRuntimeKind::A500Rev6APal(inner) => {
                            inner.audio_sample_accumulator =
                                inner.tick_hz - u64::from(AUDIO_SAMPLE_RATE_HZ)
                        }
                        AmigaRuntimeKind::A500Rev6ANtsc(inner) => {
                            inner.audio_sample_accumulator =
                                inner.tick_hz - u64::from(AUDIO_SAMPLE_RATE_HZ)
                        }
                        AmigaRuntimeKind::A2000CrRev6Pal(inner) => {
                            inner.audio_sample_accumulator =
                                inner.tick_hz - u64::from(AUDIO_SAMPLE_RATE_HZ)
                        }
                        AmigaRuntimeKind::A2000CrRev6Ntsc(inner) => {
                            inner.audio_sample_accumulator =
                                inner.tick_hz - u64::from(AUDIO_SAMPLE_RATE_HZ)
                        }
                        AmigaRuntimeKind::A500PlusPal(inner) => {
                            inner.audio_sample_accumulator =
                                inner.tick_hz - u64::from(AUDIO_SAMPLE_RATE_HZ)
                        }
                        AmigaRuntimeKind::A500PlusNtsc(inner) => {
                            inner.audio_sample_accumulator =
                                inner.tick_hz - u64::from(AUDIO_SAMPLE_RATE_HZ)
                        }
                        AmigaRuntimeKind::A600Pal(inner) => {
                            inner.audio_sample_accumulator =
                                inner.tick_hz - u64::from(AUDIO_SAMPLE_RATE_HZ)
                        }
                        AmigaRuntimeKind::A600Ntsc(inner) => {
                            inner.audio_sample_accumulator =
                                inner.tick_hz - u64::from(AUDIO_SAMPLE_RATE_HZ)
                        }
                        AmigaRuntimeKind::AgaPal(inner) => {
                            inner.audio_sample_accumulator =
                                inner.tick_hz - u64::from(AUDIO_SAMPLE_RATE_HZ)
                        }
                        AmigaRuntimeKind::AgaNtsc(inner) => {
                            inner.audio_sample_accumulator =
                                inner.tick_hz - u64::from(AUDIO_SAMPLE_RATE_HZ)
                        }
                    }
                };
            }
            prime_audio!(&mut regular);
            prime_audio!(&mut deferred);
            macro_rules! stale_frame {
                ($runtime:expr) => {
                    match $runtime {
                        AmigaRuntimeKind::A1000Pal(inner) => {
                            inner.rgba_framebuffer.fill(0x5a);
                            inner.non_black_pixels = u32::MAX;
                        }
                        AmigaRuntimeKind::A1000Ntsc(inner) => {
                            inner.rgba_framebuffer.fill(0x5a);
                            inner.non_black_pixels = u32::MAX;
                        }
                        AmigaRuntimeKind::A500Rev5Pal(inner) => {
                            inner.rgba_framebuffer.fill(0x5a);
                            inner.non_black_pixels = u32::MAX;
                        }
                        AmigaRuntimeKind::A500Rev5Ntsc(inner) => {
                            inner.rgba_framebuffer.fill(0x5a);
                            inner.non_black_pixels = u32::MAX;
                        }
                        AmigaRuntimeKind::A500Rev6APal(inner) => {
                            inner.rgba_framebuffer.fill(0x5a);
                            inner.non_black_pixels = u32::MAX;
                        }
                        AmigaRuntimeKind::A500Rev6ANtsc(inner) => {
                            inner.rgba_framebuffer.fill(0x5a);
                            inner.non_black_pixels = u32::MAX;
                        }
                        AmigaRuntimeKind::A2000CrRev6Pal(inner) => {
                            inner.rgba_framebuffer.fill(0x5a);
                            inner.non_black_pixels = u32::MAX;
                        }
                        AmigaRuntimeKind::A2000CrRev6Ntsc(inner) => {
                            inner.rgba_framebuffer.fill(0x5a);
                            inner.non_black_pixels = u32::MAX;
                        }
                        AmigaRuntimeKind::A500PlusPal(inner) => {
                            inner.rgba_framebuffer.fill(0x5a);
                            inner.non_black_pixels = u32::MAX;
                        }
                        AmigaRuntimeKind::A500PlusNtsc(inner) => {
                            inner.rgba_framebuffer.fill(0x5a);
                            inner.non_black_pixels = u32::MAX;
                        }
                        AmigaRuntimeKind::A600Pal(inner) => {
                            inner.rgba_framebuffer.fill(0x5a);
                            inner.non_black_pixels = u32::MAX;
                        }
                        AmigaRuntimeKind::A600Ntsc(inner) => {
                            inner.rgba_framebuffer.fill(0x5a);
                            inner.non_black_pixels = u32::MAX;
                        }
                        AmigaRuntimeKind::AgaPal(inner) => {
                            inner.rgba_framebuffer.fill(0x5a);
                            inner.non_black_pixels = u32::MAX;
                        }
                        AmigaRuntimeKind::AgaNtsc(inner) => {
                            inner.rgba_framebuffer.fill(0x5a);
                            inner.non_black_pixels = u32::MAX;
                        }
                    }
                };
            }
            stale_frame!(&mut deferred);
            let starts = deferred.cpu_instruction_starts();
            let time_before = deferred.time().get();
            for _ in 0..8 {
                let regular_ticks = regular
                    .debug_target_mut()
                    .expect("debug target")
                    .step_instruction();
                let deferred_ticks = deferred
                    .debug_target_mut()
                    .expect("debug target")
                    .step_instruction_no_resync();
                assert_eq!(
                    deferred_ticks, regular_ticks,
                    "deferred output must not change machine ticks on {model:?}"
                );
            }
            assert_eq!(deferred.cpu_instruction_starts().wrapping_sub(starts), 8);
            assert!(
                deferred.time().get() > time_before,
                "zero progress cannot pass"
            );
            assert_eq!(deferred.time(), regular.time());
            assert_eq!(deferred.tick_count(), regular.tick_count());
            assert_eq!(
                deferred.debug_target().expect("debug target").cpu_state(),
                regular.debug_target().expect("debug target").cpu_state()
            );
            macro_rules! compare_runtime {
                ($deferred:expr, $regular:expr) => {{
                    let (d, r) = ($deferred, $regular);
                    assert_eq!(d.audio_sample_accumulator, r.audio_sample_accumulator);
                    assert_eq!(d.audio_buffer, r.audio_buffer);
                    assert!(!d.audio_buffer.is_empty(), "audio accounting must run");
                    assert_eq!(
                        d.rgba_framebuffer.first(),
                        Some(&0x5a),
                        "a no-resync span must leave its frame mirror untouched"
                    );
                    assert_eq!(
                        d.non_black_pixels,
                        u32::MAX,
                        "pixel diagnostics must wait for resync"
                    );
                }};
            }
            match (&deferred, &regular) {
                (AmigaRuntimeKind::A1000Pal(d), AmigaRuntimeKind::A1000Pal(r)) => {
                    compare_runtime!(d, r)
                }
                (AmigaRuntimeKind::A1000Ntsc(d), AmigaRuntimeKind::A1000Ntsc(r)) => {
                    compare_runtime!(d, r)
                }
                (AmigaRuntimeKind::A500Rev5Pal(d), AmigaRuntimeKind::A500Rev5Pal(r)) => {
                    compare_runtime!(d, r)
                }
                (AmigaRuntimeKind::A500Rev5Ntsc(d), AmigaRuntimeKind::A500Rev5Ntsc(r)) => {
                    compare_runtime!(d, r)
                }
                (AmigaRuntimeKind::A500Rev6APal(d), AmigaRuntimeKind::A500Rev6APal(r)) => {
                    compare_runtime!(d, r)
                }
                (AmigaRuntimeKind::A500Rev6ANtsc(d), AmigaRuntimeKind::A500Rev6ANtsc(r)) => {
                    compare_runtime!(d, r)
                }
                (AmigaRuntimeKind::A2000CrRev6Pal(d), AmigaRuntimeKind::A2000CrRev6Pal(r)) => {
                    compare_runtime!(d, r)
                }
                (AmigaRuntimeKind::A2000CrRev6Ntsc(d), AmigaRuntimeKind::A2000CrRev6Ntsc(r)) => {
                    compare_runtime!(d, r)
                }
                (AmigaRuntimeKind::A500PlusPal(d), AmigaRuntimeKind::A500PlusPal(r)) => {
                    compare_runtime!(d, r)
                }
                (AmigaRuntimeKind::A500PlusNtsc(d), AmigaRuntimeKind::A500PlusNtsc(r)) => {
                    compare_runtime!(d, r)
                }
                (AmigaRuntimeKind::A600Pal(d), AmigaRuntimeKind::A600Pal(r)) => {
                    compare_runtime!(d, r)
                }
                (AmigaRuntimeKind::A600Ntsc(d), AmigaRuntimeKind::A600Ntsc(r)) => {
                    compare_runtime!(d, r)
                }
                (AmigaRuntimeKind::AgaPal(d), AmigaRuntimeKind::AgaPal(r)) => {
                    compare_runtime!(d, r)
                }
                (AmigaRuntimeKind::AgaNtsc(d), AmigaRuntimeKind::AgaNtsc(r)) => {
                    compare_runtime!(d, r)
                }
                _ => panic!("matching model variants"),
            }
            deferred.debug_target_mut().expect("debug target").resync();
            macro_rules! compare_frame {
                ($deferred:expr, $regular:expr) => {{
                    let (d, r) = ($deferred, $regular);
                    assert_eq!(d.rgba_framebuffer, r.rgba_framebuffer);
                    assert_eq!(d.non_black_pixels, r.non_black_pixels);
                    assert_eq!(d.non_white_pixels, r.non_white_pixels);
                    assert_eq!(d.first_active_row, r.first_active_row);
                }};
            }
            match (&deferred, &regular) {
                (AmigaRuntimeKind::A1000Pal(d), AmigaRuntimeKind::A1000Pal(r)) => {
                    compare_frame!(d, r)
                }
                (AmigaRuntimeKind::A1000Ntsc(d), AmigaRuntimeKind::A1000Ntsc(r)) => {
                    compare_frame!(d, r)
                }
                (AmigaRuntimeKind::A500Rev5Pal(d), AmigaRuntimeKind::A500Rev5Pal(r)) => {
                    compare_frame!(d, r)
                }
                (AmigaRuntimeKind::A500Rev5Ntsc(d), AmigaRuntimeKind::A500Rev5Ntsc(r)) => {
                    compare_frame!(d, r)
                }
                (AmigaRuntimeKind::A500Rev6APal(d), AmigaRuntimeKind::A500Rev6APal(r)) => {
                    compare_frame!(d, r)
                }
                (AmigaRuntimeKind::A500Rev6ANtsc(d), AmigaRuntimeKind::A500Rev6ANtsc(r)) => {
                    compare_frame!(d, r)
                }
                (AmigaRuntimeKind::A2000CrRev6Pal(d), AmigaRuntimeKind::A2000CrRev6Pal(r)) => {
                    compare_frame!(d, r)
                }
                (AmigaRuntimeKind::A2000CrRev6Ntsc(d), AmigaRuntimeKind::A2000CrRev6Ntsc(r)) => {
                    compare_frame!(d, r)
                }
                (AmigaRuntimeKind::A500PlusPal(d), AmigaRuntimeKind::A500PlusPal(r)) => {
                    compare_frame!(d, r)
                }
                (AmigaRuntimeKind::A500PlusNtsc(d), AmigaRuntimeKind::A500PlusNtsc(r)) => {
                    compare_frame!(d, r)
                }
                (AmigaRuntimeKind::A600Pal(d), AmigaRuntimeKind::A600Pal(r)) => {
                    compare_frame!(d, r)
                }
                (AmigaRuntimeKind::A600Ntsc(d), AmigaRuntimeKind::A600Ntsc(r)) => {
                    compare_frame!(d, r)
                }
                (AmigaRuntimeKind::AgaPal(d), AmigaRuntimeKind::AgaPal(r)) => compare_frame!(d, r),
                (AmigaRuntimeKind::AgaNtsc(d), AmigaRuntimeKind::AgaNtsc(r)) => {
                    compare_frame!(d, r)
                }
                _ => panic!("matching model variants"),
            }
        }
    }

    #[test]
    fn bounded_step_accounts_progress_when_stopped_cpu_has_no_next_boundary() {
        let mut rom = blank_standard_kickstart_rom();
        // Reset PC is $F80008. Execute STOP #$2700 there, with interrupts
        // masked, so the following debugger step cannot reach a new boundary.
        rom[8..12].copy_from_slice(&[0x4E, 0x72, 0x27, 0x00]);
        let mut runtime = AmigaRuntimeKind::new(Model::A500OcsPal, rom).expect("test ROM is valid");

        runtime.step_cpu_instruction(1_024);
        let starts_before = runtime.cpu_instruction_starts();
        assert_eq!(starts_before, 1, "the STOP instruction must have started");

        let tick_limit = 32;
        let machine_ticks_before = runtime.tick_count();
        let runtime_time_before = runtime.time().get();
        let AmigaRuntimeKind::A500Rev5Pal(inner) = &mut runtime else {
            panic!("A500 must use the OCS runtime");
        };
        let audio_phase_before = inner.audio_sample_accumulator();
        // Make every cached framebuffer diagnostic deliberately stale. Exact
        // stepping must rebuild them even when the CPU is stopped.
        inner.non_black_pixels = u32::MAX;
        inner.non_white_pixels = u32::MAX;
        inner.first_active_row = Some(u32::MAX);

        let consumed = runtime.step_cpu_instruction(tick_limit);

        assert_eq!(consumed, tick_limit);
        assert_eq!(
            runtime.cpu_instruction_starts(),
            starts_before,
            "an unchanged boundary counter reports that the bounded step did not complete an instruction"
        );
        assert_eq!(
            runtime.tick_count().wrapping_sub(machine_ticks_before),
            tick_limit
        );
        assert_eq!(
            runtime.time().get().wrapping_sub(runtime_time_before),
            tick_limit,
            "bounded stepping must still account for completed machine ticks"
        );

        let AmigaRuntimeKind::A500Rev5Pal(inner) = &runtime else {
            panic!("A500 must use the OCS runtime");
        };
        let tick_hz = A500_PAL_CCK_HZ * 2;
        assert_eq!(
            inner.audio_sample_accumulator(),
            (audio_phase_before + tick_limit * u64::from(AUDIO_SAMPLE_RATE_HZ)) % tick_hz,
            "bounded stepping must advance host-audio phase once per completed tick"
        );

        let framebuffer = inner.machine().denise().framebuffer();
        let expected_non_black = framebuffer
            .iter()
            .filter(|pixel| **pixel & 0x00FF_FFFF != 0)
            .count() as u32;
        let expected_non_white = framebuffer
            .iter()
            .filter(|pixel| **pixel & 0x00FF_FFFF != 0x00FF_FFFF)
            .count() as u32;
        let expected_first_active_row = framebuffer
            .iter()
            .position(|pixel| *pixel & 0x00FF_FFFF != 0)
            .map(|index| index as u32 / DISPLAY_WIDTH);
        assert_eq!(inner.non_black_pixels, expected_non_black);
        assert_eq!(inner.non_white_pixels, expected_non_white);
        assert_eq!(inner.first_active_row, expected_first_active_row);
    }
}
