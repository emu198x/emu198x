//! Runtime wrapper for the fresh-workspace NES baseline.

use crate::Nes;
use emu198x_common_nintendo_nes::{ApuChannel, AudioControls, FB_HEIGHT, FB_WIDTH, InputDevices};
use emu198x_nintendo_nes_cartridge::{Fds, Mapper, parse_ines};
use emu198x_shell::{
    AudioPacket, CapabilitySet, ControlCommand, FramePacket, HostIo, MachineCore, MachineError,
    MachineProfile, MachineTime, MediaKind, MediaSet, ResetKind, RunResult, StopReason,
};

use crate::input::apply_input_event;
use crate::snapshot;
use crate::{FDS_BIOS_FIRMWARE_ID, FDS_DISK_SLOT, Model, profile_for};
use emu198x_shell::display::Display;

/// One PPU scanline, in dots — the tolerance `run_until` allows itself
/// when it decides whether another field still fits before the target.
///
/// A field is 341 x 262 = 89,342 dots, except that the pre-render line
/// of an odd frame is one dot short, so the machine alternates 89,342
/// and 89,341. The shell's frame grid is a fixed nominal 89,342, so a
/// short field lands one dot below the target — and a bare
/// `while self.time < target` starts an entire second field to cover
/// that single dot, emitting a second frame with it. A hundred
/// scripted frames recorded a hundred and ninety-one (#1179).
///
/// Undershooting by a dot is far closer to what the caller asked for
/// than overshooting by a whole frame, and the deficit does not
/// accumulate: the next request computes its target from the actual
/// time. The tolerance is a scanline rather than a single dot so that
/// a run covering many fields can absorb the same drift repeatedly.
const RUN_UNTIL_TOLERANCE_DOTS: u64 = 341;

/// The iNES mapper number set aside for the Famicom Disk System. The
/// runtime records it as the loaded board's mapper, which is how a
/// snapshot or a reset tells a disk from a cartridge.
pub const FDS_MAPPER_NUMBER: u16 = 20;

/// The FDS BIOS's size.
const FDS_BIOS_LEN: usize = 8192;

/// NES runtime over the concrete machine crate. Cartridges need no
/// firmware; Famicom Disk System disks need the FDS BIOS.
pub struct NesRuntime {
    model: Model,
    profile: MachineProfile,
    machine: Option<Nes>,
    time: MachineTime,
    cartridge_bytes: Option<Vec<u8>>,
    cartridge_mapper: Option<u16>,
    has_battery: bool,
    fds_bios: Option<Vec<u8>>,
    input_devices: InputDevices,
    rgba_framebuffer: Vec<u8>,
}

impl NesRuntime {
    /// Creates a blank runtime with no cartridge inserted.
    #[must_use]
    pub fn blank(model: Model) -> Self {
        Self {
            model,
            profile: profile_for(model),
            machine: None,
            time: MachineTime::default(),
            cartridge_bytes: None,
            cartridge_mapper: None,
            has_battery: false,
            fds_bios: None,
            input_devices: InputDevices::Controllers,
            rgba_framebuffer: vec![0; (FB_WIDTH * FB_HEIGHT * 4) as usize],
        }
    }

    #[must_use]
    pub const fn model(&self) -> Model {
        self.model
    }

    /// A blank runtime, keeping the FDS BIOS if the firmware set has it.
    pub fn from_firmware(
        model: Model,
        firmware: &emu198x_shell::FirmwareSet<'_>,
    ) -> Result<Self, MachineError> {
        firmware.validate_for_profile(&profile_for(model))?;
        let mut runtime = Self::blank(model);
        if let Some(bios) = firmware.bytes(FDS_BIOS_FIRMWARE_ID) {
            runtime.set_fds_bios(bios.to_vec())?;
        }
        Ok(runtime)
    }

    /// Supply the 8 KiB Famicom Disk System BIOS, which disks boot from.
    ///
    /// # Errors
    ///
    /// [`MachineError::InvalidFirmware`] when the image is not 8 KiB.
    pub fn set_fds_bios(&mut self, bios: Vec<u8>) -> Result<(), MachineError> {
        if bios.len() != FDS_BIOS_LEN {
            return Err(MachineError::InvalidFirmware {
                id: FDS_BIOS_FIRMWARE_ID.to_owned(),
                reason: format!("expected {FDS_BIOS_LEN} bytes, got {}", bios.len()),
            });
        }
        self.fds_bios = Some(bios);
        Ok(())
    }

