//! Runtime wrapper for the Acorn Atom.

use common_acorn_cassette::TapePulse;
use emu198x_shell::{
    AudioPacket, CapabilitySet, ControlCommand, FirmwareSet, FramePacket, HostIo, MachineCore,
    MachineError, MachineProfile, MachineTime, MediaKind, MediaSet, PixelFormat, ResetKind,
    RunResult, StopReason,
};
use machine_acorn_atom::AcornAtom;

use crate::input::apply_input_event;
use crate::profiles::{BIOS_FIRMWARE_ID, Model, profile_for};
use crate::snapshot;
use emu198x_shell::display::Display;

const BIOS_SIZE: usize = 24 * 1024;
const AUDIO_SAMPLE_RATE: u32 = 48_000;

/// This machine's keyboard for the shared `press_key` / `type_string` tools:
/// the standard layout, backed by this machine's own key-name resolver so a
/// character it cannot type is refused rather than silently dropped (#1196).
/// The Atom needs at least three frames between keystrokes; the shared
/// default leaves two, so `type_string` dropped **every second character**
/// while reporting the full count. `PRINT 2+3*4` arrived as `PIT234` and
/// BASIC answered `ERROR 94`.
///
/// Measured on the real ROM by pressing six keys with a varying gap: one and
/// two frames give `ACE` from `ABCDEF`, three and four give all six. These
/// values sit comfortably above that floor and match the ZX81's, which has
/// the same fault for the same reason.
const ATOM_KEY_TIMING: emu198x_shell::KeyTiming = emu198x_shell::KeyTiming {
    default_hold_frames: 5,
    max_hold_frames: 600,
    press_settle_frames: 2,
    inter_key_settle_frames: 8,
    repeat_settle_frames: 8,
    default_type_settle_frames: 20,
};

static KEYBOARD: emu198x_shell::StandardKeyboard =
    emu198x_shell::StandardKeyboard::new(ATOM_KEY_TIMING, crate::input::knows_key_name);

pub struct AtomRuntime {
    profile: MachineProfile,
    model: Model,
    machine: Option<AcornAtom>,
    bios_bytes: Option<Vec<u8>>,
    /// The mounted cassette's decoded waveform, kept so it survives a reset's
    /// machine rebuild (the tape stays in the deck across a reset).
    tape_pulses: Option<Vec<TapePulse>>,
    /// The plugged `$A000` utility ROM, kept so it survives a reset's rebuild.
    utility_rom: Option<Vec<u8>>,
    time: MachineTime,
    rgba_framebuffer: Vec<u8>,
    rgba_width: u32,
    rgba_height: u32,
}

impl AtomRuntime {
    #[must_use]
    pub fn blank(model: Model) -> Self {
        Self {
            profile: profile_for(model),
            model,
            machine: None,
            bios_bytes: None,
            tape_pulses: None,
            utility_rom: None,
            time: MachineTime::default(),
            rgba_framebuffer: Vec::new(),
            rgba_width: 0,
            rgba_height: 0,
        }
    }

    /// Build directly from a 24 KB combined ROM.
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

    #[must_use]
    pub fn machine(&self) -> Option<&AcornAtom> {
        self.machine.as_ref()
    }

    pub fn machine_mut(&mut self) -> Option<&mut AcornAtom> {
        self.machine.as_mut()
    }

    /// Encode any cassette `SAVE` captured since the last call as a `.uef` image,
    /// or `None` if nothing has been written. The machine captures the COS's
    /// PC0/PC1 output waveform; this demodulates it back to data blocks and writes
    /// a plain UEF (mirrors the Spectrum's `flush_tape_image` / C64 `save_disk`).
    pub fn flush_tape_image(&mut self) -> Option<Vec<u8>> {
        // ~2 s of 2400 Hz carrier per block: a 256-cycle (107 ms) leader is too
        // short for the COS to re-acquire on LOAD; this matches a real tape.
        const LEADER_CYCLES: u16 = 4800;
        let machine = self.machine.as_mut()?;
        let pulses = machine.take_tape_output();
        let blocks = common_acorn_cassette::demodulate_blocks(pulses);
        if blocks.is_empty() {
            return None;
        }
        Some(common_acorn_cassette::uef::encode_blocks(
            &blocks,
            LEADER_CYCLES,
        ))
    }

    /// Drain the bytes the COS has strobed to the Centronics printer (6522 VIA at
    /// `$B800`) since the last call, or `None` if nothing was printed. The runtime
    /// writes them to a file, mirroring `flush_tape_image`.
    pub fn flush_printer_output(&mut self) -> Option<Vec<u8>> {
        let bytes = self.machine.as_mut()?.take_printer_output();
        if bytes.is_empty() {
            return None;
        }
        Some(bytes)
    }

    #[must_use]
    pub fn model(&self) -> Model {
        self.model
    }

    pub(crate) fn set_time(&mut self, time: MachineTime) {
        self.time = time;
    }

    /// Install a machine restored from a snapshot, re-deriving the host RGBA
    /// framebuffer from its live state. Replaces the cold-boot rebuild on the
    /// restore path so the resumed machine keeps its CPU/PPI/VDG/RAM state. The
    /// framebuffer sizing mirrors `rebuild_machine` — `blank()` starts with an
    /// empty buffer, so sizing it here is load-bearing (else the repaint panics).
    pub(crate) fn set_machine(&mut self, machine: Option<AcornAtom>) {
        if let Some(machine) = &machine {
            let width = machine.framebuffer_width();
            let height = machine.framebuffer_height();
            self.rgba_width = width;
            self.rgba_height = height;
            self.rgba_framebuffer = vec![0; (width * height * 4) as usize];
        }
        self.machine = machine;
        self.update_rgba_framebuffer();
    }

