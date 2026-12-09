//! `MachineCore` wrapper for the Game Boy family.

use crate::machine::GameBoyMachine as GameBoy;
use emu198x_common_nintendo_game_boy::{ApuChannel, AudioControls};
use emu198x_common_nintendo_game_boy::{DMG_GREYSCALE_RGBA, SCREEN_HEIGHT, SCREEN_WIDTH};
use emu198x_shell::{
    AudioPacket, CapabilitySet, ControlCommand, FirmwareSet, FramePacket, HostIo, MachineCore,
    MachineError, MachineProfile, MachineTime, MediaKind, MediaSet, PixelFormat, ResetKind,
    RunResult, StopReason,
};

use crate::input::apply_input_event;
use crate::snapshot;
use crate::{Model, profile_for};
use emu198x_shell::display::Display;

/// Audio sample rate produced by the APU. Matches
/// `emu198x_nintendo_game_boy_apu::SAMPLE_RATE_HZ`.
const APU_SAMPLE_RATE_HZ: u32 = 48_000;

/// Stereo audio: left + right interleaved.
const APU_CHANNELS: u8 = 2;

/// Generous per-drain bound. One frame is ~1 600 stereo floats at
/// 48 kHz × 60 fps; 4 096 leaves room for a frame plus catch-up
/// without ever resizing inside the drain loop.
const AUDIO_DRAIN_CHUNK: usize = 4_096;

/// Family runtime for the Game Boy. Holds the loaded machine plus
/// host-boundary scratch space (audio drain + cartridge bytes for
/// reset rebuilds).
pub struct GameBoyRuntime {
    model: Model,
    profile: MachineProfile,
    machine: Option<GameBoy>,
    cartridge_bytes: Option<Vec<u8>>,
    time: MachineTime,
    audio_buffer: Vec<f32>,
    /// Optional boot firmware for the selected hardware.
    boot_rom: Option<Vec<u8>>,
    skip_boot_rom: bool,
    /// The CGB picture converted to RGBA for the host.
    rgba: Vec<u8>,
}

/// RGB555 to RGBA8888, each 5-bit channel widened by repeating its top
/// bits. No LCD colour correction is applied.
fn rgb555_to_rgba(colour: u16) -> [u8; 4] {
    let scale = |c: u16| {
        let c = (c & 0x1F) as u8;
        (c << 3) | (c >> 2)
    };
    [scale(colour), scale(colour >> 5), scale(colour >> 10), 0xFF]
}

impl GameBoyRuntime {
    /// Creates a blank runtime with no cartridge inserted.
    #[must_use]
    pub fn blank(model: Model) -> Self {
        Self {
            model,
            profile: profile_for(model),
            machine: None,
            cartridge_bytes: None,
            time: MachineTime::default(),
            audio_buffer: Vec::with_capacity(AUDIO_DRAIN_CHUNK),
            boot_rom: None,
            skip_boot_rom: false,
            rgba: Vec::new(),
        }
    }

    /// Start without a cartridge and keep local firmware discovery disabled
    /// when the host replaces the profile. Snapshots restore their saved state.
    #[must_use]
    pub fn blank_skipping_boot_rom(model: Model) -> Self {
        Self {
            skip_boot_rom: true,
            ..Self::blank(model)
        }
    }

    /// Whether profile changes should start without local boot firmware.
    #[must_use]
    pub const fn skips_boot_rom(&self) -> bool {
        self.skip_boot_rom
    }

    #[must_use]
    pub const fn model(&self) -> Model {
        self.model
    }

    /// Runs optional firmware on DMG0/DMG/MGB and colour hardware when supplied.
    /// Without firmware, the selected skipped-boot profile remains the default.
    /// SGB/SGB2 boot execution is outside this route.
    ///
    /// # Errors
    ///
    /// Returns [`MachineError::InvalidFirmware`] for firmware of the wrong
    /// size (256 monochrome or 2304 CGB bytes), or the set's validation error.
    pub fn from_firmware(
        model: Model,
        firmware: &emu198x_shell::FirmwareSet<'_>,
    ) -> Result<Self, MachineError> {
        firmware.validate_for_profile(&profile_for(model))?;
        let mut runtime = Self::blank(model);
        if let Some((id, size)) = model.boot_firmware()
            && let Some(boot_rom) = firmware.bytes(id)
        {
            if boot_rom.len() != size {
                return Err(MachineError::InvalidFirmware {
                    id: id.to_owned(),
                    reason: format!("expected {size} bytes, found {}", boot_rom.len()),
                });
            }
            runtime.boot_rom = Some(boot_rom.to_vec());
        }
        Ok(runtime)
    }