    /// Whether a Famicom Disk System disk set is loaded.
    #[must_use]
    pub fn has_disk(&self) -> bool {
        self.cartridge_mapper == Some(FDS_MAPPER_NUMBER) && self.machine.is_some()
    }

    /// How many sides the loaded disk set has; 0 with no disk set.
    #[must_use]
    pub fn disk_side_count(&self) -> usize {
        self.machine
            .as_ref()
            .and_then(|machine| machine.mapper().disk_drive())
            .map_or(0, |drive| drive.side_count())
    }

    /// The disk side in the drive, if any.
    #[must_use]
    pub fn inserted_disk_side(&self) -> Option<usize> {
        self.machine
            .as_ref()
            .and_then(|machine| machine.mapper().disk_drive())
            .and_then(|drive| drive.inserted())
    }

    /// Put a disk side in the drive, or take it out with `None`. Games
    /// ask for a side by name on screen; the drive must be empty for a
    /// moment between sides for the BIOS to notice the change.
    pub fn insert_disk_side(&mut self, side: Option<usize>) {
        if let Some(drive) = self
            .machine
            .as_mut()
            .and_then(|machine| machine.mapper_mut().disk_drive_mut())
        {
            match side {
                Some(side) => drive.insert(side),
                None => drive.eject(),
            }
        }
    }

    /// The loaded disk set with everything the program has written to it,
    /// as an `.fds` file in the layout it was loaded from.
    ///
    /// # Errors
    /// Returns `InvalidMedia` when the loaded disk cannot be encoded.
    pub fn disk_image(&self) -> Result<Option<Vec<u8>>, MachineError> {
        self.machine
            .as_ref()
            .and_then(|machine| machine.mapper().disk_drive())
            .map(|drive| drive.image())
            .transpose()
            .map_err(|reason| MachineError::InvalidMedia {
                slot: FDS_DISK_SLOT.to_owned(),
                reason,
            })
    }

    /// What is plugged into the controller ports.
    #[must_use]
    pub fn input_devices(&self) -> InputDevices {
        self.input_devices
    }

    /// Plug in two pads, a pad and a Zapper (port 2), or a Four Score.
    /// The choice survives cartridge changes and resets.
    pub fn set_input_devices(&mut self, devices: InputDevices) {
        self.input_devices = devices;
        if let Some(machine) = self.machine.as_mut() {
            machine.set_input_devices(devices);
        }
    }

    /// Whether the loaded cartridge has battery-backed PRG-RAM — i.e. a
    /// `.sav` sidecar should be loaded on insert and flushed on exit.
    #[must_use]
    pub fn has_battery_backed_ram(&self) -> bool {
        self.has_battery && self.machine.is_some()
    }

    /// Battery-backed PRG-RAM to persist to a `.sav`, or `None` when the
    /// cartridge has no battery RAM (so nothing is written).
    #[must_use]
    pub fn cartridge_ram(&self) -> Option<&[u8]> {
        if !self.has_battery {
            return None;
        }
        let ram = self.machine.as_ref()?.mapper().save_ram();
        (!ram.is_empty()).then_some(ram)
    }

    /// Restore a loaded `.sav` into the cartridge's battery PRG-RAM. A
    /// no-op for non-battery cartridges; oversized/short sidecars are
    /// truncated by the mapper rather than rejected.
    pub fn restore_cartridge_ram(&mut self, bytes: &[u8]) -> Result<(), MachineError> {
        if self.has_battery
            && let Some(machine) = self.machine.as_mut()
        {
            machine.mapper_mut().restore_save_ram(bytes);
        }
        Ok(())
    }

    /// Returns the wrapped NES machine when a cartridge is loaded.
    #[must_use]
    pub fn machine(&self) -> Option<&Nes> {
        self.machine.as_ref()
    }

    /// Returns the wrapped NES machine mutably when a cartridge is loaded.
    pub fn machine_mut(&mut self) -> Option<&mut Nes> {
        self.machine.as_mut()
    }

    /// Current host-side APU audio controls, if a cartridge is loaded.
    #[must_use]
    pub fn audio_controls(&self) -> Option<AudioControls> {
        self.machine.as_ref().map(Nes::audio_controls)
    }

