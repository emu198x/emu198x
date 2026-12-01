//! Runtime wrapper for the Spectravideo SVI-328.

use crate::machine::SviMachine as Svi328;
use emu198x_common_spectravideo_svi_328::CassetteMedia;
use emu198x_shell::{
    AudioPacket, CapabilitySet, ControlCommand, FirmwareSet, FramePacket, HostIo, MachineCore,
    MachineError, MachineProfile, MachineTime, MediaKind, MediaSet, PixelFormat, ResetKind,
    RunResult, StopReason,
};
use emu198x_ti_tms9918::VdpRegion;

use crate::input::apply_input_event;
use crate::profiles::{BIOS_FIRMWARE_ID, Model, profile_for};
use crate::snapshot;
use emu198x_shell::display::Display;

const BIOS_SIZE: usize = 32 * 1024;
const CART_CEILING: usize = 16 * 1024;
const AUDIO_SAMPLE_RATE: u32 = 48_000;

/// This machine's keyboard for the shared `press_key` / `type_string` tools:
/// the standard layout, backed by this machine's own key-name resolver so a
/// character it cannot type is refused rather than silently dropped (#1196).
/// The character each keycap carries above its own, read off the machine:
/// hold SHIFT with every key in turn and let BASIC echo the result, then
/// confirm the whole set by printing it back (#1206).
const SHIFTED_LEGENDS: &[(char, &str)] = &[
    ('!', "1"),
    ('@', "2"),
    ('#', "3"),
    ('$', "4"),
    ('%', "5"),
    ('^', "6"),
    ('&', "7"),
    ('*', "8"),
    ('(', "9"),
    (')', "0"),
    ('"', "'"),
    (';', "colon"),
    ('<', ","),
    ('_', "-"),
    ('>', "."),
    ('?', "/"),
    ('+', "="),
    ('{', "["),
    ('}', "]"),
];

static KEYBOARD: emu198x_shell::StandardKeyboard = emu198x_shell::StandardKeyboard::with_legends(
    emu198x_shell::STANDARD_KEY_TIMING,
    crate::input::knows_key_name,
    "shift",
    SHIFTED_LEGENDS,
);

pub struct Svi328Runtime {
    profile: MachineProfile,
    model: Model,
    machine: Option<Svi328>,
    bios_bytes: Option<Vec<u8>>,
    cart_bytes: Option<Vec<u8>>,
    cassette_media: Option<CassetteMedia>,
    time: MachineTime,
    rgba_framebuffer: Vec<u8>,
    controller_cache: crate::input::ControllerCache,
}

/// The VDP field this model drives.
///
/// A PAL set shows 288 lines and an NTSC one 240, so the height is not a
/// constant — see `knowledge/decisions/the-framebuffer-is-the-sets-window.md`.
fn vdp_region(model: Model) -> VdpRegion {
    match model {
        Model::Svi328Ntsc => VdpRegion::Ntsc,
        Model::Svi328Pal => VdpRegion::Pal,
    }
}

impl Svi328Runtime {
    #[must_use]
    pub fn blank(model: Model) -> Self {
        Self {
            profile: profile_for(model),
            model,
            machine: None,
            bios_bytes: None,
            cart_bytes: None,
            cassette_media: None,
            time: MachineTime::default(),
            rgba_framebuffer: vec![
                0;
                (vdp_region(model).framebuffer_width() * vdp_region(model).framebuffer_height() * 4)
                    as usize
            ],
            controller_cache: crate::input::ControllerCache::default(),
        }
    }

    /// Build directly from a 32 KB BASIC/OS ROM.
    ///
    /// # Errors
    ///
    /// Returns `MachineError::InvalidFirmware` if the ROM size is wrong.
    pub fn new(model: Model, bios: Vec<u8>) -> Result<Self, MachineError> {
        let mut runtime = Self::blank(model);
        runtime.set_bios(bios)?;
        Ok(runtime)
    }

    /// Build from a profile firmware set.
    ///
    /// # Errors
    ///
    /// Returns an error if firmware validation fails.
    pub fn from_firmware(model: Model, firmware: &FirmwareSet<'_>) -> Result<Self, MachineError> {
        let profile = profile_for(model);
        firmware.validate_for_profile(&profile)?;
        let bytes =
            firmware
                .bytes(BIOS_FIRMWARE_ID)
                .ok_or_else(|| MachineError::MissingFirmware {
                    id: BIOS_FIRMWARE_ID.to_owned(),
                })?;
        Self::new(model, bytes.to_vec())
    }