    /// Builds the machine for a cartridge image: through the boot ROM
    /// when one is held, else from the post-boot state.
    fn machine_from_rom(&self, rom: Vec<u8>) -> Result<GameBoy, String> {
        GameBoy::try_from_rom_with_boot_rom(rom, self.model.boot_profile(), self.boot_rom.clone())
            .map(|(_, machine)| machine)
            .map_err(|reason| reason.to_string())
    }

    /// Returns the loaded machine, when a cartridge is inserted.
    #[must_use]
    pub fn machine(&self) -> Option<&GameBoy> {
        self.machine.as_ref()
    }

    /// Mutable access to the loaded machine, when a cartridge is inserted.
    pub fn machine_mut(&mut self) -> Option<&mut GameBoy> {
        self.machine.as_mut()
    }

    /// Returns host-side APU mixer controls for the loaded machine.
    #[must_use]
    pub fn audio_controls(&self) -> Option<AudioControls> {
        self.machine.as_ref().map(GameBoy::audio_controls)
    }

    /// Replaces host-side APU mixer controls for the loaded machine.
    pub fn set_audio_controls(&mut self, controls: AudioControls) {
        if let Some(machine) = self.machine.as_mut() {
            machine.set_audio_controls(controls);
        }
    }

    /// Enables or mutes one APU channel in host output.
    pub fn set_audio_channel_enabled(&mut self, channel: ApuChannel, enabled: bool) {
        if let Some(machine) = self.machine.as_mut() {
            machine.set_audio_channel_enabled(channel, enabled);
        }
    }

    /// Sets one APU channel's host-side gain.
    pub fn set_audio_channel_gain(&mut self, channel: ApuChannel, gain: f32) {
        if let Some(machine) = self.machine.as_mut() {
            machine.set_audio_channel_gain(channel, gain);
        }
    }

    /// Returns whether the loaded cartridge has battery-backed external RAM.
    #[must_use]
    pub fn has_battery_backed_ram(&self) -> bool {
        self.machine
            .as_ref()
            .is_some_and(|machine| machine.cartridge().has_battery_backed_ram())
    }

    /// Whether the loaded cartridge carries a real-time clock (MBC3 + RTC).
    #[must_use]
    pub fn cartridge_has_rtc(&self) -> bool {
        self.machine
            .as_ref()
            .is_some_and(|machine| machine.cartridge().has_rtc())
    }

    /// Whether anything should be written to the `.sav` sidecar — battery-backed
    /// external RAM and/or an MBC3 RTC. (An `$0F` cart has a clock but no RAM,
    /// yet its RTC still needs persisting.)
    #[must_use]
    pub fn has_persistent_cartridge_state(&self) -> bool {
        self.has_battery_backed_ram() || self.cartridge_has_rtc()
    }

    /// Returns the loaded cartridge's external RAM, if present.
    #[must_use]
    pub fn cartridge_ram(&self) -> Option<&[u8]> {
        self.machine
            .as_ref()
            .map(|machine| machine.cartridge().ram())
            .filter(|ram| !ram.is_empty())
    }

    /// Replaces the loaded cartridge's external RAM from a sidecar save image.
    ///
    /// # Errors
    ///
    /// Returns [`MachineError::InvalidMedia`] when no cartridge RAM is loaded or
    /// when the supplied save length does not match the cartridge RAM size.
    pub fn restore_cartridge_ram(&mut self, bytes: &[u8]) -> Result<(), MachineError> {
        let Some(machine) = self.machine.as_mut() else {
            return Err(MachineError::InvalidMedia {
                slot: "cartridge".to_owned(),
                reason: "no cartridge is loaded".to_owned(),
            });
        };
        let ram = machine.cartridge_mut().ram_mut();
        if ram.is_empty() {
            return Err(MachineError::InvalidMedia {
                slot: "cartridge".to_owned(),
                reason: "loaded cartridge has no external RAM".to_owned(),
            });
        }
        if bytes.len() != ram.len() {
            return Err(MachineError::InvalidMedia {
                slot: "cartridge".to_owned(),
                reason: format!(
                    "save RAM length {} does not match cartridge RAM length {}",
                    bytes.len(),
                    ram.len()
                ),
            });
        }

        ram.copy_from_slice(bytes);
        Ok(())
    }