    /// Replace all host-side APU audio controls when a cartridge is loaded.
    pub fn set_audio_controls(&mut self, controls: AudioControls) {
        if let Some(machine) = self.machine.as_mut() {
            machine.set_audio_controls(controls);
        }
    }

    /// Enable or disable one APU channel in the host mixer.
    pub fn set_audio_channel_enabled(&mut self, channel: ApuChannel, enabled: bool) {
        if let Some(machine) = self.machine.as_mut() {
            machine.set_audio_channel_enabled(channel, enabled);
        }
    }

    /// Set one APU channel's host mixer gain.
    pub fn set_audio_channel_gain(&mut self, channel: ApuChannel, gain: f32) {
        if let Some(machine) = self.machine.as_mut() {
            machine.set_audio_channel_gain(channel, gain);
        }
    }

    /// Cartridge mapper id (iNES header value) when a cartridge is
    /// loaded. Used by the query module for the `cartridge.mapper()` and
    /// `mapper.mapper_number` paths, plus the snapshot envelope.
    #[must_use]
    pub fn cartridge_mapper(&self) -> Option<u16> {
        self.cartridge_mapper
    }

    /// Raw cartridge image bytes. Used by the snapshot module to
    /// preserve the loaded cartridge across save/restore.
    #[must_use]
    pub(crate) fn cartridge_bytes(&self) -> Option<&[u8]> {
        self.cartridge_bytes.as_deref()
    }

    pub(crate) fn set_time(&mut self, time: MachineTime) {
        self.time = time;
    }

    pub(crate) fn set_cartridge_bytes(&mut self, bytes: Option<Vec<u8>>) {
        self.cartridge_bytes = bytes;
    }

    pub(crate) fn set_cartridge_mapper(&mut self, mapper: Option<u16>) {
        self.cartridge_mapper = mapper;
    }

    pub(crate) fn set_machine(&mut self, machine: Option<Nes>) {
        self.has_battery = machine.is_some()
            && self
                .cartridge_bytes
                .as_deref()
                .and_then(|bytes| parse_ines(bytes).ok())
                .is_some_and(|parsed| parsed.header.has_battery);
        if let Some(machine) = &machine {
            self.input_devices = machine.input_devices();
            // A restored FDS adapter already carries its BIOS. Derive the
            // reset cache from the bytes visible to its CPU, not host firmware.
            if machine.mapper().disk_drive().is_some() {
                self.fds_bios = Some(
                    (0xe000..=0xffff)
                        .map(|addr| machine.mapper().cpu_read(addr))
                        .collect(),
                );
            }
        }
        self.machine = machine;
    }

    /// Repack the machine's framebuffer into the runtime's RGBA8888
    /// host buffer; called after restore so the next frame draw sees
    /// the post-snapshot contents instead of zeros.
    pub(crate) fn refresh_rgba_framebuffer(&mut self) {
        self.update_rgba_framebuffer();
    }

    fn load_cartridge_bytes(&mut self, slot: &str, bytes: &[u8]) -> Result<(), MachineError> {
        let parsed = parse_ines(bytes).map_err(|reason| MachineError::InvalidMedia {
            slot: slot.to_owned(),
            reason,
        })?;

        self.has_battery = parsed.header.has_battery;
        let mut machine = Nes::new_with_region(parsed.mapper, self.model.machine_region());
        machine.set_input_devices(self.input_devices);
        self.machine = Some(machine);
        self.cartridge_bytes = Some(bytes.to_vec());
        self.cartridge_mapper = Some(parsed.header.mapper_number);
        self.time = MachineTime::default();
        self.rgba_framebuffer.fill(0);
        Ok(())
    }

    /// Build the RAM adapter around the BIOS and a disk set.
    fn disk_board(&self, slot: &str, bytes: &[u8]) -> Result<Box<dyn Mapper>, MachineError> {
        let bios = self
            .fds_bios
            .as_deref()
            .ok_or_else(|| MachineError::MissingFirmware {
                id: FDS_BIOS_FIRMWARE_ID.to_owned(),
            })?;
        let fds = Fds::from_file(bios, bytes).map_err(|reason| MachineError::InvalidMedia {
            slot: slot.to_owned(),
            reason,
        })?;
        Ok(Box::new(fds))
    }