    /// Replace the ROM image and rebuild the wrapped machine.
    ///
    /// # Errors
    ///
    /// Returns `MachineError::InvalidFirmware` if the ROM size is wrong.
    pub fn set_bios(&mut self, bios: Vec<u8>) -> Result<(), MachineError> {
        if bios.len() != BIOS_SIZE {
            return Err(MachineError::InvalidFirmware {
                id: BIOS_FIRMWARE_ID.to_owned(),
                reason: format!("ROM is {} bytes; expected {BIOS_SIZE}", bios.len()),
            });
        }
        self.bios_bytes = Some(bios);
        self.rebuild_machine();
        Ok(())
    }

    /// Insert a cart ROM (replaces any existing).
    ///
    /// # Errors
    ///
    /// Returns `MachineError::InvalidMedia` if the cart exceeds the 16 KB ceiling.
    pub fn insert_cartridge(&mut self, rom: Vec<u8>) -> Result<(), MachineError> {
        if rom.len() > CART_CEILING {
            return Err(MachineError::InvalidMedia {
                slot: "cartridge-1".to_owned(),
                reason: format!(
                    "cart is {} bytes; SVI-328 ceiling is {CART_CEILING}",
                    rom.len()
                ),
            });
        }
        self.cart_bytes = Some(rom.clone());
        if let Some(machine) = self.machine.as_mut() {
            machine.insert_cart(rom);
        }
        Ok(())
    }

    /// Insert an SVI CAS image and leave the deck stopped until the firmware
    /// enables its active-low motor line.
    ///
    /// # Errors
    ///
    /// Returns `MachineError::InvalidMedia` when the marker-delimited image is
    /// malformed.
    pub fn insert_cassette(&mut self, bytes: &[u8]) -> Result<(), MachineError> {
        let image = format198x_spectravideo_svi_cas::decode(bytes).map_err(|reason| {
            MachineError::InvalidMedia {
                slot: "tape-1".to_owned(),
                reason: reason.to_string(),
            }
        })?;
        let media = CassetteMedia::from_blocks(&image.into_blocks());
        if let Some(machine) = self.machine.as_mut() {
            machine.insert_cassette_media(&media);
        }
        self.cassette_media = Some(media);
        Ok(())
    }

    #[must_use]
    pub fn machine(&self) -> Option<&Svi328> {
        self.machine.as_ref()
    }

    pub fn machine_mut(&mut self) -> Option<&mut Svi328> {
        self.machine.as_mut()
    }

    #[must_use]
    pub fn model(&self) -> Model {
        self.model
    }

    pub(crate) fn set_time(&mut self, time: MachineTime) {
        self.time = time;
    }

    /// Whether a cartridge is held by this runtime, including before firmware loads.
    #[must_use]
    pub fn cartridge_loaded(&self) -> bool {
        self.cart_bytes.is_some()
    }

    pub(crate) fn cart_bytes(&self) -> Option<&[u8]> {
        self.cart_bytes.as_deref()
    }

    /// Install a machine restored from a snapshot, re-deriving the host RGBA
    /// framebuffer from its live state. Replaces the cold-boot rebuild on the
    /// restore path so the resumed machine keeps its CPU/VDP/PSG/PPI/RAM state.
    pub(crate) fn set_machine(&mut self, machine: Option<Svi328>) {
        // Restore is authoritative for reset inputs, including their absence.
        // Capturing the waveform leaves its live motor/cursor/phase untouched.
        self.bios_bytes = machine.as_ref().map(|m| m.firmware_rom().to_vec());
        self.cart_bytes = machine.as_ref().and_then(|m| {
            let bytes = m.cartridge_rom();
            (!bytes.is_empty()).then(|| bytes.to_vec())
        });
        self.cassette_media = machine.as_ref().and_then(Svi328::cassette_media);
        self.machine = machine;
        self.update_rgba_framebuffer();
    }