    /// The full battery-save image to write to the `.sav` sidecar: the external
    /// RAM, followed by the MBC3 RTC footer when the cartridge has a clock.
    /// `None` when there is nothing to persist. Prefer this over
    /// [`cartridge_ram`](Self::cartridge_ram) so the RTC survives restarts.
    #[must_use]
    pub fn cartridge_save_image(&mut self) -> Option<Vec<u8>> {
        let machine = self.machine.as_mut()?;
        let cart = machine.cartridge_mut();
        let ram = cart.ram().to_vec();
        let footer = cart.rtc_save_footer();
        if ram.is_empty() && footer.is_none() {
            return None;
        }
        let mut image = ram;
        if let Some(footer) = footer {
            image.extend_from_slice(&footer);
        }
        Some(image)
    }

    /// Restore a battery-save image written by
    /// [`cartridge_save_image`](Self::cartridge_save_image): the leading bytes
    /// are external RAM, with an optional trailing RTC footer that also advances
    /// the clock by the real time since the save. A footer-less image (length ==
    /// RAM length) restores RAM only, so older `.sav` files still load.
    ///
    /// # Errors
    ///
    /// Returns [`MachineError::InvalidMedia`] when no cartridge is loaded or the
    /// RAM portion does not match the cartridge's RAM size.
    pub fn restore_cartridge_save_image(&mut self, bytes: &[u8]) -> Result<(), MachineError> {
        let machine = self
            .machine
            .as_mut()
            .ok_or_else(|| MachineError::InvalidMedia {
                slot: "cartridge".to_owned(),
                reason: "no cartridge is loaded".to_owned(),
            })?;
        let ram_len = machine.cartridge().ram().len();
        let (ram_bytes, footer) = bytes.split_at(ram_len.min(bytes.len()));
        if !ram_bytes.is_empty() {
            self.restore_cartridge_ram(ram_bytes)?;
        }
        if !footer.is_empty() {
            self.machine
                .as_mut()
                .expect("machine checked above")
                .cartridge_mut()
                .load_rtc_save_footer(footer);
        }
        Ok(())
    }

    /// Read-only access to the runtime profile descriptor. Used by
    /// the snapshot module for envelope validation.
    #[must_use]
    pub(crate) fn profile(&self) -> &MachineProfile {
        &self.profile
    }

    /// Current machine time, exposed by name distinct from the
    /// `MachineCore::time` trait method so internal modules don't
    /// have to import the trait.
    #[must_use]
    pub(crate) const fn time_value(&self) -> MachineTime {
        self.time
    }

    /// Cartridge bytes used to rebuild the machine on reset. Used by
    /// the snapshot module for envelope encoding.
    #[must_use]
    pub(crate) fn cartridge_bytes(&self) -> Option<&[u8]> {
        self.cartridge_bytes.as_deref()
    }

    pub(crate) fn set_machine(&mut self, machine: Option<GameBoy>) {
        self.machine = machine;
    }

    pub(crate) fn set_cartridge_bytes(&mut self, bytes: Option<Vec<u8>>) {
        self.cartridge_bytes = bytes;
    }

    pub(crate) fn boot_rom(&self) -> Option<&[u8]> {
        self.boot_rom.as_deref()
    }

    pub(crate) fn set_boot_rom(&mut self, bytes: Option<Vec<u8>>) {
        self.boot_rom = bytes;
    }

    pub(crate) fn set_time(&mut self, time: MachineTime) {
        self.time = time;
    }

    pub(crate) fn clear_audio_buffer(&mut self) {
        self.audio_buffer.clear();
    }

    fn rebuild_machine(&mut self) {
        let Some(bytes) = self.cartridge_bytes.clone() else {
            self.machine = None;
            return;
        };
        match self.machine_from_rom(bytes) {
            Ok(mut gb) => {
                if let Some(machine) = &self.machine {
                    *gb.cartridge_mut() = machine.cartridge().cold_boot();
                    gb.set_audio_controls(machine.audio_controls());
                }
                self.machine = Some(gb);
            }
            Err(_) => {
                self.machine = None;
                self.cartridge_bytes = None;
            }
        }
    }