    fn load_disk_bytes(&mut self, slot: &str, bytes: &[u8]) -> Result<(), MachineError> {
        let board = self.disk_board(slot, bytes)?;
        self.has_battery = false;
        let mut machine = Nes::new_with_region(board, self.model.machine_region());
        machine.set_input_devices(self.input_devices);
        self.machine = Some(machine);
        self.cartridge_bytes = Some(bytes.to_vec());
        self.cartridge_mapper = Some(FDS_MAPPER_NUMBER);
        self.time = MachineTime::default();
        self.rgba_framebuffer.fill(0);
        Ok(())
    }

    /// Reset with a disk set loaded: the disks keep what was written to
    /// them, as real disks would.
    fn rebuild_disk_machine(&mut self) -> Result<(), MachineError> {
        let live = self.disk_image()?;
        let bytes = live
            .as_deref()
            .or(self.cartridge_bytes.as_deref())
            .unwrap_or_default();
        let board = self.disk_board(FDS_DISK_SLOT, bytes)?;
        let mut machine = Nes::new_with_region(board, self.model.machine_region());
        machine.set_input_devices(self.input_devices);
        if let Some(previous) = &self.machine {
            machine.set_audio_controls(previous.audio_controls());
        }
        self.machine = Some(machine);
        self.rgba_framebuffer.fill(0);
        Ok(())
    }

    fn rebuild_loaded_machine(&mut self) {
        let Some(bytes) = self.cartridge_bytes.as_deref() else {
            self.machine = None;
            self.cartridge_mapper = None;
            self.rgba_framebuffer.fill(0);
            return;
        };

        match parse_ines(bytes) {
            Ok(parsed) => {
                self.has_battery = parsed.header.has_battery;
                let mut machine = Nes::new_with_region(parsed.mapper, self.model.machine_region());
                machine.set_input_devices(self.input_devices);
                if let Some(previous) = &self.machine {
                    machine
                        .mapper_mut()
                        .restore_save_ram(previous.mapper().save_ram());
                    machine.set_audio_controls(previous.audio_controls());
                }
                self.machine = Some(machine);
                self.cartridge_mapper = Some(parsed.header.mapper_number);
                self.rgba_framebuffer.fill(0);
            }
            Err(_) => {
                self.has_battery = false;
                self.machine = None;
                self.cartridge_mapper = None;
                self.rgba_framebuffer.fill(0);
            }
        }
    }

    fn update_rgba_framebuffer(&mut self) {
        let Some(machine) = self.machine.as_ref() else {
            self.rgba_framebuffer.fill(0);
            return;
        };

        for (index, &pixel) in machine.framebuffer().iter().enumerate() {
            let base = index * 4;
            self.rgba_framebuffer[base] = ((pixel >> 16) & 0xff) as u8;
            self.rgba_framebuffer[base + 1] = ((pixel >> 8) & 0xff) as u8;
            self.rgba_framebuffer[base + 2] = (pixel & 0xff) as u8;
            self.rgba_framebuffer[base + 3] = ((pixel >> 24) & 0xff) as u8;
        }
    }
}

impl emu198x_shell::FamilyRuntime for NesRuntime {
    type Model = Model;
    fn variant_ids() -> &'static [&'static str] {
        &Model::VARIANT_IDS
    }
    fn model_from_id(id: &str) -> Option<Model> {
        Model::from_variant_id(id)
    }
    fn variant_id(model: Model) -> &'static str {
        model.variant_id()
    }
    fn profile_for(model: Model) -> MachineProfile {
        profile_for(model)
    }
    fn firmware_sources(model: Model) -> Vec<emu198x_shell::FirmwareSource> {
        model.firmware_sources()
    }
    fn rom_convention() -> emu198x_shell::RomConvention {
        emu198x_shell::RomConvention {
            env_var: Some("EMU198X_NES_ROM_DIR"),
            dirs: &["nintendo-nes"],
        }
    }
    fn from_firmware(
        model: Model,
        firmware: &emu198x_shell::FirmwareSet<'_>,
    ) -> Result<Self, MachineError> {
        Self::from_firmware(model, firmware)
    }
    fn replacement(
        &self,
        model: Model,
        firmware: &emu198x_shell::FirmwareSet<'_>,
    ) -> Result<Self, MachineError> {
        let mut replacement = Self::from_firmware(model, firmware)?;
        replacement.input_devices = self.input_devices;
        if self.has_disk() {
            let image = self
                .disk_image()?
                .ok_or_else(|| MachineError::InvalidMedia {
                    slot: FDS_DISK_SLOT.to_owned(),
                    reason: "no live disk image to carry across the model change".into(),
                })?;
            replacement.load_disk_bytes(FDS_DISK_SLOT, &image)?;
            if let (Some(controls), Some(fresh)) = (self.audio_controls(), &mut replacement.machine)
            {
                fresh.set_audio_controls(controls);
            }
        } else if let Some(bytes) = &self.cartridge_bytes {
            replacement.load_cartridge_bytes("cartridge-1", bytes)?;
            if let (Some(previous), Some(fresh)) = (&self.machine, &mut replacement.machine) {
                fresh
                    .mapper_mut()
                    .restore_save_ram(previous.mapper().save_ram());
                fresh.set_audio_controls(previous.audio_controls());
            }
        }
        Ok(replacement)
    }
    fn native_frame_ticks(&self) -> u64 {
        self.model.frame_ticks()
    }
}