    fn rebuild_machine(&mut self) {
        let Some(bios) = self.bios_bytes.clone() else {
            self.machine = None;
            return;
        };
        let mut machine = Svi328::new(self.model, bios);
        if let Some(rom) = self.cart_bytes.clone() {
            machine.insert_cart(rom);
        }
        if let Some(media) = &self.cassette_media {
            machine.insert_cassette_media(media);
        }
        self.machine = Some(machine);
        self.update_rgba_framebuffer();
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

impl emu198x_shell::FamilyRuntime for Svi328Runtime {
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
            env_var: Some("EMU198X_SVI_328_ROM_DIR"),
            dirs: &["spectravideo-svi-328"],
        }
    }

    fn firmware_sources(model: Model) -> Vec<emu198x_shell::FirmwareSource> {
        model.firmware_sources()
    }

    fn from_firmware(model: Model, firmware: &FirmwareSet<'_>) -> Result<Self, MachineError> {
        Self::from_firmware(model, firmware)
    }

    fn native_frame_ticks(&self) -> u64 {
        self.model.frame_ticks()
    }
}

impl Svi328Runtime {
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
            if !one_frame || completed {
                host.frame_sink.push_frame(FramePacket {
                    signal: None,
                    timestamp: self.time,
                    format: PixelFormat::Rgba8888,
                    width: vdp_region(self.model).framebuffer_width(),
                    height: vdp_region(self.model).framebuffer_height(),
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
                sample_rate: AUDIO_SAMPLE_RATE,
                channels: 1,
                samples: &audio,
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

impl MachineCore for Svi328Runtime {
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
                ("tape-1", MediaKind::Tape) => {
                    self.insert_cassette(image.bytes)?;
                }
                (slot, MediaKind::Tape) => {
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
    /// The TMS9918 family drove a television through a colour-subcarrier
    /// crystal, so its dots are not square: 8:7 on the NTSC parts, about
    /// 1.382 on the PAL TMS9929A. Presenting the 288x240 framebuffer unstretched
    /// claimed otherwise.
    fn display(&self) -> Option<Display> {
        Display::television_for_region(
            self.profile().region,
            emu198x_ti_tms9918::PAL_DOT_CLOCK_HZ,
            emu198x_ti_tms9918::NTSC_DOT_CLOCK_HZ,
        )
    }

    fn capabilities(&self) -> CapabilitySet {
        self.profile.capabilities.clone()
    }
    emu198x_shell::debug_target_hooks!();

    fn keyboard_target(&self) -> Option<&dyn emu198x_shell::KeyboardTarget> {
        self.machine
            .is_some()
            .then_some(&KEYBOARD as &dyn emu198x_shell::KeyboardTarget)
    }

    fn watch_target(&self) -> Option<&dyn emu198x_shell::WatchTarget> {
        self.machine
            .is_some()
            .then_some(self as &dyn emu198x_shell::WatchTarget)
    }
    fn watch_target_mut(&mut self) -> Option<&mut dyn emu198x_shell::WatchTarget> {
        if self.machine.is_some() {
            Some(self as &mut dyn emu198x_shell::WatchTarget)
        } else {
            None
        }
    }
}

emu198x_shell::impl_z80_debug_primitives!(Svi328Runtime);

// AY register-write watch. The SVI-328 has no memory-write watch, so only the
// AY surface is implemented; the shared `watch_ay_*` tools drive it.
impl emu198x_shell::WatchTarget for Svi328Runtime {
    fn supports_ay_watch(&self) -> bool {
        true
    }

    fn start_ay_watch(&mut self) -> Result<u32, emu198x_shell::WatchError> {
        match self.machine.as_mut() {
            Some(m) => Ok(m.start_ay_write_watch()),
            None => Err(emu198x_shell::WatchError::Unsupported),
        }
    }

    fn clear_ay_watch(&mut self) -> (bool, u32) {
        let Some(m) = self.machine.as_mut() else {
            return (false, 0);
        };
        let captured = m.ay_write_watch_records().map_or(0, |r| r.len() as u32);
        let had_watch = m.ay_write_watch_records().is_some();
        m.stop_ay_write_watch();
        (had_watch, captured)
    }

    fn ay_watch_records(&self) -> Option<Vec<emu198x_shell::WatchAyRecord>> {
        self.machine
            .as_ref()?
            .ay_write_watch_records()
            .map(|records| {
                records
                    .iter()
                    .map(|r| emu198x_shell::WatchAyRecord {
                        pc: u32::from(r.pc),
                        register: r.register,
                        value: r.value,
                    })
                    .collect()
            })
    }
}