    fn drain_audio(&mut self) {
        self.audio_buffer.clear();
        let Some(machine) = self.machine.as_mut() else {
            return;
        };
        loop {
            let start = self.audio_buffer.len();
            self.audio_buffer.resize(start + AUDIO_DRAIN_CHUNK, 0.0);
            let written = machine.drain_audio(&mut self.audio_buffer[start..]);
            self.audio_buffer.truncate(start + written);
            if written < AUDIO_DRAIN_CHUNK {
                break;
            }
        }
    }

    /// Refresh the host-visible framebuffer after a debug poke/step. The Game
    /// Boy runtime pulls the framebuffer live from the machine on each frame
    /// (no cached RGBA buffer), so there is nothing to rebuild eagerly — the
    /// debug macros call this, so it must exist.
    fn update_rgba_framebuffer(&mut self) {}
}

impl emu198x_shell::FamilyRuntime for GameBoyRuntime {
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
            env_var: Some("EMU198X_GB_ROM_DIR"),
            dirs: &["nintendo-game-boy"],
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
        replacement.skip_boot_rom = self.skip_boot_rom;
        if let Some(machine) = &self.machine {
            let mut fresh = GameBoy::try_new_with_boot_rom(
                machine.cartridge().cold_boot(),
                model.boot_profile(),
                replacement.boot_rom.clone(),
            )
            .map_err(|reason| MachineError::InvalidFirmware {
                id: model
                    .boot_firmware()
                    .map_or("boot-rom", |(id, _)| id)
                    .to_owned(),
                reason,
            })?;
            fresh.set_audio_controls(machine.audio_controls());
            replacement.cartridge_bytes = Some(machine.cartridge().rom().to_vec());
            replacement.machine = Some(fresh);
        }
        Ok(replacement)
    }
    fn native_frame_ticks(&self) -> u64 {
        self.model.frame_ticks()
    }
}

impl GameBoyRuntime {
    fn run_window(
        &mut self,
        target: MachineTime,
        one_frame: bool,
        host: &mut HostIo<'_>,
    ) -> Result<RunResult, MachineError> {
        for event in host.input_events {
            apply_input_event(self.machine.as_mut(), event);
        }

        if self.machine.is_none() {
            return Ok(RunResult::new(self.time, StopReason::WaitingForInput));
        }

        while self.time < target {
            // Time counts single-speed m-cycles (4 dots), so a CGB at
            // double speed keeps real time.
            let (dots, completed) = self
                .machine
                .as_mut()
                .expect("machine checked above")
                .run_frame_dots_bounded();
            self.time = self.time.saturating_add(u64::from(dots.div_ceil(4)));
            if one_frame && !completed {
                self.drain_audio();
                host.audio_sink.push_audio(AudioPacket {
                    timestamp: self.time,
                    sample_rate: APU_SAMPLE_RATE_HZ,
                    channels: APU_CHANNELS,
                    samples: &self.audio_buffer,
                })?;
                return Ok(RunResult::new(self.time, StopReason::NoFrame));
            }

            let machine = self.machine.as_ref().expect("machine still loaded");
            let packet = if let Some(picture) = machine.color_framebuffer() {
                self.rgba.clear();
                self.rgba
                    .extend(picture.iter().flat_map(|&colour| rgb555_to_rgba(colour)));
                FramePacket {
                    signal: None,
                    timestamp: self.time,
                    format: PixelFormat::Rgba8888,
                    width: SCREEN_WIDTH,
                    height: SCREEN_HEIGHT,
                    palette: None,
                    pixels: &self.rgba,
                }
            } else {
                FramePacket {
                    signal: None,
                    timestamp: self.time,
                    format: PixelFormat::Indexed8,
                    width: SCREEN_WIDTH,
                    height: SCREEN_HEIGHT,
                    palette: Some(&DMG_GREYSCALE_RGBA),
                    pixels: machine.framebuffer(),
                }
            };
            host.frame_sink.push_frame(packet)?;

            self.drain_audio();
            host.audio_sink.push_audio(AudioPacket {
                timestamp: self.time,
                sample_rate: APU_SAMPLE_RATE_HZ,
                channels: APU_CHANNELS,
                samples: &self.audio_buffer,
            })?;
            if one_frame {
                break;
            }
        }

        Ok(RunResult::new(self.time, StopReason::ReachedTarget))
    }
}

