//! Runtime wrapper for the Atari 2600.
//!
//! Each frame drains the TIA's two-channel audio (≈31.4 kHz NTSC / ≈31.2 kHz
//! PAL) and pushes it at its native rate; the host resamples to the output
//! device rate.

use crate::machine::Atari2600Machine as Atari2600;
use emu198x_common_atari_2600::Atari2600Region;
use emu198x_shell::{
    AudioPacket, CapabilitySet, ControlCommand, FramePacket, HostIo, MachineCore, MachineError,
    MachineProfile, MachineTime, MediaKind, MediaSet, PixelFormat, ResetKind, RunResult,
    StopReason,
};

use crate::input::{ControllerCache, apply_input_event};
use crate::profiles::{Model, profile_for};
use crate::snapshot;
use emu198x_shell::display::Display;

pub struct Atari2600Runtime {
    profile: MachineProfile,
    model: Model,
    machine: Option<Atari2600>,
    time: MachineTime,
    rgba_framebuffer: Vec<u8>,
    rgba_width: u32,
    rgba_height: u32,
    controller_cache: ControllerCache,
}

impl Atari2600Runtime {
    #[must_use]
    pub fn blank(model: Model) -> Self {
        Self {
            profile: profile_for(model),
            model,
            machine: None,
            time: MachineTime::default(),
            rgba_framebuffer: Vec::new(),
            rgba_width: 0,
            rgba_height: 0,
            controller_cache: ControllerCache::default(),
        }
    }

    /// Build directly from a cartridge ROM image.
    ///
    /// # Errors
    ///
    /// Returns `MachineError::InvalidMedia` if the cart fails to parse.
    pub fn new(model: Model, cart_rom: Vec<u8>) -> Result<Self, MachineError> {
        let mut runtime = Self::blank(model);
        runtime.insert_cartridge(cart_rom)?;
        Ok(runtime)
    }

    /// Insert a cartridge (replaces any existing); rebuilds the machine.
    ///
    /// # Errors
    ///
    /// Returns `MachineError::InvalidMedia` if the cart fails to parse.
    pub fn insert_cartridge(&mut self, rom: Vec<u8>) -> Result<(), MachineError> {
        let machine = Atari2600::new(rom, self.machine_region()).map_err(|reason| {
            MachineError::InvalidMedia {
                slot: "cartridge-1".to_owned(),
                reason,
            }
        })?;
        self.set_machine(Some(machine));
        Ok(())
    }

    #[must_use]
    pub fn machine(&self) -> Option<&Atari2600> {
        self.machine.as_ref()
    }

    pub fn machine_mut(&mut self) -> Option<&mut Atari2600> {
        self.machine.as_mut()
    }

    #[must_use]
    pub fn model(&self) -> Model {
        self.model
    }

    pub(crate) fn set_time(&mut self, time: MachineTime) {
        self.time = time;
    }

    /// Whether a cartridge is installed, including one restored from a snapshot.
    #[must_use]
    pub fn cartridge_loaded(&self) -> bool {
        self.machine.is_some()
    }

    /// Install a machine restored from a snapshot, re-deriving the host RGBA
    /// framebuffer from its live state. Replaces the cold-boot rebuild on the
    /// restore path so the resumed machine keeps its CPU/TIA/RIOT/cart state.
    /// The rgba sizing mirrors [`Self::rebuild_machine`] exactly (the visible
    /// window, not the full raster) so a restore into a `blank()` runtime — whose
    /// framebuffer Vec starts empty — does not panic on the repaint.
    pub(crate) fn set_machine(&mut self, machine: Option<Atari2600>) {
        if let Some(machine) = &machine {
            self.rgba_width = machine.visible_framebuffer_width();
            self.rgba_height = machine.visible_framebuffer_height();
            self.rgba_framebuffer = vec![0; (self.rgba_width * self.rgba_height * 4) as usize];
        }
        self.machine = machine;
        self.update_rgba_framebuffer();
    }

    fn machine_region(&self) -> Atari2600Region {
        match self.model.region() {
            emu198x_shell::Region::Pal => Atari2600Region::Pal,
            _ => Atari2600Region::Ntsc,
        }
    }

    fn rebuild_machine(&mut self) {
        let machine = self
            .machine
            .as_ref()
            .map(|machine| machine.cold_boot(self.machine_region()));
        self.set_machine(machine);
    }