    fn rebuild_machine(&mut self) {
        let Some(bios) = self.bios_bytes.clone() else {
            self.machine = None;
            return;
        };
        let mut machine = AcornAtom::new(bios, self.model.ram_bytes());
        // Re-mount the cassette so a reset doesn't eject the tape.
        if let Some(pulses) = &self.tape_pulses {
            machine.insert_tape(pulses.clone());
        }
        // Re-plug the utility ROM so a reset keeps the toolkit in its slot.
        if let Some(rom) = &self.utility_rom {
            machine.insert_utility_rom(rom.clone());
        }
        let width = machine.framebuffer_width();
        let height = machine.framebuffer_height();
        self.rgba_width = width;
        self.rgba_height = height;
        self.rgba_framebuffer = vec![0; (width * height * 4) as usize];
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

impl emu198x_shell::FamilyRuntime for AtomRuntime {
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
            env_var: Some("EMU198X_ACORN_ATOM_ROM_DIR"),
            dirs: &["acorn-atom"],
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

impl AtomRuntime {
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
                    width: self.rgba_width,
                    height: self.rgba_height,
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

impl MachineCore for AtomRuntime {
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
            let slot = image.slot.as_ref();
            match image.kind {
                MediaKind::Tape if slot == "tape-1" => {
                    let tape =
                        common_acorn_cassette::uef::parse(image.bytes).map_err(|reason| {
                            MachineError::InvalidMedia {
                                slot: slot.to_owned(),
                                reason: reason.to_string(),
                            }
                        })?;
                    if let Some(machine) = self.machine.as_mut() {
                        machine.insert_tape(tape.pulses.clone());
                    }
                    self.tape_pulses = Some(tape.pulses);
                }
                MediaKind::Program if slot == "program-1" => {
                    let atm = format198x_acorn_atom_atm::parse(image.bytes).map_err(|reason| {
                        MachineError::InvalidMedia {
                            slot: slot.to_owned(),
                            reason: reason.to_string(),
                        }
                    })?;
                    if let Some(machine) = self.machine.as_mut() {
                        // Auto-run programs (exec in low RAM); load screen images
                        // (exec in video RAM) without jumping into them.
                        let autorun = atm.exec_address < 0x8000;
                        if !machine.load_program(
                            atm.load_address,
                            &atm.payload,
                            atm.exec_address,
                            autorun,
                        ) {
                            return Err(MachineError::InvalidMedia {
                                slot: slot.to_owned(),
                                reason: format!(
                                    "program at ${:04X} ({} bytes) does not fit in RAM",
                                    atm.load_address,
                                    atm.payload.len()
                                ),
                            });
                        }
                    }
                }
                MediaKind::Cartridge if slot == "rom-pack-1" => {
                    if image.bytes.len() > 0x1000 {
                        return Err(MachineError::InvalidMedia {
                            slot: slot.to_owned(),
                            reason: format!(
                                "utility ROM is {} bytes; the $A000 slot is 4 KB",
                                image.bytes.len()
                            ),
                        });
                    }
                    if let Some(machine) = self.machine.as_mut() {
                        machine.insert_utility_rom(image.bytes.to_vec());
                    }
                    self.utility_rom = Some(image.bytes.to_vec());
                }
                _ => {
                    return Err(MachineError::UnknownMediaSlot {
                        slot: slot.to_owned(),
                    });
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
    /// Two pixels per 3.58 MHz clock period, which the VDG's own documented
    /// figures give: 128 active clock periods carrying 256 pixels.
    fn display(&self) -> Option<Display> {
        Display::television_for_region(
            self.profile().region,
            emu198x_motorola_vdg_6847::PAL_PIXEL_CLOCK_HZ,
            emu198x_motorola_vdg_6847::NTSC_PIXEL_CLOCK_HZ,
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
}

emu198x_shell::impl_6502_debug_primitives!(AtomRuntime);

#[cfg(test)]
mod tests {
    use super::{ATOM_KEY_TIMING, KEYBOARD};
    use emu198x_shell::KeyboardTarget;

    /// The measured floor is a three-frame gap between keystrokes; at two the
    /// Atom drops every second one and `type_string` still reports the full
    /// count. These are the values measurement chose — pinned exactly, so
    /// lowering any of them takes a deliberate edit and a new measurement.
    #[test]
    fn the_timing_is_the_one_that_was_measured() {
        assert_eq!(ATOM_KEY_TIMING.inter_key_settle_frames, 8);
        assert_eq!(ATOM_KEY_TIMING.repeat_settle_frames, 8);
        assert_eq!(ATOM_KEY_TIMING.default_hold_frames, 5);
        assert_eq!(ATOM_KEY_TIMING.press_settle_frames, 2);
    }

    /// This machine needs its own timing; inheriting the shared defaults is
    /// exactly the bug. Read it back through the keyboard the shell actually
    /// uses, so wiring the fast defaults back in fails here even if the
    /// constant above survives.
    #[test]
    fn the_keyboard_uses_the_slow_timing_not_the_shared_default() {
        let timing = KEYBOARD.key_timing();
        let shared = emu198x_shell::STANDARD_KEY_TIMING;
        assert_eq!(timing.inter_key_settle_frames, 8);
        assert_ne!(
            timing.inter_key_settle_frames, shared.inter_key_settle_frames,
            "the Atom is back on the shared gap, which drops every second key"
        );
    }
}