impl MachineCore for GameBoyRuntime {
    fn set_machine<Q: emu198x_shell::SessionQueryProvider<Self>>(
        session: &mut emu198x_shell::HeadlessSession<Self, Q>,
        machine: &str,
    ) -> Result<emu198x_shell::VariantSwitched, emu198x_shell::LoaderError> {
        if !session.machine().skips_boot_rom() {
            return emu198x_shell::swap_variant(session, machine);
        }
        let failed =
            |error: &dyn std::fmt::Display| emu198x_shell::LoaderError::Failed(error.to_string());
        let model = emu198x_shell::variants::model_from_id::<Self>(machine)
            .map_err(|error| failed(&error))?;
        session
            .swap_machine(model, &FirmwareSet::new())
            .map_err(|error| failed(&error))?;
        let profile = session.machine().profile();
        Ok(emu198x_shell::VariantSwitched {
            machine: machine.to_owned(),
            profile_id: profile.profile_id.as_str().to_owned(),
            display_name: profile.display_name.to_string(),
        })
    }

    fn profile(&self) -> &MachineProfile {
        &self.profile
    }

    fn time(&self) -> MachineTime {
        self.time
    }

    fn reset(&mut self, _kind: ResetKind) {
        self.rebuild_machine();
        self.time = MachineTime::default();
        self.audio_buffer.clear();
    }

    fn load_media(&mut self, media: &MediaSet<'_>) -> Result<(), MachineError> {
        for image in &media.images {
            if image.slot.as_ref() != "cartridge" {
                return Err(MachineError::UnknownMediaSlot {
                    slot: image.slot.as_ref().to_owned(),
                });
            }
            if image.kind != MediaKind::Cartridge {
                return Err(MachineError::UnsupportedMediaKind { kind: image.kind });
            }

            let bytes = image.bytes.to_vec();
            let gb = self.machine_from_rom(bytes.clone()).map_err(|reason| {
                MachineError::InvalidMedia {
                    slot: image.slot.as_ref().to_owned(),
                    reason,
                }
            })?;
            self.machine = Some(gb);
            self.cartridge_bytes = Some(bytes);
            self.time = MachineTime::default();
            self.audio_buffer.clear();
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

    /// Square, because the Game Boy's pixels are square. Its profile reports
    /// `Region::Other` — it drove no television — so the derivation would
    /// decline to answer anyway; saying so here makes it a decision rather
    /// than an omission.
    fn display(&self) -> Option<Display> {
        Some(Display::Lcd)
    }

    fn capabilities(&self) -> CapabilitySet {
        self.profile.capabilities.clone()
    }

    emu198x_shell::debug_target_hooks!();
}

// SM83 debug surface: the shared `DebugTarget` verbs (cpu_state, memory_read,
// poke, disasm, step, run_until_pc) via the per-CPU macro and the blanket impl.
emu198x_shell::impl_sm83_debug_primitives!(GameBoyRuntime);

#[cfg(test)]
mod tests {
    use super::{GameBoyRuntime, ResetKind};
    use crate::Model;
    use emu198x_shell::MachineCore;

    /// `rebuild_machine` returns through its `Err` arm when the
    /// cartridge bytes recorded by a previous load no longer parse
    /// as a Game Boy ROM. Drive that arm by surgically poking
    /// invalid bytes through the `pub(crate)` setter and then
    /// calling `reset` — the runtime should clear both the machine
    /// and the cartridge bytes rather than panic.
    #[test]
    fn reset_clears_state_when_cartridge_bytes_no_longer_parse() {
        let mut runtime = GameBoyRuntime::blank(Model::Dmg);
        runtime.set_cartridge_bytes(Some(vec![0xDE, 0xAD, 0xBE, 0xEF]));
        runtime.reset(ResetKind::Hard);
        assert!(runtime.machine().is_none());
        assert!(runtime.cartridge_bytes().is_none());
    }
}