    fn update_rgba_framebuffer(&mut self) {
        let Some(machine) = self.machine.as_ref() else {
            self.rgba_framebuffer.fill(0);
            return;
        };
        let source = machine.framebuffer();
        let full_width = machine.framebuffer_width() as usize;
        let hblank = machine.hblank_clocks() as usize;
        let first_line = machine.visible_first_line() as usize;
        let visible = self.rgba_width as usize;
        let height = self.rgba_height as usize;
        for y in 0..height {
            let row = (first_line + y) * full_width + hblank;
            for x in 0..visible {
                let pixel = source[row + x];
                let base = (y * visible + x) * 4;
                self.rgba_framebuffer[base] = ((pixel >> 16) & 0xff) as u8;
                self.rgba_framebuffer[base + 1] = ((pixel >> 8) & 0xff) as u8;
                self.rgba_framebuffer[base + 2] = (pixel & 0xff) as u8;
                self.rgba_framebuffer[base + 3] = ((pixel >> 24) & 0xff) as u8;
            }
        }
    }
}

impl emu198x_shell::FamilyRuntime for Atari2600Runtime {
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
    fn rom_convention() -> emu198x_shell::RomConvention {
        emu198x_shell::RomConvention {
            env_var: None,
            dirs: &[],
        }
    }
    fn firmware_sources(model: Model) -> Vec<emu198x_shell::FirmwareSource> {
        model.firmware_sources()
    }
    fn from_firmware(
        model: Model,
        firmware: &emu198x_shell::FirmwareSet<'_>,
    ) -> Result<Self, MachineError> {
        firmware.validate_for_profile(&profile_for(model))?;
        Ok(Self::blank(model))
    }
    fn replacement(
        &self,
        model: Model,
        firmware: &emu198x_shell::FirmwareSet<'_>,
    ) -> Result<Self, MachineError> {
        let mut replacement = Self::from_firmware(model, firmware)?;
        replacement.set_machine(
            self.machine
                .as_ref()
                .map(|machine| machine.cold_boot(replacement.machine_region())),
        );
        Ok(replacement)
    }
    fn native_frame_ticks(&self) -> u64 {
        self.model.frame_ticks()
    }
}

impl Atari2600Runtime {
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
                apply_input_event(machine, &mut self.controller_cache, event);
            }
        }

        while self.time < target {
            let machine = self.machine.as_mut().expect("machine checked above");
            let (ticks, completed) = if one_frame {
                machine.run_native_frame()
            } else {
                (machine.run_frame(), true)
            };
            // Drain this frame's TIA audio before re-borrowing self for the
            // framebuffer update.
            let audio_samples = machine.take_audio_samples();
            let sample_rate = machine.audio_sample_rate();
            self.time = self.time.saturating_add(ticks);
            self.update_rgba_framebuffer();

            if !one_frame || completed {
                host.frame_sink.push_frame(FramePacket {
                    signal: None,
                    timestamp: self.time,
                    format: PixelFormat::Rgba8888,
                    width: self.rgba_width,
                    height: self.rgba_height,
                    palette: None,
                    pixels: &self.rgba_framebuffer,
                })?;
            }

            host.audio_sink.push_audio(AudioPacket {
                timestamp: self.time,
                sample_rate,
                channels: 1,
                samples: &audio_samples,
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

impl MachineCore for Atari2600Runtime {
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
        self.rebuild_machine();
        self.time = MachineTime::default();
    }

    fn load_media(&mut self, media: &MediaSet<'_>) -> Result<(), MachineError> {
        for image in &media.images {
            match (image.slot.as_ref(), image.kind) {
                ("cartridge-1", MediaKind::Cartridge) => {
                    self.insert_cartridge(image.bytes.to_vec())?;
                }
                (slot, MediaKind::Cartridge) => {
                    return Err(MachineError::UnknownMediaSlot {
                        slot: slot.to_owned(),
                    });
                }
                (_, kind) => {
                    return Err(MachineError::UnsupportedMediaKind { kind });
                }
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

    /// One pixel per colour clock makes a 2600 pixel nearly twice as wide as it
    /// is tall: 12:7 on NTSC, 25:12 on PAL. Showing them square is the single
    /// most visible case of this bug in the fleet.
    fn display(&self) -> Option<Display> {
        Display::television_for_region(
            self.profile().region,
            emu198x_atari_tia::PAL_COLOUR_CLOCK_HZ,
            emu198x_atari_tia::NTSC_COLOUR_CLOCK_HZ,
        )
    }

    fn capabilities(&self) -> CapabilitySet {
        self.profile.capabilities.clone()
    }
    emu198x_shell::debug_target_hooks!();
}

emu198x_shell::impl_6502_debug_primitives!(Atari2600Runtime);