impl NesRuntime {
    fn run_window(
        &mut self,
        target: MachineTime,
        one_frame: bool,
        host: &mut HostIo<'_>,
    ) -> Result<RunResult, MachineError> {
        if self.machine.is_none() {
            return Ok(RunResult::new(self.time, StopReason::WaitingForInput));
        }

        for event in host.input_events {
            if let Some(machine) = self.machine.as_mut() {
                apply_input_event(machine, event);
            }
        }

        while self.time < target {
            let source_phase = {
                let ppu = self.machine.as_ref().expect("loaded machine").ppu();
                let dot = u64::from(ppu.dot());
                // run_frame finishes at scanline zero, but may be a dot into
                // it; power-on starts on the pre-render line. Anchor the
                // visible field to the PPU raster, not the host call boundary.
                if ppu.scanline() == ppu.pre_render_line() {
                    (self.time.get() % 3 + (341 - dot) % 3) % 3
                } else {
                    (self.time.get() % 3 + 3 - (u64::from(ppu.scanline()) * 341 + dot) % 3) % 3
                }
            };
            let (ticks, completed) = if one_frame {
                self.machine
                    .as_mut()
                    .expect("machine checked above")
                    .run_native_frame()
            } else {
                (
                    self.machine
                        .as_mut()
                        .expect("machine checked above")
                        .run_frame(),
                    true,
                )
            };
            self.time = self.time.saturating_add(ticks);
            self.update_rgba_framebuffer();

            let machine = self.machine.as_ref().expect("loaded machine");
            let signal = (self.model == Model::NesNtsc).then_some(emu198x_shell::SignalFrame {
                field: None,
                encoding: emu198x_shell::SignalEncoding::Waveform { phases: 12 },
                timing: emu198x_shell::SignalTiming {
                    pixel_hz: 21_477_272.727_272 / 4.0,
                    carrier_hz: 21_477_272.727_272 / 6.0,
                    line_pixels: 341,
                    first_pixel: 1,
                    first_line: 0,
                    // Actual elapsed dots preserve the odd-field skipped dot.
                    phase_cycles: source_phase as f64 * 2.0 / 3.0,
                },
                codes: machine.ppu().signal_codes(),
                levels: &crate::signal::LEVELS,
            });
            if !one_frame || completed {
                host.frame_sink.push_frame(FramePacket {
                    signal,
                    timestamp: self.time,
                    format: emu198x_shell::PixelFormat::Rgba8888,
                    width: FB_WIDTH,
                    height: FB_HEIGHT,
                    palette: None,
                    pixels: &self.rgba_framebuffer,
                })?;
            }

            let audio = self
                .machine
                .as_mut()
                .expect("machine checked above")
                .take_audio_buffer();
            host.audio_sink.push_audio(AudioPacket {
                timestamp: self.time,
                sample_rate: 48_000,
                channels: 1,
                samples: &audio,
            })?;

            if target.get().saturating_sub(self.time.get()) < RUN_UNTIL_TOLERANCE_DOTS {
                break;
            }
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

impl MachineCore for NesRuntime {
    fn set_machine<Q: emu198x_shell::SessionQueryProvider<Self>>(
        session: &mut emu198x_shell::HeadlessSession<Self, Q>,
        machine: &str,
    ) -> Result<emu198x_shell::VariantSwitched, emu198x_shell::LoaderError> {
        emu198x_shell::swap_variant(session, machine)
    }

    fn profile(&self) -> &MachineProfile {
        &self.profile
    }

    fn time(&self) -> MachineTime {
        self.time
    }

    fn reset(&mut self, _kind: ResetKind) {
        if self.cartridge_mapper == Some(FDS_MAPPER_NUMBER) {
            // The shell reset has no error channel. If the live disk cannot
            // be carried forward, leave the machine and its writes intact.
            if self.rebuild_disk_machine().is_err() {
                return;
            }
        } else {
            self.rebuild_loaded_machine();
        }
        self.time = MachineTime::default();
    }

    fn load_media(&mut self, media: &MediaSet<'_>) -> Result<(), MachineError> {
        for image in &media.images {
            let slot = image.slot.as_ref();
            let disk_slot = slot == FDS_DISK_SLOT && self.model == Model::NesNtsc;
            if slot != "cartridge-1" && !disk_slot {
                return Err(MachineError::UnknownMediaSlot {
                    slot: slot.to_owned(),
                });
            }

            let expected = if disk_slot {
                MediaKind::Disk
            } else {
                MediaKind::Cartridge
            };
            if image.kind != expected {
                return Err(MachineError::UnsupportedMediaKind { kind: image.kind });
            }

            if disk_slot {
                self.load_disk_bytes(slot, image.bytes)?;
            } else {
                self.load_cartridge_bytes(slot, image.bytes)?;
            }
        }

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

    fn run_ticks(&mut self, ticks: u64, host: &mut HostIo<'_>) -> Result<RunResult, MachineError> {
        if self.machine.is_none() {
            return Ok(RunResult::new(self.time, StopReason::WaitingForInput));
        }

        for event in host.input_events {
            if let Some(machine) = self.machine.as_mut() {
                apply_input_event(machine, event);
            }
        }

        {
            let machine = self.machine.as_mut().expect("machine checked above");
            for _ in 0..ticks {
                machine.tick();
            }
        }
        self.time = self.time.saturating_add(ticks);
        self.update_rgba_framebuffer();

        // Emit the (possibly mid-frame) framebuffer so screenshots and
        // the latest-frame query reflect post-tick state, and drain any
        // audio produced during the ticks.
        host.frame_sink.push_frame(FramePacket {
            signal: None,
            timestamp: self.time,
            format: emu198x_shell::PixelFormat::Rgba8888,
            width: FB_WIDTH,
            height: FB_HEIGHT,
            palette: None,
            pixels: &self.rgba_framebuffer,
        })?;

        let audio = self
            .machine
            .as_mut()
            .expect("machine checked above")
            .take_audio_buffer();
        host.audio_sink.push_audio(AudioPacket {
            timestamp: self.time,
            sample_rate: 48_000,
            channels: 1,
            samples: &audio,
        })?;

        Ok(RunResult::new(self.time, StopReason::ReachedTarget))
    }

    fn snapshot(&self) -> Result<Vec<u8>, MachineError> {
        snapshot::encode(self)
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<(), MachineError> {
        snapshot::decode(self, bytes)
    }

    fn command(&mut self, command: &ControlCommand) -> Result<(), MachineError> {
        Err(MachineError::UnsupportedOperation {
            operation: command.operation_name(),
        })
    }

    /// 8:7 — the ratio the NES is usually described by, and one the 256x240
    /// framebuffer cannot express on its own. This core is NTSC-only; the PAL
    /// 2C07 clock is wired up for when #80 lands.
    fn display(&self) -> Option<Display> {
        Display::television_for_region(
            self.profile().region,
            emu198x_ricoh_ppu_2c02::PAL_DOT_CLOCK_HZ,
            emu198x_ricoh_ppu_2c02::NTSC_DOT_CLOCK_HZ,
        )
    }

    fn capabilities(&self) -> CapabilitySet {
        self.profile.capabilities.clone()
    }

    emu198x_shell::debug_target_hooks!();
}

// Full 6502 debug surface via the shared fleet macro: `cpu_state`
// (A/X/Y/SP/PC/P), `peek`/`poke`, single-instruction `step`, and
// disassembly through the Asm198x `isa_disasm` spec decoder. The NES now
// exposes the `cpu()` / `poke()` / `step_instruction()` shape the macro
// needs (see `Nes`), so it uses the same path as every other 6502 machine
// instead of a stub. The lazy form reads `self.machine: Option<Nes>`.
emu198x_shell::impl_6502_debug_primitives!(NesRuntime);
