//! Per-variant trait + impls for the Amiga family.
//!
//! Every implemented board and region has a fixed owner over shared
//! OCS-shaped, ECS or AGA wiring. RAM,
//! firmware and add-ons remain configurations of their selected board.
//! The generic runtime keeps the rich debug and query surfaces shared.
//! See `decisions/amiga-remaining-board-owners.md`.

use common_commodore_amiga_aga::{
    A1200Core, AmigaA1200Snapshot, Configuration as A1200Configuration,
};
use common_commodore_amiga_ecs::{Configuration as EcsConfiguration, EcsCore};
use emu198x_peripheral_commodore_amiga_floppy::Adf;
use emu198x_shell::QueryError;
use gvp_a530::A530Config;
use machine_commodore_amiga_a1200_ntsc::AmigaA1200 as AmigaA1200Ntsc;
use machine_commodore_amiga_a1200_pal::AmigaA1200 as AmigaA1200Pal;
// `CiaExt::power_led` — the LED-filter gate. The trait is re-exported
// identically by every Amiga machine crate (it originates in
// `common_commodore_amiga::cia`); one import covers every board.
use common_commodore_amiga_ecs::AmigaEcsSnapshot;
use common_commodore_amiga_ecs::CiaExt;
use common_commodore_amiga_ocs::{
    AgnusRegion, AutoconfigBoard, AutoconfigState, Configuration as OcsConfiguration, FB_HEIGHT,
    FB_WIDTH, OcsCore, OcsSnapshot,
};
use motorola_68000::CpuModel;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use common_commodore_amiga::{ParallelPort, PcmciaSlotSave, RamCard};
use emu198x_commodore_gayle::{CompactFlashCard, GayleIdeState, IdeGeometry};

use crate::hard_disk;
use crate::live_access::AmigaLiveAccess;
use crate::printer::PrinterOutput;
use crate::queries::{aga_snapshot, chip_field, is_chip, resolve_chip_query};
use crate::{
    A500_NTSC_CCK_HZ, A500_PAL_CCK_HZ, Accelerator, AmigaConfig, AmigaRuntime, CpuTraceEntry, Model,
};

/// Candidate states may contain only targets connected to the live driver.
/// Keep identity validation separate: component stages support the complete
/// approved pipeline while its machine adapters are connected incrementally.
fn validate_live_dma_pipeline(agnus: &emu198x_commodore_agnus_ocs::Agnus) -> Result<(), String> {
    agnus.validate_timing_strobes()?;
    agnus.validate_display_dma_sequencer()?;
    agnus.validate_ddf_register_stage()?;
    agnus.validate_pending_blitter_start()?;
    let pipeline = agnus.dma_pipeline();
    pipeline.validate()?;
    // A snapshot cannot interrupt the atomic chipset work preceding CPU edges.
    if pipeline.service().is_some() && !pipeline.service_was_claimed() {
        return Err("saved DMA service has not retired".into());
    }
    Ok(())
}

/// The scroll Denise's comparators still use and for how many ticks, then the
/// planes still finishing a word and the ticks left at the hires clock.
pub type DeniseShifterStages = (Option<(u16, u8)>, (u8, u8));

/// Per-variant machine surface for the Amiga family.
///
/// Implemented by every concrete machine type that wants to plug
/// into `AmigaRuntime<M>`. The trait is deliberately agnostic to:
///
///   * which supported Motorola CPU is running through `ActiveCpu`
///   * which chipset is producing the chipset framebuffer (OCS,
///     ECS, or AGA today; SAGA remains a future chip-stack
///     replacement rather than an OCS wrapper)
///   * which graphics output is in use (chipset-only today; RTG
///     cards arrive via a slotted framebuffer accessor without
///     reshaping the trait)
pub trait AmigaMachine {
    /// Chipset framebuffer width in pixels (Denise / Lisa / SAGA
    /// video output, before any host-side scaling).
    const CHIPSET_FB_WIDTH: u32;

    /// Chipset framebuffer height in pixels.
    const CHIPSET_FB_HEIGHT: u32;

    /// Snapshot envelope for the chip stack. Encoded by serde +
    /// postcard inside the runtime's snapshot envelope.
    type Snapshot: Serialize + DeserializeOwned;

    /// C1 bus-cycle state held in a snapshot. It travels as the envelope's
    /// trailing field, outside the machine payload's serde layout.
    fn snapshot_c1_bus_sync(state: &Self::Snapshot) -> common_commodore_amiga::c1_sync::C1BusSync;

    /// Install C1 bus-cycle state read from the envelope.
    fn set_snapshot_c1_bus_sync(
        state: &mut Self::Snapshot,
        sync: common_commodore_amiga::c1_sync::C1BusSync,
    );

    /// The 68000's prefetch interrupt latch held in a snapshot. It travels in
    /// the envelope's tail, outside the machine payload's serde layout.
    fn snapshot_prefetch_interrupt_level(state: &Self::Snapshot) -> Option<u8>;

    /// Install the prefetch interrupt latch read from the envelope.
    ///
    /// # Errors
    /// A level above 7 does not fit the three IPL lines.
    fn restore_snapshot_prefetch_interrupt_level(
        state: &mut Self::Snapshot,
        level: Option<u8>,
    ) -> Result<(), String>;

    /// Paula's IPL output stage held in a snapshot. It travels in the
    /// envelope's tail, outside the machine payload's serde layout.
    fn snapshot_paula_ipl_stage(
        state: &Self::Snapshot,
    ) -> common_commodore_amiga::paula_ipl::PaulaIplStage;

    /// Install Paula's IPL output stage read from the envelope.
    fn set_snapshot_paula_ipl_stage(
        state: &mut Self::Snapshot,
        stage: common_commodore_amiga::paula_ipl::PaulaIplStage,
    );

    /// The beam readback held by ERSY, stored in the runtime envelope.
    fn snapshot_ersy_beam_readback(state: &Self::Snapshot) -> Option<[u16; 2]>;

    /// Restore held readback or seed an older save from its beam position.
    fn restore_snapshot_ersy_beam_readback(state: &mut Self::Snapshot, readback: Option<[u16; 2]>);

    /// A Copper jump strobed while Copper DMA was off, stored in the runtime
    fn snapshot_blitter_b_shift_latch(state: &Self::Snapshot) -> Option<(u16, u16)>;

    fn restore_snapshot_blitter_b_shift_latch(
        state: &mut Self::Snapshot,
        latch: Option<(u16, u16)>,
    );

    /// The last word the blitter made for D, stored in the runtime envelope.
    fn snapshot_blitter_d_hold(state: &Self::Snapshot) -> u16;

    fn restore_snapshot_blitter_d_hold(state: &mut Self::Snapshot, word: u16);

    /// Whether sprite DMA was enabled as each of the last two CCKs ended,
    /// stored in the runtime envelope.
    fn snapshot_sprite_enable_history(state: &Self::Snapshot) -> [bool; 2];

    /// Restore that history. `None`, for a save before version 75, takes the
    /// current setting.
    fn restore_snapshot_sprite_enable_history(
        state: &mut Self::Snapshot,
        history: Option<[bool; 2]>,
    );

    /// Denise's BPLCON writes still on their way to the shifters, stored in the
    /// runtime envelope.
    fn snapshot_denise_shifter_stages(state: &Self::Snapshot) -> DeniseShifterStages;

    /// Restore them. A save before version 85 had none in flight.
    fn restore_snapshot_denise_shifter_stages(
        state: &mut Self::Snapshot,
        stages: DeniseShifterStages,
    );

    /// What the 8372A and Alice bitplane run logic remembers from earlier
    /// CCKs, packed, stored in the runtime envelope.
    fn snapshot_display_gate_delay(state: &Self::Snapshot) -> u8;

    /// Restore that state. `None`, for a save before version 77, takes the
    /// current settings.
    fn restore_snapshot_display_gate_delay(
        state: &mut Self::Snapshot,
        delay: Option<u8>,
    ) -> Result<(), String>;

    /// The 68000's interrupt level history, stored in the runtime envelope.
    fn snapshot_interrupt_level_history(
        state: &Self::Snapshot,
    ) -> motorola_68000::interrupt_sample::InterruptLevelHistory;

    /// Install that history. A save before version 78 keeps the empty one
    /// its machine payload decodes with.
    fn restore_snapshot_interrupt_level_history(
        state: &mut Self::Snapshot,
        history: motorola_68000::interrupt_sample::InterruptLevelHistory,
    );

    /// Blitter interrupts between Agnus and INTREQ, stored in the runtime
    /// envelope.
    fn snapshot_blitter_interrupt_stage(
        state: &Self::Snapshot,
    ) -> common_commodore_amiga::BlitterInterruptStage;

    /// Restore the blitter interrupts between Agnus and INTREQ.
    fn set_snapshot_blitter_interrupt_stage(
        state: &mut Self::Snapshot,
        stage: common_commodore_amiga::BlitterInterruptStage,
    );

    /// envelope.
    fn snapshot_copper_pending_jump(state: &Self::Snapshot) -> Option<u8>;

    /// Restore a Copper jump strobed while Copper DMA was off.
    fn restore_snapshot_copper_pending_jump(
        state: &mut Self::Snapshot,
        jump: Option<u8>,
    ) -> Result<(), String>;

    /// The size in KiB of each generic Zorro II RAM board in a save, for a
    /// machine that can hold several.
    fn snapshot_fast_boards_kb(_state: &Self::Snapshot) -> Vec<u32> {
        Vec::new()
    }

    /// Upgrade the one legacy v66 board flag while retaining all other fields.
    fn migrate_v66_snapshot(_state: &mut Self::Snapshot, _config: AmigaConfig) {}

    /// Upgrade the pre-v68 A2000 clock fitting without changing its history.
    /// Applied after the v66 step when reading either v66 or v67.
    fn migrate_v67_snapshot(_state: &mut Self::Snapshot, _config: AmigaConfig) {}

    /// Fill the Paula IPL output stage of a save before version 74, which
    /// held a shorter stage or none. Applied after the earlier steps when
    /// reading versions 66 to 73.
    fn settle_snapshot_paula_ipl_stage(state: &mut Self::Snapshot);

    // ---------- clock / lifecycle ----------

    /// Build a fresh chip stack from firmware and canonical construction
    /// configuration. Snapshot restore uses this to validate a candidate
    /// machine without touching the live one.
    fn build(firmware: &[u8], config: AmigaConfig) -> Self
    where
        Self: Sized;

    /// Rebuild the chip stack from scratch using the supplied firmware
    /// and canonical construction configuration. Drives
    /// `MachineCore::reset`.
    fn rebuild(&mut self, firmware: &[u8], config: AmigaConfig)
    where
        Self: Sized,
    {
        *self = Self::build(firmware, config);
    }

    /// Whether the machine has IDE media outside the saved-state layout.
    fn has_ide_media(&self) -> bool {
        false
    }

    /// Attach a raw image to the board's IDE connector.
    fn attach_ide(
        &mut self,
        _image: Vec<u8>,
        _geometry: IdeGeometry,
        _writable: bool,
    ) -> Result<(), String> {
        Err("the board has no IDE connector".into())
    }

    /// Capture the mounted drive's media and task file.
    fn ide_snapshot(&self) -> Option<GayleIdeState> {
        None
    }

    /// Restore an IDE device on a fresh board candidate.
    fn restore_ide_snapshot(&mut self, _state: GayleIdeState) -> Result<(), String> {
        Err("the board has no attachable IDE device".into())
    }

    /// Borrow the writable IDE image when no write is in flight.
    fn export_writable_ide(&self) -> Option<&[u8]> {
        None
    }

    /// The PCMCIA slot, outside the saved-state layout. `None` while the slot is
    /// empty and not held in reset, and on a board without one.
    fn save_pcmcia_slot(&self) -> Option<PcmciaSlotSave> {
        None
    }

    /// Restore the PCMCIA slot on a fresh board candidate.
    fn restore_pcmcia_slot(&mut self, _save: PcmciaSlotSave) -> Result<(), String> {
        Err("the board has no PCMCIA slot".into())
    }

    /// The CompactFlash card in the PCMCIA slot.
    fn compact_flash(&self) -> Option<&CompactFlashCard> {
        None
    }

    /// Put a CompactFlash card in the PCMCIA slot, in place of any card there.
    fn insert_compact_flash(&mut self, _card: CompactFlashCard) -> Result<(), String> {
        Err("only an A600 or A1200 has a PCMCIA slot".into())
    }

    /// Keep the PCMCIA card of the board that a loaded save replaces.
    fn keep_pcmcia_card_from(&mut self, _previous: &mut Self)
    where
        Self: Sized,
    {
    }

    /// Advance the machine by one tick (master / 4 = half-CCK).
    fn tick(&mut self);

    /// Advance either to the next CPU instruction boundary or through one
    /// complete system tick when no boundary is crossed.
    ///
    /// Faster processors may return at a boundary while retaining later CPU
    /// edges from the same system tick. The next call resumes those edges
    /// before advancing the chipset.
    fn advance_to_cpu_boundary(&mut self) -> bool;

    /// Drain every CPU instruction boundary retained by the machine.
    ///
    /// The queue decouples CPU edges from runtime observations: a faster
    /// processor can cross multiple instruction boundaries during one Amiga
    /// system tick, and the runtime must preserve each one for tracing.
    fn drain_cpu_boundaries(&mut self) -> impl Iterator<Item = CpuTraceEntry>;

    /// Nominal number of machine ticks in one video field for this variant:
    /// the long field LOF selects without interlace. PAL = 313 lines × 227
    /// CCK × 2 ticks/CCK = 142,102; NTSC averages 119,665 over its
    /// alternating 263-line fields. The runtime uses this as its host
    /// pacing quantum; actual field delivery follows
    /// [`Self::video_field_count`] because LOF and interlace decide each
    /// field's length.
    fn frame_ticks(&self) -> u64;

    /// Number of video fields completed by the display pipeline.
    ///
    /// This counter is the authoritative output boundary. It prevents runtime
    /// frame delivery from cutting a long interlace field short when guest
    /// software changes `LACE` during the field, and from publishing after
    /// Agnus wraps while Denise still owns carried pixels from the prior row.
    fn video_field_count(&self) -> u64;

    /// Let the display fall behind while the runtime only advances time.
    ///
    /// The runtime turns this off, which completes the picture, before it
    /// reads the framebuffer or returns. A machine may ignore it.
    fn set_display_deferral(&mut self, enabled: bool) {
        let _ = enabled;
    }

    /// Master CCK rate in Hz. Used by the runtime to downsample
    /// Paula audio to the host sample rate. PAL ≈ 3,546,895.
    fn cck_hz(&self) -> u64;

    // ---------- video ----------

    /// Borrow the chipset framebuffer as ARGB pixels. Length always
    /// equals `CHIPSET_FB_WIDTH * CHIPSET_FB_HEIGHT`.
    fn chipset_framebuffer(&self) -> &[u32];

    // ---------- audio ----------

    /// One stereo audio sample (left, right) at the current CCK.
    /// The runtime's resampler invokes this every machine tick so
    /// the sample stream is continuous across frame boundaries.
    fn mix_audio_stereo(&self) -> (f32, f32);

    /// A value that only changes when [`Self::mix_audio_stereo`] might,
    /// provided the host's audio controls stay the same.
    fn audio_output_levels(&self) -> u64;

    /// Whether the switchable LED audio filter is currently engaged —
    /// CIA-A's power-LED line (PRA bit 1) is bright. The runtime feeds
    /// this to Paula's analog filter chain each host sample.
    fn led_filter_engaged(&self) -> bool;

    // ---------- input ----------

    fn key_event(&mut self, code: u8, pressed: bool);
    fn move_mouse_port0(&mut self, dx: i32, dy: i32);
    fn set_mouse_button_port0(&mut self, button: &str, pressed: bool);
    fn set_joystick_control(&mut self, port: u8, name: &str, pressed: bool);

    /// Fit or remove the four-player adapter in the parallel port.
    fn set_parallel_joysticks(&mut self, fitted: bool);

    /// The parallel port, and whatever is plugged into it.
    fn parallel_port(&self) -> &ParallelPort;

    /// Change what is plugged into the parallel port, or its state.
    fn change_parallel_port<R>(&mut self, change: impl FnOnce(&mut ParallelPort) -> R) -> R;

    /// The joysticks a saved state keeps in the envelope's tail.
    fn extra_joysticks(&self) -> common_commodore_amiga::ExtraJoysticks;

    /// Restore them on a machine whose state is already in place.
    fn restore_extra_joysticks(&mut self, joysticks: common_commodore_amiga::ExtraJoysticks);

    /// Unplug the controllers from both ports, or plug them back in.
    fn set_controller_ports_empty(&mut self, empty: bool);

    /// The charge on the ports' button lines, also in the envelope's tail.
    fn pot_charge(&self) -> common_commodore_amiga_ocs::PotCharge;

    /// Restore it on a machine whose state is already in place.
    fn restore_pot_charge(&mut self, charge: common_commodore_amiga_ocs::PotCharge);

    /// Words in flight on the serial port, also in the envelope's tail.
    fn serial_port(&self) -> common_commodore_amiga_ocs::SerialPort;

    /// Restore it on a machine whose state is already in place.
    fn restore_serial_port(&mut self, port: common_commodore_amiga_ocs::SerialPort);

    /// Clocks the CPU still owes its instruction's minimum time, also in the
    /// envelope's tail.
    fn cpu_clocks_owed(&self) -> i32;

    /// Restore it on a machine whose state is already in place.
    fn restore_cpu_clocks_owed(&mut self, clocks: i32);

    /// The last CCK in which the CPU used the chip bus, also in the envelope's
    /// tail. `None` on a machine that keeps no gap between such cycles.
    fn last_cpu_chip_bus_cck(&self) -> Option<u64> {
        None
    }

    /// Restore it on a machine whose state is already in place.
    ///
    /// # Errors
    ///
    /// Returns the reason when the machine can't be in that state.
    fn restore_last_cpu_chip_bus_cck(&mut self, cck: Option<u64>) -> Result<(), String> {
        match cck {
            None => Ok(()),
            Some(_) => Err("this machine keeps no gap between chip-bus cycles".into()),
        }
    }

    // ---------- media ----------

    /// Fit an empty drive at `unit` (DF1 to DF3; DF0 is always fitted).
    /// Returns `false` for a unit beyond DF3.
    fn fit_floppy_drive(&mut self, unit: usize) -> bool;

    /// Whether a drive is fitted at `unit`.
    fn floppy_drive_fitted(&self, unit: usize) -> bool;

    /// Insert an ADF image into the drive at `unit`, fitting the drive if
    /// that position is empty. Leave `change_pending` set for live
    /// insertions and A1000 bootstrap media. Resident-firmware startup and
    /// reset mounts acknowledge the already-present disk instead. Returns
    /// `false`, inserting nothing, for a unit beyond DF3.
    fn insert_floppy(
        &mut self,
        unit: usize,
        adf: Adf,
        change_pending: bool,
        writable: bool,
    ) -> bool;

    /// Reconnect the dynamically dispatched image of the drive at `unit`
    /// after restoring the drive and track-stream state. This must not
    /// model a new insertion. Returns `false` when no drive is fitted there.
    fn reattach_floppy(&mut self, unit: usize, adf: Adf, writable: bool) -> bool;

    /// Eject the disk from the drive at `unit`, leaving the drive fitted.
    fn eject_floppy(&mut self, unit: usize);

    /// Return the current ADF bytes in the drive at `unit`, including
    /// completed guest writes.
    fn floppy_image_bytes(&self, unit: usize) -> Option<Vec<u8>>;

    /// Return the host write permission of the image in the drive at
    /// `unit`, or `None` when it is empty or not fitted.
    fn floppy_image_writable(&self, unit: usize) -> Option<bool>;

    /// Insert an ADF image into DF0; see [`Self::insert_floppy`].
    fn insert_floppy0(&mut self, adf: Adf, change_pending: bool, writable: bool) {
        self.insert_floppy(0, adf, change_pending, writable);
    }

    /// Return DF0's current ADF bytes, including completed guest writes.
    fn floppy0_image_bytes(&self) -> Option<Vec<u8>> {
        self.floppy_image_bytes(0)
    }

    /// Return DF0's host write permission, or `None` when empty.
    fn floppy0_image_writable(&self) -> Option<bool> {
        self.floppy_image_writable(0)
    }

    // ---------- snapshot ----------

    fn snapshot_state(&self) -> Self::Snapshot;
    fn restore_snapshot_state(&mut self, snapshot: Self::Snapshot) -> Result<(), String>;
    /// Confirm that restored machine state still represents the canonical
    /// construction configuration carried by the runtime envelope.
    fn validate_configuration(&self, config: AmigaConfig) -> Result<(), String>;

    // ---------- queries ----------

    /// Static variant-specific query path baseline. The runtime adds shared
    /// paths and recursively discovers every field returned by grouped
    /// side-effect-free snapshots.
    fn variant_query_paths() -> &'static [&'static str];

    /// Resolve a variant-specific query path. Returns `Ok(None)` if
    /// the variant doesn't recognise the path so the runtime can
    /// surface UnknownPath cleanly.
    fn resolve_variant_query(&self, path: &str) -> Result<Option<Value>, QueryError>;
}

struct MachineConfigurationState<'a> {
    region: AgnusRegion,
    agnus_id: u16,
    cpu_model: CpuModel,
    cpu_variant_state_coherent: bool,
    cpu_clock_numerator: u64,
    cpu_clock_denominator: u64,
    cpu_domain_phase_coherent: bool,
    chip_ram_bytes: usize,
    slow_ram_bytes: usize,
    fast_ram: &'a [AutoconfigBoard],
    a530_config: Option<A530Config>,
    a530_ram_bytes: Option<u32>,
    a530_autoconfig_state: Option<AutoconfigState>,
    a530_configuration_coherent: bool,
    synchronized_bridge_present: bool,
    synchronized_bridge_coherent: bool,
    gayle_present: bool,
    gary_gayle_decode_enabled: bool,
}

fn validate_machine_configuration(
    config: AmigaConfig,
    state: MachineConfigurationState<'_>,
) -> Result<(), String> {
    let expected_region = if config.model().is_ntsc() {
        AgnusRegion::Ntsc
    } else {
        AgnusRegion::Pal
    };
    if state.region != expected_region {
        return Err(format!(
            "video region mismatch: machine is {:?}, configuration requires {expected_region:?}",
            state.region
        ));
    }
    let expected_agnus_id = expected_agnus_id(config.model());
    if state.agnus_id != expected_agnus_id {
        return Err(format!(
            "Agnus identity mismatch: machine reports ${:04X}, configuration requires ${expected_agnus_id:04X}",
            state.agnus_id
        ));
    }

    let expected_cpu_model = config.cpu().model();
    if state.cpu_model != expected_cpu_model {
        return Err(format!(
            "CPU mismatch: machine is {:?}, configuration requires {expected_cpu_model:?}",
            state.cpu_model
        ));
    }
    if !state.cpu_variant_state_coherent {
        return Err("processor-family state is not coherent with the active CPU variant".into());
    }

    let system_tick_hz = if config.model().is_ntsc() {
        A500_NTSC_CCK_HZ * 2
    } else {
        A500_PAL_CCK_HZ * 2
    };
    let divisor = greatest_common_divisor(config.cpu().clock_hz(), system_tick_hz);
    let expected_clock_numerator = config.cpu().clock_hz() / divisor;
    let expected_clock_denominator = system_tick_hz / divisor;
    if state.cpu_clock_numerator != expected_clock_numerator
        || state.cpu_clock_denominator != expected_clock_denominator
    {
        return Err(format!(
            "CPU clock mismatch: machine is {}/{}, configuration requires {}/{}",
            state.cpu_clock_numerator,
            state.cpu_clock_denominator,
            expected_clock_numerator,
            expected_clock_denominator
        ));
    }
    if !state.cpu_domain_phase_coherent {
        return Err("partial CPU-domain state is not coherent with its clock".into());
    }

    let ram = config.ram();
    if state.chip_ram_bytes != ram.chip_kb as usize * 1024
        || state.slow_ram_bytes != ram.slow_kb as usize * 1024
    {
        return Err(format!(
            "motherboard RAM mismatch: machine has {} chip/{} slow bytes, configuration requires {} chip/{} slow bytes",
            state.chip_ram_bytes,
            state.slow_ram_bytes,
            ram.chip_kb as usize * 1024,
            ram.slow_kb as usize * 1024
        ));
    }
    let fast_ram_kb: Vec<u32> = state
        .fast_ram
        .iter()
        .map(|board| board.ram_size() / 1024)
        .collect();
    let expected_fast_ram_kb = config.fast_boards_kb();
    if fast_ram_kb != expected_fast_ram_kb {
        return Err(format!(
            "generic Fast RAM mismatch: machine has boards of {fast_ram_kb:?} KiB, configuration requires {expected_fast_ram_kb:?}",
        ));
    }
    if state
        .fast_ram
        .iter()
        .any(|board| !board.configuration_is_coherent() || !board.has_default_fast_ram_identity())
    {
        return Err(
            "generic Fast RAM backing, Autoconfig identity, and configuration disagree".into(),
        );
    }

    let expected_a530 = config
        .accelerator()
        .map(|Accelerator::GvpA530(board)| board);
    if state.a530_config != expected_a530 {
        return Err(format!(
            "GVP A530 mismatch: machine has {:?}, configuration requires {expected_a530:?}",
            state.a530_config
        ));
    }
    let expected_a530_ram_bytes = expected_a530.map(|board| board.ram_size().bytes());
    if state.a530_ram_bytes != expected_a530_ram_bytes {
        return Err(format!(
            "GVP A530 local RAM mismatch: machine has {:?} bytes, configuration requires {expected_a530_ram_bytes:?}",
            state.a530_ram_bytes
        ));
    }
    if state.a530_autoconfig_state.is_some() != expected_a530.is_some() {
        return Err(format!(
            "GVP A530 Autoconfig state mismatch: present={}, expected={}",
            state.a530_autoconfig_state.is_some(),
            expected_a530.is_some()
        ));
    }
    if !state.a530_configuration_coherent {
        return Err("GVP A530 backing, Autoconfig identity, and configuration disagree".into());
    }
    validate_autoconfig_chain(
        state.a530_autoconfig_state,
        state.a530_ram_bytes,
        state.fast_ram,
    )?;
    if state.synchronized_bridge_present != expected_a530.is_some() {
        return Err(format!(
            "synchronized bridge mismatch: present={}, expected={}",
            state.synchronized_bridge_present,
            expected_a530.is_some()
        ));
    }
    if !state.synchronized_bridge_coherent {
        return Err("synchronized bridge state does not belong to the waiting CPU cycle".into());
    }
    let expected_gayle_present = config.model().uses_gayle();
    if state.gayle_present != expected_gayle_present {
        return Err(format!(
            "Gayle mismatch: present={}, configuration requires {expected_gayle_present}",
            state.gayle_present
        ));
    }
    if state.gary_gayle_decode_enabled != expected_gayle_present {
        return Err(format!(
            "Gary/Gayle decode mismatch: enabled={}, configuration requires {expected_gayle_present}",
            state.gary_gayle_decode_enabled
        ));
    }
    Ok(())
}

const fn expected_agnus_id(model: Model) -> u16 {
    if model.is_aga() {
        if model.is_ntsc() { 0x3300 } else { 0x2300 }
    } else if model.is_ecs() || model.uses_fat_agnus_8372a() {
        if model.is_ntsc() { 0x3000 } else { 0x2000 }
    } else if model.is_ntsc() {
        0x1000
    } else {
        0x0000
    }
}

/// Check the boards in chain order, a GVP A530 before the generic ones: each
/// is hidden until the one before it is configured or shut up, and no two may
/// answer at the same address.
fn validate_autoconfig_chain(
    a530_state: Option<AutoconfigState>,
    a530_ram_bytes: Option<u32>,
    fast_ram: &[AutoconfigBoard],
) -> Result<(), String> {
    let a530 = a530_state.zip(a530_ram_bytes);
    let chain: Vec<_> = a530
        .into_iter()
        .chain(
            fast_ram
                .iter()
                .map(|board| (board.state(), board.ram_size())),
        )
        .collect();

    if chain.windows(2).any(|pair| {
        matches!(
            pair[0].0,
            AutoconfigState::Unconfigured | AutoconfigState::WaitingHighBase { .. }
        ) && pair[1].0 != AutoconfigState::Unconfigured
    }) {
        return Err(
            "an Autoconfig board advanced before the one ahead of it left the probe window".into(),
        );
    }

    let mut ranges = Vec::new();
    for (state, size) in chain {
        if let AutoconfigState::Configured { base } = state {
            let end = base.checked_add(size).ok_or_else(|| {
                "an Autoconfig board's mapped range overflows the address space".to_owned()
            })?;
            ranges.push(base..end);
        }
    }
    ranges.sort_by_key(|range| range.start);
    if ranges.windows(2).any(|pair| pair[1].start < pair[0].end) {
        return Err("configured Autoconfig board ranges overlap".into());
    }
    Ok(())
}

const fn greatest_common_divisor(mut lhs: u64, mut rhs: u64) -> u64 {
    while rhs != 0 {
        let remainder = lhs % rhs;
        lhs = rhs;
        rhs = remainder;
    }
    lhs
}

// ===================================================================
// OcsCore<C> impl — fixed A1000, A500 and A2000 owners.
// ===================================================================

macro_rules! amiga_variant_query_paths {
    ($($variant_path:expr),* $(,)?) => {
        &[
    "memory",
    "memory.overlay",
    "cpu",
    "cpu.pc",
    "cpu.sr",
    "cpu.ipl",
    // Folded chip groups (#456). Every top-level field is also
    // advertised as a leaf so discovery never requires guessing a
    // path after inspecting the grouped object.
    "chipset",
    "agnus",
    "denise",
    "copper",
    "scheduler",
    "dma",
    "blitter",
    "paula",
    "cia",
    "rtc",
    "keyboard",
    "gary",
    "expansion",
    "input",
    "debug",
    "disk",
    "chipset.bplcon0",
    "chipset.bplcon3",
    "chipset.dmacon",
    "chipset.adkcon",
    "chipset.color00",
    "chipset.cop1lc",
    "chipset.cop2lc",
    "chipset.copper_pc",
    "chipset.overlay",
    "chipset.ecsena_enabled",
    "chipset.extblken_enabled",
    "chipset.output_ecsena_enabled",
    "chipset.output_extblken_enabled",
    "chipset.blanken_enabled",
    "chipset.programmed_hblank_output_active",
    "agnus.vpos",
    "agnus.hpos",
    "agnus.dmacon",
    "agnus.bplcon0",
    "agnus.blitter_busy",
    "agnus.blitter_busy_visible",
    "agnus.blitter_busy_copper",
    "agnus.blitter_exec_pending",
    "agnus.blitter_startup_ccks_remaining",
    "agnus.blitter_ccks_remaining",
    "agnus.blitter_completion_phase",
    "agnus.blitter_completion_ccks_remaining",
    "agnus.blitter_final_d_pending",
    "agnus.bpl_pt",
    "agnus.blt_apt",
    "agnus.blt_bpt",
    "agnus.blt_cpt",
    "agnus.blt_dpt",
    "agnus.fmode",
    "agnus.bpl_fetch_width",
    "agnus.spr_fetch_width",
    "agnus.diwstrt",
    "agnus.diwstop",
    "agnus.ddfstrt",
    "agnus.ddfstop",
    "agnus.bpl1mod",
    "agnus.bpl2mod",
    "agnus.num_bitplanes",
    "agnus.beamcon0",
    "agnus.htotal",
    "agnus.hsstop",
    "agnus.hbstrt",
    "agnus.hbstop",
    "agnus.vtotal",
    "agnus.vsstop",
    "agnus.vbstrt",
    "agnus.vbstop",
    "agnus.hsstrt",
    "agnus.vsstrt",
    "agnus.diwhigh",
    "agnus.diwhigh_written",
    "agnus.bltsizv",
    "agnus.bltsizh",
    "agnus.programmed_vertical_accessed",
    "agnus.programmed_vblank_active",
    "agnus.programmed_vblank_start_event",
    "agnus.programmed_vblank_stop_event",
    "agnus.programmed_hblank_active",
    "agnus.programmed_hblank_routed_active",
    "agnus.vertical_diw_active",
    "agnus.current_line_ccks",
    "agnus.copper_comparator_hpos",
    "agnus.pal_enabled",
    "agnus.dual_enabled",
    "agnus.varbeamen_enabled",
    "agnus.varvben_enabled",
    "agnus.varvsyen_enabled",
    "agnus.varhsyen_enabled",
    "agnus.cscben_enabled",
    "agnus.varcsyen_enabled",
    "agnus.harddis_enabled",
    "agnus.blanken_enabled",
    "agnus.loldis_enabled",
    "agnus.lpendis_enabled",
    "agnus.csytrue_enabled",
    "agnus.vsytrue_enabled",
    "agnus.hsytrue_enabled",
    "agnus.harddis_hblank_window_active",
    "agnus.vblank_window_active",
    "agnus.hsync_window_active",
    "agnus.vsync_window_active",
    "agnus.sync_pin_hsync",
    "agnus.sync_pin_vsync",
    "agnus.sync_pin_csync",
    "agnus.sync_pin_blank",
    "denise.board_pipeline",
    "denise.board_pipeline.bytes_this_line",
    "denise.board_pipeline.horizontal_counter",
    "denise.board_pipeline.horizontal_counter.current",
    "denise.board_pipeline.horizontal_counter.next",
    "denise.board_pipeline.horizontal_counter.incoming",
    "denise.board_pipeline.horizontal_counter.pending",
    "denise.board_pipeline.horizontal_counter.second_tick",
    "denise.board_pipeline.last_begin_line",
    "denise.board_pipeline.prior_line_raster",
    "denise.board_pipeline.pending_early_writes",
    "denise.board_pipeline.pending_bitplane_dma",
    "denise.palette_12",
    "denise.palette_24",
    "denise.palette_genlock",
    "denise.interlace_active",
    "denise.long_frame",
    "denise.maximum_bitplanes",
    "denise.active_bitplanes",
    "denise.bplcon0",
    "denise.bplcon1",
    "denise.bplcon2",
    "denise.bplcon4",
    "denise.clxcon",
    "denise.clxdat",
    "denise.bitplanes",
    "denise.bitplanes.holding_data",
    "denise.bitplanes.bitplane_fmode",
    "denise.bitplanes.serial_scroll_history",
    "denise.bitplanes.serial_scroll_cursor",
    "denise.bitplanes.serial_clock_phase",
    "denise.bitplanes.serial_clock_phase_even",
    "denise.bitplanes.serial_held_sample",
    "denise.bitplanes.shift_data",
    "denise.bitplanes.shift_data_32",
    "denise.bitplanes.aggregate_shift_count",
    "denise.bitplanes.shift_counts",
    "denise.bitplanes.shift_delays",
    "denise.bitplanes.previous_data",
    "denise.bitplanes.pending_data",
    "denise.bitplanes.pending_fetch_tails",
    "denise.bitplanes.pending_fetch_tail_lengths",
    "denise.bitplanes.pending_copy_odd_planes",
    "denise.bitplanes.pending_copy_even_planes",
    "denise.bitplanes.scroll_pending_line",
    "denise.bitplanes.active_fifo",
    "denise.bitplanes.active_fifo_lengths",
    "denise.bitplanes.staged_fetch_tails",
    "denise.bitplanes.staged_fetch_tail_lengths",
    "denise.bitplanes.deferred_shift_load_source_pixels",
    "denise.sprite_width",
    "denise.sprites",
    "denise.sprite_bpl1dat_enabled",
    "denise.fixed_hblank_active",
    "denise.sprite_runtime_line_valid",
    "denise.sprite_runtime_beam_x",
    "denise.sprite_runtime_beam_y",
    "denise.ham_previous_rgb12",
    "denise.ham_previous_rgb24",
    "denise.delayed_color_write",
    "denise.pending_early_color_write",
    "denise.programmed_hblank_input",
    "denise.programmed_hblank_visible",
    "denise.programmed_hblank_pipeline",
    "denise.last_shift_load",
    "denise.last_shift_load.hires",
    "denise.last_shift_load.odd_scroll",
    "denise.last_shift_load.even_scroll",
    "denise.last_shift_load.num_bitplanes",
    "denise.last_shift_load.planes",
    "denise.deniseid",
    "denise.bplcon3",
    "denise.ecsena_enabled",
    "denise.extblken_enabled",
    "denise.output_ecsena_enabled",
    "denise.output_extblken_enabled",
    "denise.output_selector_pipeline",
    "denise.csync_blanking",
    "denise.shres_enabled",
    "denise.bplhwrm_enabled",
    "denise.sprhwrm_enabled",
    "denise.bplcon3_extensions_enabled",
    "denise.border_blank_enabled",
    "denise.border_opaque_enabled",
    "denise.killehb_enabled",
    "denise.programmed_hblank_active",
    "copper.pc",
    "copper.cop1lc",
    "copper.cop2lc",
    "copper.waiting",
    "copper.wait_target",
    "copper.wait_mask",
    "copper.wait_bfd",
    "copper.cck_phase",
    "copper.pending_wait_delay",
    "copper.pending_wait_idle",
    "copper.pending_wait_target",
    "copper.pending_wait_mask",
    "copper.pending_wait_bfd",
    "copper.pending_wait_is_skip",
    "copper.stopped",
    "copper.cdang",
    "copper.bus_used_this_cck",
    "copper.move_log_count",
    "copper.last_move",
    "scheduler.tick_count",
    "scheduler.cck_count",
    "scheduler.cck_phase",
    "scheduler.e_clock_phase",
    "scheduler.prev_vertb_level",
    "scheduler.prev_cia_a_irq",
    "scheduler.prev_cia_b_irq",
    "scheduler.prev_cia_a_spmode",
    "scheduler.cpu_clock_numerator",
    "scheduler.cpu_clock_denominator",
    "scheduler.cpu_clock_phase",
    "scheduler.cpu_clock_maximum_edges_per_tick",
    "scheduler.cpu_domain_idle",
    "scheduler.cpu_domain_edges_remaining",
    "scheduler.cpu_domain_motherboard_slot_pending",
    "scheduler.cpu_domain_coherent",
    "scheduler.pending_cpu_boundary_count",
    "scheduler.pending_cpu_boundaries",
    "scheduler.pending_cpu_boundary_capacity",
    "scheduler.pending_cpu_boundary_at_capacity",
    "dma.vpos",
    "dma.hpos",
    "dma.dmacon",
    "dma.dmacon_bits",
    "dma.dmacon_bits.BLTPRI",
    "dma.dmacon_bits.DMAEN",
    "dma.dmacon_bits.BPLEN",
    "dma.dmacon_bits.COPEN",
    "dma.dmacon_bits.BLTEN",
    "dma.dmacon_bits.SPREN",
    "dma.dmacon_bits.DSKEN",
    "dma.dmacon_bits.AUD3EN",
    "dma.dmacon_bits.AUD2EN",
    "dma.dmacon_bits.AUD1EN",
    "dma.dmacon_bits.AUD0EN",
    "dma.plan",
    "dma.plan.slot_owner",
    "dma.plan.slot_channel",
    "dma.plan.disk_dma_slot_granted",
    "dma.plan.sprite_dma_service_channel",
    "dma.plan.audio_dma_service_channel",
    "dma.plan.bitplane_dma_fetch_plane",
    "dma.plan.copper_dma_slot_granted",
    "dma.plan.cpu_chip_bus_granted",
    "dma.plan.blitter_chip_bus_granted",
    "dma.plan.blitter_dma_progress_granted",
    "dma.plan.paula_return_progress_policy",
    "dma.actual",
    "dma.actual.disk_bus_used_this_cck",
    "dma.actual.disk_holds_bus",
    "dma.actual.sprite_bus_used_this_cck",
    "dma.actual.sprite_holds_bus",
    "dma.actual.blitter_bus_used_this_cck",
    "dma.actual.blitter_nasty_owned_this_cck",
    "dma.actual.blitter_cck_bus_state_recorded",
    "dma.actual.blitter_authority",
    "dma.actual.blitter_holds_bus",
    "dma.ddf",
    "dma.ddf.vpos",
    "dma.ddf.hpos",
    "dma.ddf.agnus_id",
    "dma.ddf.ddfstrt",
    "dma.ddf.ddfstop",
    "dma.ddf.comparator_mask",
    "dma.ddf.effective_ddfstrt",
    "dma.ddf.effective_ddfstop",
    "dma.ddf.pending_write",
    "dma.ddf.start_match",
    "dma.ddf.stop_match",
    "dma.ddf.fetch_end",
    "dma.ddf.ocs_run_aborted",
    "dma.ddf.ocs_hard_start_open",
    "blitter.busy",
    "blitter.busy_visible",
    "blitter.busy_copper",
    "blitter.exec_pending",
    "blitter.startup_ccks_remaining",
    "blitter.ccks_remaining",
    "blitter.completion_phase",
    "blitter.completion_ccks_remaining",
    "blitter.final_d_pending",
    "blitter.apt",
    "blitter.bpt",
    "blitter.cpt",
    "blitter.dpt",
    "blitter.registers",
    "blitter.registers.bltcon0",
    "blitter.registers.bltcon1",
    "blitter.registers.bltsize",
    "blitter.registers.bltsizv_ecs",
    "blitter.registers.bltsizh_ecs",
    "blitter.registers.blt_apt",
    "blitter.registers.blt_bpt",
    "blitter.registers.blt_cpt",
    "blitter.registers.blt_dpt",
    "blitter.registers.blt_amod",
    "blitter.registers.blt_bmod",
    "blitter.registers.blt_cmod",
    "blitter.registers.blt_dmod",
    "blitter.registers.blt_adat",
    "blitter.registers.blt_bdat",
    "blitter.registers.blt_cdat",
    "blitter.registers.blt_afwm",
    "blitter.registers.blt_alwm",
    "blitter.execution",
    "blitter.execution.agnus_id",
    "blitter.execution.original_revision",
    "blitter.execution.dmacon",
    "blitter.execution.dma_enabled",
    "blitter.execution.priority_enabled",
    "blitter.execution.busy",
    "blitter.execution.busy_visible",
    "blitter.execution.busy_copper",
    "blitter.execution.nasty_active",
    "blitter.execution.startup_ccks_remaining",
    "blitter.execution.completion_phase",
    "blitter.execution.final_write_address",
    "blitter.execution.final_write_value",
    "blitter.execution.completion_ccks_remaining",
    "blitter.execution.final_d_pending",
    "blitter.execution.finish_emitted",
    "blitter.execution.dmacon_busy_hold_ccks",
    "blitter.execution.copper_busy_hold_ccks",
    "blitter.execution.exec_pending",
    "blitter.execution.exec_ready",
    "blitter.execution.zero",
    "blitter.execution.height",
    "blitter.execution.width_words",
    "blitter.execution.ccks_remaining",
    "blitter.execution.next_dma_request",
    "blitter.execution.next_progress_uses_bus",
    "blitter.execution.word_complete",
    "blitter.execution.incremental_runtime_present",
    "blitter.word",
    "blitter.word.present",
    "blitter.word.need_a",
    "blitter.word.need_b",
    "blitter.word.need_c",
    "blitter.word.need_d",
    "blitter.word.reads_done",
    "blitter.word.internal_only",
    "blitter.word.internal_done",
    "blitter.line",
    "blitter.line.present",
    "blitter.line.phase",
    "blitter.line.use_b",
    "blitter.line.use_c",
    "blitter.line.bpt",
    "blitter.line.bmod",
    "blitter.line.pending_result",
    "blitter.line.pending_addr",
    "blitter.line.pending_write",
    "blitter.line.steps_remaining",
    "blitter.line.error",
    "blitter.line.error_add",
    "blitter.line.error_sub",
    "blitter.line.cpt",
    "blitter.line.dpt",
    "blitter.line.pixel_bit",
    "blitter.line.row_mod",
    "blitter.line.texture",
    "blitter.line.texture_bit",
    "blitter.line.lf",
    "blitter.line.sing",
    "blitter.line.one_dot_drawn",
    "blitter.line.major_is_y",
    "blitter.line.x_negative",
    "blitter.line.y_negative",
    "blitter.line.last_c_word",
    "blitter.line.have_c_word",
    "blitter.area",
    "blitter.area.present",
    "blitter.area.phase",
    "blitter.area.pipeline_primed",
    "blitter.area.a_hold",
    "blitter.area.b_hold",
    "blitter.area.pending_result",
    "blitter.area.destination_words_remaining_in_row",
    "blitter.area.result_words_remaining_in_row",

    "blitter.area.rows_remaining",
    "blitter.area.width_words",
    "blitter.area.words_remaining_in_row",
    "blitter.area.use_a",
    "blitter.area.use_b",
    "blitter.area.use_c",
    "blitter.area.use_d",
    "blitter.area.lf",
    "blitter.area.a_shift",
    "blitter.area.b_shift",
    "blitter.area.descending",
    "blitter.area.pointer_step",
    "blitter.area.modulo_direction",
    "blitter.area.fill_enabled",
    "blitter.area.inclusive_fill_enabled",
    "blitter.area.exclusive_fill_enabled",
    "blitter.area.fill_carry_initial",
    "blitter.area.fill_carry",
    "blitter.area.apt",
    "blitter.area.bpt",
    "blitter.area.cpt",
    "blitter.area.dpt",
    "blitter.area.amod",
    "blitter.area.bmod",
    "blitter.area.cmod",
    "blitter.area.dmod",
    "blitter.area.a_previous",
    "blitter.area.b_previous",
    "blitter.area.a_raw",
    "blitter.area.b_raw",
    "blitter.area.c_value",
    "paula.intena",
    "paula.intreq",
    "paula.adkcon",
    "paula.active_sources",
    "paula.ipl",
    "paula.master_enable",
    "paula.intena_bits",
    "paula.intreq_bits",
    "paula.active_source_bits",
    "paula.adkcon_bits",
    "paula.intena_bits.TBE",
    "paula.intena_bits.DSKBLK",
    "paula.intena_bits.SOFT",
    "paula.intena_bits.PORTS",
    "paula.intena_bits.COPER",
    "paula.intena_bits.VERTB",
    "paula.intena_bits.BLIT",
    "paula.intena_bits.AUD0",
    "paula.intena_bits.AUD1",
    "paula.intena_bits.AUD2",
    "paula.intena_bits.AUD3",
    "paula.intena_bits.RBF",
    "paula.intena_bits.DSKSYN",
    "paula.intena_bits.EXTER",
    "paula.intena_bits.INTEN",
    "paula.intreq_bits.TBE",
    "paula.intreq_bits.DSKBLK",
    "paula.intreq_bits.SOFT",
    "paula.intreq_bits.PORTS",
    "paula.intreq_bits.COPER",
    "paula.intreq_bits.VERTB",
    "paula.intreq_bits.BLIT",
    "paula.intreq_bits.AUD0",
    "paula.intreq_bits.AUD1",
    "paula.intreq_bits.AUD2",
    "paula.intreq_bits.AUD3",
    "paula.intreq_bits.RBF",
    "paula.intreq_bits.DSKSYN",
    "paula.intreq_bits.EXTER",
    "paula.intreq_bits.INTEN",
    "paula.active_source_bits.TBE",
    "paula.active_source_bits.DSKBLK",
    "paula.active_source_bits.SOFT",
    "paula.active_source_bits.PORTS",
    "paula.active_source_bits.COPER",
    "paula.active_source_bits.VERTB",
    "paula.active_source_bits.BLIT",
    "paula.active_source_bits.AUD0",
    "paula.active_source_bits.AUD1",
    "paula.active_source_bits.AUD2",
    "paula.active_source_bits.AUD3",
    "paula.active_source_bits.RBF",
    "paula.active_source_bits.DSKSYN",
    "paula.active_source_bits.EXTER",
    "paula.active_source_bits.INTEN",
    "paula.adkcon_bits.PRECOMP1",
    "paula.adkcon_bits.PRECOMP0",
    "paula.adkcon_bits.MFMPREC",
    "paula.adkcon_bits.UARTBRK",
    "paula.adkcon_bits.WORDSYNC",
    "paula.adkcon_bits.MSBSYNC",
    "paula.adkcon_bits.FAST",
    "paula.adkcon_bits.USE3PN",
    "paula.adkcon_bits.USE2P3",
    "paula.adkcon_bits.USE1P2",
    "paula.adkcon_bits.USE0P1",
    "paula.adkcon_bits.USE3VN",
    "paula.adkcon_bits.USE2V3",
    "paula.adkcon_bits.USE1V2",
    "paula.adkcon_bits.USE0V1",
    "paula.audio",
    "paula.audio.channels",
    "paula.audio.channels.channel0",
    "paula.audio.channels.channel0.location",
    "paula.audio.channels.channel0.dma_pointer",
    "paula.audio.channels.channel0.length_words",
    "paula.audio.channels.channel0.programmed_length_words",
    "paula.audio.channels.channel0.words_remaining",
    "paula.audio.channels.channel0.period",
    "paula.audio.channels.channel0.effective_period",
    "paula.audio.channels.channel0.volume",
    "paula.audio.channels.channel0.data",
    "paula.audio.channels.channel0.current_word",
    "paula.audio.channels.channel0.next_word",
    "paula.audio.channels.channel0.next_byte_is_high",
    "paula.audio.channels.channel0.period_counter",
    "paula.audio.channels.channel0.output_sample",
    "paula.audio.channels.channel0.state",
    "paula.audio.channels.channel0.dma_active",
    "paula.audio.channels.channel0.dma_enabled_previous",
    "paula.audio.channels.channel0.dma_requests_pending",
    "paula.audio.channels.channel0.loop_interrupt_pending",
    "paula.audio.channels.channel0.interrupt_request_pending",
    "paula.audio.channels.channel0.manual_stop_pending",
    "paula.audio.channels.channel0.manual_stop_sample_pending",
    "paula.audio.channels.channel0.period_modulation_enabled",
    "paula.audio.channels.channel0.volume_modulation_enabled",
    "paula.audio.channels.channel0.host_control",
    "paula.audio.channels.channel0.host_control.enabled",
    "paula.audio.channels.channel0.host_control.gain",
    "paula.audio.channels.channel1",
    "paula.audio.channels.channel1.location",
    "paula.audio.channels.channel1.dma_pointer",
    "paula.audio.channels.channel1.length_words",
    "paula.audio.channels.channel1.programmed_length_words",
    "paula.audio.channels.channel1.words_remaining",
    "paula.audio.channels.channel1.period",
    "paula.audio.channels.channel1.effective_period",
    "paula.audio.channels.channel1.volume",
    "paula.audio.channels.channel1.data",
    "paula.audio.channels.channel1.current_word",
    "paula.audio.channels.channel1.next_word",
    "paula.audio.channels.channel1.next_byte_is_high",
    "paula.audio.channels.channel1.period_counter",
    "paula.audio.channels.channel1.output_sample",
    "paula.audio.channels.channel1.state",
    "paula.audio.channels.channel1.dma_active",
    "paula.audio.channels.channel1.dma_enabled_previous",
    "paula.audio.channels.channel1.dma_requests_pending",
    "paula.audio.channels.channel1.loop_interrupt_pending",
    "paula.audio.channels.channel1.interrupt_request_pending",
    "paula.audio.channels.channel1.manual_stop_pending",
    "paula.audio.channels.channel1.manual_stop_sample_pending",
    "paula.audio.channels.channel1.period_modulation_enabled",
    "paula.audio.channels.channel1.volume_modulation_enabled",
    "paula.audio.channels.channel1.host_control",
    "paula.audio.channels.channel1.host_control.enabled",
    "paula.audio.channels.channel1.host_control.gain",
    "paula.audio.channels.channel2",
    "paula.audio.channels.channel2.location",
    "paula.audio.channels.channel2.dma_pointer",
    "paula.audio.channels.channel2.length_words",
    "paula.audio.channels.channel2.programmed_length_words",
    "paula.audio.channels.channel2.words_remaining",
    "paula.audio.channels.channel2.period",
    "paula.audio.channels.channel2.effective_period",
    "paula.audio.channels.channel2.volume",
    "paula.audio.channels.channel2.data",
    "paula.audio.channels.channel2.current_word",
    "paula.audio.channels.channel2.next_word",
    "paula.audio.channels.channel2.next_byte_is_high",
    "paula.audio.channels.channel2.period_counter",
    "paula.audio.channels.channel2.output_sample",
    "paula.audio.channels.channel2.state",
    "paula.audio.channels.channel2.dma_active",
    "paula.audio.channels.channel2.dma_enabled_previous",
    "paula.audio.channels.channel2.dma_requests_pending",
    "paula.audio.channels.channel2.loop_interrupt_pending",
    "paula.audio.channels.channel2.interrupt_request_pending",
    "paula.audio.channels.channel2.manual_stop_pending",
    "paula.audio.channels.channel2.manual_stop_sample_pending",
    "paula.audio.channels.channel2.period_modulation_enabled",
    "paula.audio.channels.channel2.volume_modulation_enabled",
    "paula.audio.channels.channel2.host_control",
    "paula.audio.channels.channel2.host_control.enabled",
    "paula.audio.channels.channel2.host_control.gain",
    "paula.audio.channels.channel3",
    "paula.audio.channels.channel3.location",
    "paula.audio.channels.channel3.dma_pointer",
    "paula.audio.channels.channel3.length_words",
    "paula.audio.channels.channel3.programmed_length_words",
    "paula.audio.channels.channel3.words_remaining",
    "paula.audio.channels.channel3.period",
    "paula.audio.channels.channel3.effective_period",
    "paula.audio.channels.channel3.volume",
    "paula.audio.channels.channel3.data",
    "paula.audio.channels.channel3.current_word",
    "paula.audio.channels.channel3.next_word",
    "paula.audio.channels.channel3.next_byte_is_high",
    "paula.audio.channels.channel3.period_counter",
    "paula.audio.channels.channel3.output_sample",
    "paula.audio.channels.channel3.state",
    "paula.audio.channels.channel3.dma_active",
    "paula.audio.channels.channel3.dma_enabled_previous",
    "paula.audio.channels.channel3.dma_requests_pending",
    "paula.audio.channels.channel3.loop_interrupt_pending",
    "paula.audio.channels.channel3.interrupt_request_pending",
    "paula.audio.channels.channel3.manual_stop_pending",
    "paula.audio.channels.channel3.manual_stop_sample_pending",
    "paula.audio.channels.channel3.period_modulation_enabled",
    "paula.audio.channels.channel3.volume_modulation_enabled",
    "paula.audio.channels.channel3.host_control",
    "paula.audio.channels.channel3.host_control.enabled",
    "paula.audio.channels.channel3.host_control.gain",
    "paula.audio.controls",
    "paula.audio.controls.master_gain",
    "paula.audio.controls.channels",
    "paula.serial",
    "paula.serial.serdat",
    "paula.serial.serper",
    "paula.serial.serdatr",
    "paula.serial.serdatr_bits",
    "paula.serial.serdatr_bits.OVRUN",
    "paula.serial.serdatr_bits.RBF",
    "paula.serial.serdatr_bits.TBE",
    "paula.serial.serdatr_bits.TSRE",
    "paula.serial.serdatr_bits.RXD",
    "paula.serial.receive_data",
    "paula.serial.receive_full",
    "paula.serial.receive_overrun",
    "paula.pot",
    "paula.pot.potgo",
    "paula.pot.potgo_bits",
    "paula.pot.potgo_bits.OUTRY",
    "paula.pot.potgo_bits.DATRY",
    "paula.pot.potgo_bits.OUTLY",
    "paula.pot.potgo_bits.DATLY",
    "paula.pot.potgo_bits.OUTRX",
    "paula.pot.potgo_bits.DATRX",
    "paula.pot.potgo_bits.OUTLX",
    "paula.pot.potgo_bits.DATLX",
    "paula.pot.raw_pin_levels",
    "paula.pot.raw_pin_bits",
    "paula.pot.raw_pin_bits.OUTRY",
    "paula.pot.raw_pin_bits.DATRY",
    "paula.pot.raw_pin_bits.OUTLY",
    "paula.pot.raw_pin_bits.DATLY",
    "paula.pot.raw_pin_bits.OUTRX",
    "paula.pot.raw_pin_bits.DATRX",
    "paula.pot.raw_pin_bits.OUTLX",
    "paula.pot.raw_pin_bits.DATLX",
    "paula.pot.potgor",
    "paula.pot.potgor_bits",
    "paula.pot.potgor_bits.OUTRY",
    "paula.pot.potgor_bits.DATRY",
    "paula.pot.potgor_bits.OUTLY",
    "paula.pot.potgor_bits.DATLY",
    "paula.pot.potgor_bits.OUTRX",
    "paula.pot.potgor_bits.DATRX",
    "paula.pot.potgor_bits.OUTLX",
    "paula.pot.potgor_bits.DATLX",
    "paula.pot.pot0dat",
    "paula.pot.pot1dat",
    "paula.logs",
    "paula.logs.intena_writes",
    "paula.logs.intena_write_count",
    "paula.logs.last_intena_write",
    "paula.logs.intreq_writes",
    "paula.logs.intreq_write_count",
    "paula.logs.last_intreq_write",
    "paula.logs.disk_write_dma_count",
    "paula.logs.last_disk_write_dma_word",
    "paula.logs.disk_write_pio_count",
    "paula.logs.last_disk_write_pio_word",
    "cia.cia_a",
    "cia.cia_b",
    "cia.cia_a.cra",
    "cia.cia_a.crb",
    "cia.cia_a.timer_a",
    "cia.cia_a.timer_b",
    "cia.cia_a.timer_a_running",
    "cia.cia_a.timer_b_running",
    "cia.cia_a.icr_status",
    "cia.cia_a.icr_mask",
    "cia.cia_a.irq_active",
    "cia.cia_a.ddr_a",
    "cia.cia_a.ddr_b",
    "cia.cia_a.port_a_output",
    "cia.cia_a.port_b_output",
    "cia.cia_a.tod_counter",
    "cia.cia_a.tod_alarm",
    "cia.cia_a.tod_halted",
    "cia.cia_b.cra",
    "cia.cia_b.crb",
    "cia.cia_b.timer_a",
    "cia.cia_b.timer_b",
    "cia.cia_b.timer_a_running",
    "cia.cia_b.timer_b_running",
    "cia.cia_b.icr_status",
    "cia.cia_b.icr_mask",
    "cia.cia_b.irq_active",
    "cia.cia_b.ddr_a",
    "cia.cia_b.ddr_b",
    "cia.cia_b.port_a_output",
    "cia.cia_b.port_b_output",
    "cia.cia_b.tod_counter",
    "cia.cia_b.tod_alarm",
    "cia.cia_b.tod_halted",
    "keyboard.state",
    "keyboard.timer",
    "keyboard.queued",
    "keyboard.bytes_sent",
    "keyboard.cia_a_sdr",
    "keyboard.cia_a_spmode",
    "input.joy0_x",
    "input.joy0_y",
    "input.joy0dat",
    "input.joy1_x",
    "input.joy1_y",
    "input.joy1dat",
    "input.port0_primary_button_pressed",
    "input.port1_primary_button_pressed",
    "input.joystick1_up",
    "input.joystick1_down",
    "input.joystick1_left",
    "input.joystick1_right",
    "input.joystick1_fire",
    "input.joystick1_button2",
    "input.joystick1_button3",
    "input.potgo",
    "input.potgor",
    "input.pot_raw_pin_levels",
    "input.pot0dat",
    "input.pot1dat",
    "debug.register_read_counts",
    "debug.register_read_log_count",
    "debug.last_register_read",
    "debug.custom_write_log_count",
    "debug.last_custom_write",
    "debug.palette_log_count",
    "debug.last_palette_write",
    "debug.bplcon0_log_count",
    "debug.last_bplcon0_write",
    "debug.peak_intena",
    "debug.intena_write_count",
    "debug.intena_transition_count",
    "debug.last_intena_transition",
    "debug.dmacon_transition_count",
    "debug.last_dmacon_transition",
    "debug.cop1lc_write_count",
    "debug.last_cop1lc_write",
    "debug.cop2lc_write_count",
    "debug.last_cop2lc_write",
    "debug.dsk_write_count",
    "debug.last_dsk_write",
    "debug.blitter_start_count",
    "debug.blitter_log_count",
    "debug.last_blitter_start",
    "debug.cia_a_write_count",
    "debug.last_cia_a_write",
    "debug.cia_b_write_count",
    "debug.last_cia_b_write",
    "debug.cia_a_read_counts",
    "debug.cia_b_read_counts",
    "debug.rtc_access_count",
    "debug.last_rtc_access",
    "debug.watch_range",
    "debug.watch_write_count",
    "debug.last_watch_write",
    "display.color00",
    "display.color01",
    "disk.inserted",
    "disk.writable",
    "disk.sectors_per_track",
    "disk.read_data_available",
    "disk.change_pending",
    "disk.cylinder",
    "disk.head",
    "disk.motor_on",
    "disk.motor_spinning",
    "disk.ready_low",
    "disk.step_events",
    "disk.selected",
    "disk.dma_unit",
    "disk.drives",
    "disk.drives.df0",
    "disk.drives.df1",
    "disk.drives.df2",
    "disk.drives.df3",
    "disk.status",
    "disk.status.disk_change_low",
    "disk.status.write_protect_low",
    "disk.status.track0_low",
    "disk.status.ready_low",
    "disk.spin_timer",
    "disk.index_timer",
    "disk.disk_changed_latch",
    "disk.prev_step",
    "disk.write_capture_words",
    "disk.write_pending_words",
    "disk.id_shift_register",
    "disk.id_bit",
    "disk.id_ready_bit",
    "disk.write_protect_low",
    "disk.track0_low",
    "disk.dskpt",
    "disk.dsklen",
    "disk.dsksync",
    "disk.dskdatr",
    "disk.dskdat",
    "disk.dskbytr",
    "disk.dskbytr_data",
    "disk.dskbytr_next_data",
    "disk.dskbytr_next_delay_cck",
    "disk.dskbytr_valid",
    "disk.dskbytr_wordequal",
    "disk.dskbytr_wordequal_delay_cck",
    "disk.dskdat_queue",
    "disk.dma_fifo",
    "disk.dma_fifo_direction",
    "disk.dma_fifo_count",
    "disk.dma_fifo_empty",
    "disk.dma_fifo_full",
    "disk.dma_fifo_overrun_count",
    "disk.dsklen_armed",
    "disk.dma_pending",
    "disk.dma_slot_requested",
    "disk.dma_slot_request_mask",
    "disk.dma_words_remaining",
    "disk.dma_is_write",
    "disk.dma_wordsync_waiting",
    "disk.dma_write_active",
    "disk.dma_write_stream_active",
    "disk.dsklen_dma_enabled",
    "disk.dsklen_write_enabled",
    "disk.wordsync_enabled",
    "disk.fast_enabled",
    "disk.disk_byte_delay_cck",
    "disk.pll_phase",
    "disk.pll_variable_rate",
    "disk.track_cache_present",
    "disk.track_cache_cylinder",
    "disk.track_cache_head",
    "disk.track_cache_bytes",
    "disk.track_word_count",
    "disk.track_word_cursor",
    "disk.track_pacer_ccks",
    "disk.track_word_interval_ccks",
    "sprite0.dma_on",
    "sprite0.vstart",
    "sprite0.vstop",
    "sprite0.pixels_rendered",
    "sprite0.ptr",
    $($variant_path),*
        ]
    };
}

const OCS_VARIANT_QUERY_PATHS: &[&str] =
    amiga_variant_query_paths!("a1000.boot_rom_visible", "a1000.wom_locked",);

impl<C: OcsConfiguration> AmigaMachine for OcsCore<C> {
    const CHIPSET_FB_WIDTH: u32 = FB_WIDTH;
    const CHIPSET_FB_HEIGHT: u32 = FB_HEIGHT;

    type Snapshot = OcsSnapshot<C>;

    fn snapshot_c1_bus_sync(state: &Self::Snapshot) -> common_commodore_amiga::c1_sync::C1BusSync {
        state.c1_bus_sync()
    }

    fn set_snapshot_c1_bus_sync(
        state: &mut Self::Snapshot,
        sync: common_commodore_amiga::c1_sync::C1BusSync,
    ) {
        state.set_c1_bus_sync(sync);
    }

    fn snapshot_prefetch_interrupt_level(state: &Self::Snapshot) -> Option<u8> {
        state.prefetch_interrupt_level()
    }

    fn restore_snapshot_prefetch_interrupt_level(
        state: &mut Self::Snapshot,
        level: Option<u8>,
    ) -> Result<(), String> {
        state.restore_prefetch_interrupt_level(level)
    }

    fn snapshot_paula_ipl_stage(
        state: &Self::Snapshot,
    ) -> common_commodore_amiga::paula_ipl::PaulaIplStage {
        state.paula_ipl_stage()
    }

    fn set_snapshot_paula_ipl_stage(
        state: &mut Self::Snapshot,
        stage: common_commodore_amiga::paula_ipl::PaulaIplStage,
    ) {
        state.set_paula_ipl_stage(stage);
    }

    fn snapshot_ersy_beam_readback(state: &Self::Snapshot) -> Option<[u16; 2]> {
        state.ersy_beam_readback()
    }

    fn restore_snapshot_ersy_beam_readback(state: &mut Self::Snapshot, readback: Option<[u16; 2]>) {
        state.restore_ersy_beam_readback(readback);
    }

    fn snapshot_blitter_b_shift_latch(state: &Self::Snapshot) -> Option<(u16, u16)> {
        state.blitter_b_shift_latch()
    }

    fn restore_snapshot_blitter_b_shift_latch(
        state: &mut Self::Snapshot,
        latch: Option<(u16, u16)>,
    ) {
        state.restore_blitter_b_shift_latch(latch);
    }

    fn snapshot_blitter_d_hold(state: &Self::Snapshot) -> u16 {
        state.blitter_d_hold()
    }

    fn restore_snapshot_blitter_d_hold(state: &mut Self::Snapshot, word: u16) {
        state.restore_blitter_d_hold(word);
    }

    fn snapshot_sprite_enable_history(state: &Self::Snapshot) -> [bool; 2] {
        state.sprite_enable_history()
    }

    fn restore_snapshot_sprite_enable_history(
        state: &mut Self::Snapshot,
        history: Option<[bool; 2]>,
    ) {
        state.restore_sprite_enable_history(history);
    }

    fn snapshot_denise_shifter_stages(state: &Self::Snapshot) -> DeniseShifterStages {
        state.denise_shifter_stages()
    }

    fn restore_snapshot_denise_shifter_stages(
        state: &mut Self::Snapshot,
        stages: DeniseShifterStages,
    ) {
        state.restore_denise_shifter_stages(stages);
    }

    fn snapshot_display_gate_delay(state: &Self::Snapshot) -> u8 {
        state.display_gate_delay()
    }

    fn restore_snapshot_display_gate_delay(
        state: &mut Self::Snapshot,
        delay: Option<u8>,
    ) -> Result<(), String> {
        state.restore_display_gate_delay(delay)
    }

    fn snapshot_interrupt_level_history(
        state: &Self::Snapshot,
    ) -> motorola_68000::interrupt_sample::InterruptLevelHistory {
        state.interrupt_level_history()
    }

    fn restore_snapshot_interrupt_level_history(
        state: &mut Self::Snapshot,
        history: motorola_68000::interrupt_sample::InterruptLevelHistory,
    ) {
        state.restore_interrupt_level_history(history);
    }

    fn snapshot_blitter_interrupt_stage(
        state: &Self::Snapshot,
    ) -> common_commodore_amiga::BlitterInterruptStage {
        state.blitter_interrupt_stage()
    }

    fn set_snapshot_blitter_interrupt_stage(
        state: &mut Self::Snapshot,
        stage: common_commodore_amiga::BlitterInterruptStage,
    ) {
        state.set_blitter_interrupt_stage(stage);
    }

    fn snapshot_copper_pending_jump(state: &Self::Snapshot) -> Option<u8> {
        state.copper_pending_jump()
    }

    fn restore_snapshot_copper_pending_jump(
        state: &mut Self::Snapshot,
        jump: Option<u8>,
    ) -> Result<(), String> {
        state.restore_copper_pending_jump(jump)
    }

    fn settle_snapshot_paula_ipl_stage(state: &mut Self::Snapshot) {
        state.settle_paula_ipl_stage();
    }

    fn snapshot_fast_boards_kb(state: &Self::Snapshot) -> Vec<u32> {
        state
            .autoconfig_boards()
            .iter()
            .map(|board| board.ram_size() / 1024)
            .collect()
    }

    fn migrate_v67_snapshot(state: &mut Self::Snapshot, config: AmigaConfig) {
        if matches!(config.model(), Model::A2000OcsPal | Model::A2000OcsNtsc) {
            state.enable_onboard_rtc();
        }
    }

    fn build(firmware: &[u8], config: AmigaConfig) -> Self {
        crate::runtime::build_amiga_ocs::<C>(config, firmware)
    }

    fn tick(&mut self) {
        OcsCore::<C>::tick(self);
    }

    fn advance_to_cpu_boundary(&mut self) -> bool {
        OcsCore::<C>::advance_to_cpu_boundary(self)
    }

    fn drain_cpu_boundaries(&mut self) -> impl Iterator<Item = CpuTraceEntry> {
        OcsCore::<C>::drain_cpu_boundaries(self).map(|boundary| {
            (
                boundary.system_tick,
                boundary.instr_start_pc,
                boundary.sr,
                boundary.opcode,
            )
        })
    }

    fn frame_ticks(&self) -> u64 {
        // Region-aware long fields: PAL = 142,102 ticks (313 × 227 × 2).
        // NTSC = 119,665 ticks, the average of the alternating 263-line
        // fields. The chip-layer alternation handles the per-line
        // short/long distinction; the runtime needs only the frame total.
        match self.region() {
            AgnusRegion::Pal => crate::A500_PAL_FRAME_TICKS,
            AgnusRegion::Ntsc => crate::A500_NTSC_FRAME_TICKS,
        }
    }

    fn set_display_deferral(&mut self, enabled: bool) {
        if enabled {
            OcsCore::<C>::set_drawing_thread(self, true);
        }
        OcsCore::<C>::set_display_deferral(self, enabled);
    }

    fn video_field_count(&self) -> u64 {
        self.denise()
            .completed_display_field_count(self.agnus().vbl_count)
    }

    fn cck_hz(&self) -> u64 {
        match self.region() {
            AgnusRegion::Pal => crate::A500_PAL_CCK_HZ,
            AgnusRegion::Ntsc => crate::A500_NTSC_CCK_HZ,
        }
    }

    fn chipset_framebuffer(&self) -> &[u32] {
        self.denise().framebuffer()
    }

    fn mix_audio_stereo(&self) -> (f32, f32) {
        self.paula().mix_audio_stereo()
    }

    fn audio_output_levels(&self) -> u64 {
        self.paula().output_levels()
    }

    fn led_filter_engaged(&self) -> bool {
        self.cia_a().power_led()
    }

    fn key_event(&mut self, code: u8, pressed: bool) {
        OcsCore::<C>::key_event(self, code, pressed);
    }

    fn move_mouse_port0(&mut self, dx: i32, dy: i32) {
        OcsCore::<C>::move_mouse_port0(self, dx, dy);
    }

    fn set_mouse_button_port0(&mut self, button: &str, pressed: bool) {
        OcsCore::<C>::set_mouse_button_port0(self, button, pressed);
    }

    fn set_joystick_control(&mut self, port: u8, name: &str, pressed: bool) {
        let _ = OcsCore::<C>::set_joystick_control(self, port, name, pressed);
    }

    fn set_parallel_joysticks(&mut self, fitted: bool) {
        OcsCore::<C>::set_parallel_joysticks(self, fitted);
    }

    fn parallel_port(&self) -> &ParallelPort {
        OcsCore::<C>::parallel_port(self)
    }

    fn change_parallel_port<R>(&mut self, change: impl FnOnce(&mut ParallelPort) -> R) -> R {
        OcsCore::<C>::change_parallel_port(self, change)
    }

    fn extra_joysticks(&self) -> common_commodore_amiga::ExtraJoysticks {
        OcsCore::<C>::extra_joysticks(self)
    }

    fn restore_extra_joysticks(&mut self, joysticks: common_commodore_amiga::ExtraJoysticks) {
        OcsCore::<C>::restore_extra_joysticks(self, joysticks);
    }

    fn set_controller_ports_empty(&mut self, empty: bool) {
        OcsCore::<C>::set_controller_ports_empty(self, empty);
    }

    fn pot_charge(&self) -> common_commodore_amiga_ocs::PotCharge {
        OcsCore::<C>::pot_charge(self)
    }

    fn restore_pot_charge(&mut self, charge: common_commodore_amiga_ocs::PotCharge) {
        OcsCore::<C>::restore_pot_charge(self, charge);
    }

    fn serial_port(&self) -> common_commodore_amiga_ocs::SerialPort {
        OcsCore::<C>::serial_port(self)
    }

    fn restore_serial_port(&mut self, port: common_commodore_amiga_ocs::SerialPort) {
        OcsCore::<C>::restore_serial_port(self, port);
    }

    fn cpu_clocks_owed(&self) -> i32 {
        OcsCore::<C>::cpu_clocks_owed(self)
    }

    fn restore_cpu_clocks_owed(&mut self, clocks: i32) {
        OcsCore::<C>::restore_cpu_clocks_owed(self, clocks);
    }

    fn fit_floppy_drive(&mut self, unit: usize) -> bool {
        self.fit_drive(unit)
    }

    fn floppy_drive_fitted(&self, unit: usize) -> bool {
        self.drives().is_fitted(unit)
    }

    fn insert_floppy(
        &mut self,
        unit: usize,
        adf: Adf,
        change_pending: bool,
        writable: bool,
    ) -> bool {
        self.mount_adf_in(unit, adf, change_pending, writable)
    }

    fn reattach_floppy(&mut self, unit: usize, adf: Adf, writable: bool) -> bool {
        self.reattach_adf_in(unit, adf, writable)
    }

    fn eject_floppy(&mut self, unit: usize) {
        self.eject_disk_in(unit);
    }

    fn floppy_image_bytes(&self, unit: usize) -> Option<Vec<u8>> {
        self.drives().drive(unit)?.save_adf()
    }

    fn floppy_image_writable(&self, unit: usize) -> Option<bool> {
        self.drives()
            .drive(unit)?
            .diagnostic_snapshot()
            .disk_writable
    }

    fn snapshot_state(&self) -> Self::Snapshot {
        OcsCore::<C>::snapshot_state(self)
    }

    fn restore_snapshot_state(&mut self, snapshot: Self::Snapshot) -> Result<(), String> {
        OcsCore::<C>::restore_snapshot_state(self, snapshot)
    }

    fn validate_configuration(&self, config: AmigaConfig) -> Result<(), String> {
        validate_live_dma_pipeline(self.agnus())?;
        self.denise().validate_pending_bitplane_dma()?;
        validate_machine_configuration(
            config,
            MachineConfigurationState {
                region: self.region(),
                agnus_id: self.agnus().agnus_id,
                cpu_model: self.active_cpu().model(),
                cpu_variant_state_coherent: self.active_cpu().variant_state_is_coherent(),
                cpu_clock_numerator: self.cpu_clock().numerator(),
                cpu_clock_denominator: self.cpu_clock().denominator(),
                cpu_domain_phase_coherent: self.cpu_domain_phase_is_coherent(),
                chip_ram_bytes: self.memory().chip_ram_size(),
                slow_ram_bytes: self.memory().slow_ram_size(),
                fast_ram: self.autoconfig_boards(),
                a530_config: self.gvp_a530().map(|board| board.config()),
                a530_ram_bytes: self.gvp_a530().map(|board| board.ram_size()),
                a530_autoconfig_state: self.gvp_a530().map(|board| board.autoconfig_state()),
                a530_configuration_coherent: self
                    .gvp_a530()
                    .is_none_or(|board| board.configuration_is_coherent()),
                synchronized_bridge_present: self.has_synchronized_motherboard_bridge(),
                synchronized_bridge_coherent: self.motherboard_bridge_is_coherent(),
                gayle_present: false,
                gary_gayle_decode_enabled: self.gary().gayle_present(),
            },
        )?;
        if self.uses_fat_agnus_8372a() != config.model().uses_fat_agnus_8372a() {
            return Err("installed OCS-shaped Agnus revision does not match configuration".into());
        }
        if matches!(config.model(), Model::A2000OcsPal | Model::A2000OcsNtsc)
            && !self.gary().rtc_present()
        {
            return Err("A2000 onboard RTC must be present".into());
        }
        Ok(())
    }

    fn variant_query_paths() -> &'static [&'static str] {
        OCS_VARIANT_QUERY_PATHS
    }

    fn resolve_variant_query(&self, path: &str) -> Result<Option<Value>, QueryError> {
        // Folded chip snapshots (#456): grouped `agnus` / `paula` / `cia`
        // / `blitter` / `chipset` / `disk` objects + per-field leaves.
        if let Some(value) = resolve_chip_query(self, path) {
            return Ok(Some(value));
        }
        let value = match path {
            "a1000.boot_rom_visible" => json!(self.memory().a1000_boot_rom_visible()),
            "a1000.wom_locked" => json!(self.memory().a1000_wom_locked()),
            "memory.overlay" => json!(self.memory().overlay()),
            "cpu.pc" => json!(self.cpu().regs.pc),
            "cpu.sr" => json!(self.cpu().regs.sr),
            "cpu.ipl" => json!(self.cpu().ipl),
            "sprite0.dma_on" => json!(self.agnus().sprite_dma_on(0)),
            "sprite0.vstart" => json!(self.agnus().sprite_vstart(0)),
            "sprite0.vstop" => json!(self.agnus().sprite_vstop(0)),
            "sprite0.pixels_rendered" => {
                json!(self.denise().ocs.sprite_pixels_rendered(0))
            }
            "sprite0.ptr" => json!(self.agnus().spr_pt[0]),
            "debug.dsk_write_count" => json!(self.debug_dsk_log.len()),
            "debug.last_dsk_write" => {
                json!(self.debug_dsk_log.last().map(|(cck, pc, reg, val)| {
                    json!({"cck": cck, "pc": pc, "reg": reg, "val": val})
                }))
            }
            "display.color00" => json!(self.color(0)),
            "display.color01" => json!(self.color(1)),
            "keyboard.state" => json!(self.keyboard().debug_state_name()),
            "keyboard.queued" => json!(self.keyboard().queued_key_count()),
            "input.joy0dat" => json!(self.joy0dat()),
            "input.joy1dat" => json!(self.joy1dat()),
            _ => return Ok(None),
        };
        Ok(Some(value))
    }
}

/// Type alias for the OCS-shaped runtime. Covers the A1000, A500
/// family and A2000B profiles. Fat Agnus 8372A configurations remain
/// in this arm because they retain OCS Denise, while Agnus-side
/// capabilities are selected independently from the installed chip
/// RAM layout.
pub type AmigaA1000PalRuntime = AmigaRuntime<machine_commodore_amiga_a1000_pal::AmigaA1000>;
pub type AmigaA1000NtscRuntime = AmigaRuntime<machine_commodore_amiga_a1000_ntsc::AmigaA1000>;
pub type AmigaA500Rev5PalRuntime =
    AmigaRuntime<machine_commodore_amiga_a500_rev5_pal::AmigaA500Rev5>;
pub type AmigaA500Rev5NtscRuntime =
    AmigaRuntime<machine_commodore_amiga_a500_rev5_ntsc::AmigaA500Rev5>;
pub type AmigaA500Rev6APalRuntime =
    AmigaRuntime<machine_commodore_amiga_a500_rev6a_pal::AmigaA500Rev6A>;
pub type AmigaA500Rev6ANtscRuntime =
    AmigaRuntime<machine_commodore_amiga_a500_rev6a_ntsc::AmigaA500Rev6A>;
pub type AmigaA2000CrRev6PalRuntime =
    AmigaRuntime<machine_commodore_amiga_a2000cr_rev6_pal::AmigaA2000CrRev6>;
pub type AmigaA2000CrRev6NtscRuntime =
    AmigaRuntime<machine_commodore_amiga_a2000cr_rev6_ntsc::AmigaA2000CrRev6>;

// ===================================================================
// Fixed ECS owners — shared A500+ and A600 wiring. Future A3000 hardware
// Fat Gary are ported. The trait body is mechanically
// identical to the AmigaOcs impl: the chip-level differences (BEAMCON0
// register handling, BPLCON3 register, programmable sync generator)
// are absorbed inside AgnusEcs / DeniseEcs via Deref/DerefMut, so the
// machine layer's call sites are unchanged. The two impls coexist so
// a future ECS-only behaviour can be carved out without touching OCS.
// ===================================================================

const ECS_VARIANT_QUERY_PATHS: &[&str] = amiga_variant_query_paths!();

impl<C: EcsConfiguration> AmigaMachine for EcsCore<C> {
    const CHIPSET_FB_WIDTH: u32 = FB_WIDTH;
    const CHIPSET_FB_HEIGHT: u32 = FB_HEIGHT;

    type Snapshot = AmigaEcsSnapshot;

    fn snapshot_c1_bus_sync(state: &Self::Snapshot) -> common_commodore_amiga::c1_sync::C1BusSync {
        state.c1_bus_sync()
    }

    fn set_snapshot_c1_bus_sync(
        state: &mut Self::Snapshot,
        sync: common_commodore_amiga::c1_sync::C1BusSync,
    ) {
        state.set_c1_bus_sync(sync);
    }

    fn snapshot_prefetch_interrupt_level(state: &Self::Snapshot) -> Option<u8> {
        state.prefetch_interrupt_level()
    }

    fn restore_snapshot_prefetch_interrupt_level(
        state: &mut Self::Snapshot,
        level: Option<u8>,
    ) -> Result<(), String> {
        state.restore_prefetch_interrupt_level(level)
    }

    fn snapshot_paula_ipl_stage(
        state: &Self::Snapshot,
    ) -> common_commodore_amiga::paula_ipl::PaulaIplStage {
        state.paula_ipl_stage()
    }

    fn set_snapshot_paula_ipl_stage(
        state: &mut Self::Snapshot,
        stage: common_commodore_amiga::paula_ipl::PaulaIplStage,
    ) {
        state.set_paula_ipl_stage(stage);
    }

    fn snapshot_ersy_beam_readback(state: &Self::Snapshot) -> Option<[u16; 2]> {
        state.ersy_beam_readback()
    }

    fn restore_snapshot_ersy_beam_readback(state: &mut Self::Snapshot, readback: Option<[u16; 2]>) {
        state.restore_ersy_beam_readback(readback);
    }

    fn snapshot_blitter_b_shift_latch(state: &Self::Snapshot) -> Option<(u16, u16)> {
        state.blitter_b_shift_latch()
    }

    fn restore_snapshot_blitter_b_shift_latch(
        state: &mut Self::Snapshot,
        latch: Option<(u16, u16)>,
    ) {
        state.restore_blitter_b_shift_latch(latch);
    }

    fn snapshot_blitter_d_hold(state: &Self::Snapshot) -> u16 {
        state.blitter_d_hold()
    }

    fn restore_snapshot_blitter_d_hold(state: &mut Self::Snapshot, word: u16) {
        state.restore_blitter_d_hold(word);
    }

    fn snapshot_sprite_enable_history(state: &Self::Snapshot) -> [bool; 2] {
        state.sprite_enable_history()
    }

    fn restore_snapshot_sprite_enable_history(
        state: &mut Self::Snapshot,
        history: Option<[bool; 2]>,
    ) {
        state.restore_sprite_enable_history(history);
    }

    fn snapshot_denise_shifter_stages(state: &Self::Snapshot) -> DeniseShifterStages {
        state.denise_shifter_stages()
    }

    fn restore_snapshot_denise_shifter_stages(
        state: &mut Self::Snapshot,
        stages: DeniseShifterStages,
    ) {
        state.restore_denise_shifter_stages(stages);
    }

    fn snapshot_display_gate_delay(state: &Self::Snapshot) -> u8 {
        state.display_gate_delay()
    }

    fn restore_snapshot_display_gate_delay(
        state: &mut Self::Snapshot,
        delay: Option<u8>,
    ) -> Result<(), String> {
        state.restore_display_gate_delay(delay)
    }

    fn snapshot_interrupt_level_history(
        state: &Self::Snapshot,
    ) -> motorola_68000::interrupt_sample::InterruptLevelHistory {
        state.interrupt_level_history()
    }

    fn restore_snapshot_interrupt_level_history(
        state: &mut Self::Snapshot,
        history: motorola_68000::interrupt_sample::InterruptLevelHistory,
    ) {
        state.restore_interrupt_level_history(history);
    }

    fn snapshot_blitter_interrupt_stage(
        state: &Self::Snapshot,
    ) -> common_commodore_amiga::BlitterInterruptStage {
        state.blitter_interrupt_stage()
    }

    fn set_snapshot_blitter_interrupt_stage(
        state: &mut Self::Snapshot,
        stage: common_commodore_amiga::BlitterInterruptStage,
    ) {
        state.set_blitter_interrupt_stage(stage);
    }

    fn snapshot_copper_pending_jump(state: &Self::Snapshot) -> Option<u8> {
        state.copper_pending_jump()
    }

    fn restore_snapshot_copper_pending_jump(
        state: &mut Self::Snapshot,
        jump: Option<u8>,
    ) -> Result<(), String> {
        state.restore_copper_pending_jump(jump)
    }

    fn settle_snapshot_paula_ipl_stage(state: &mut Self::Snapshot) {
        state.settle_paula_ipl_stage();
    }

    fn migrate_v66_snapshot(state: &mut Self::Snapshot, config: AmigaConfig) {
        if matches!(
            config.model(),
            Model::A500PlusEcsPal | Model::A500PlusEcsNtsc
        ) {
            state.enable_onboard_rtc();
        }
    }

    fn build(firmware: &[u8], config: AmigaConfig) -> Self {
        crate::runtime::build_amiga_ecs(config, firmware)
    }

    fn has_ide_media(&self) -> bool {
        EcsCore::<C>::has_ide(self)
    }

    fn attach_ide(
        &mut self,
        image: Vec<u8>,
        geometry: IdeGeometry,
        writable: bool,
    ) -> Result<(), String> {
        EcsCore::<C>::attach_ide(self, image, geometry, writable)
    }

    fn ide_snapshot(&self) -> Option<GayleIdeState> {
        EcsCore::<C>::ide_snapshot(self)
    }

    fn restore_ide_snapshot(&mut self, state: GayleIdeState) -> Result<(), String> {
        EcsCore::<C>::restore_ide_snapshot(self, state)
    }

    fn export_writable_ide(&self) -> Option<&[u8]> {
        EcsCore::<C>::export_writable_ide(self)
    }

    fn save_pcmcia_slot(&self) -> Option<PcmciaSlotSave> {
        EcsCore::<C>::save_pcmcia_slot(self)
    }

    fn restore_pcmcia_slot(&mut self, save: PcmciaSlotSave) -> Result<(), String> {
        EcsCore::<C>::restore_pcmcia_slot(self, save)
    }

    fn compact_flash(&self) -> Option<&CompactFlashCard> {
        EcsCore::<C>::compact_flash(self)
    }

    fn insert_compact_flash(&mut self, card: CompactFlashCard) -> Result<(), String> {
        EcsCore::<C>::insert_compact_flash(self, card)
            .map(drop)
            .map_err(|_| "only an A600 or A1200 has a PCMCIA slot".into())
    }

    fn keep_pcmcia_card_from(&mut self, previous: &mut Self) {
        EcsCore::<C>::keep_pcmcia_card_from(self, previous);
    }

    fn rebuild(&mut self, firmware: &[u8], config: AmigaConfig) {
        let mut rebuilt = Self::build(firmware, config);
        rebuilt.remount_ide_from(self);
        rebuilt.remount_pcmcia_from(self);
        *self = rebuilt;
    }

    fn tick(&mut self) {
        EcsCore::<C>::tick(self);
    }

    fn advance_to_cpu_boundary(&mut self) -> bool {
        EcsCore::<C>::advance_to_cpu_boundary(self)
    }

    fn drain_cpu_boundaries(&mut self) -> impl Iterator<Item = CpuTraceEntry> {
        EcsCore::<C>::drain_cpu_boundaries(self).map(|boundary| {
            (
                boundary.system_tick,
                boundary.instr_start_pc,
                boundary.sr,
                boundary.opcode,
            )
        })
    }

    fn frame_ticks(&self) -> u64 {
        match self.region() {
            AgnusRegion::Pal => crate::A500_PAL_FRAME_TICKS,
            AgnusRegion::Ntsc => crate::A500_NTSC_FRAME_TICKS,
        }
    }

    fn set_display_deferral(&mut self, enabled: bool) {
        if enabled {
            EcsCore::<C>::set_drawing_thread(self, true);
        }
        EcsCore::<C>::set_display_deferral(self, enabled);
    }

    fn video_field_count(&self) -> u64 {
        self.denise()
            .completed_display_field_count(self.agnus().vbl_count)
    }

    fn cck_hz(&self) -> u64 {
        match self.region() {
            AgnusRegion::Pal => crate::A500_PAL_CCK_HZ,
            AgnusRegion::Ntsc => crate::A500_NTSC_CCK_HZ,
        }
    }

    fn chipset_framebuffer(&self) -> &[u32] {
        self.denise().framebuffer()
    }

    fn mix_audio_stereo(&self) -> (f32, f32) {
        self.paula().mix_audio_stereo()
    }

    fn audio_output_levels(&self) -> u64 {
        self.paula().output_levels()
    }

    fn led_filter_engaged(&self) -> bool {
        self.cia_a().power_led()
    }

    fn key_event(&mut self, code: u8, pressed: bool) {
        EcsCore::<C>::key_event(self, code, pressed);
    }

    fn move_mouse_port0(&mut self, dx: i32, dy: i32) {
        EcsCore::<C>::move_mouse_port0(self, dx, dy);
    }

    fn set_mouse_button_port0(&mut self, button: &str, pressed: bool) {
        EcsCore::<C>::set_mouse_button_port0(self, button, pressed);
    }

    fn set_joystick_control(&mut self, port: u8, name: &str, pressed: bool) {
        let _ = EcsCore::<C>::set_joystick_control(self, port, name, pressed);
    }

    fn set_parallel_joysticks(&mut self, fitted: bool) {
        EcsCore::<C>::set_parallel_joysticks(self, fitted);
    }

    fn parallel_port(&self) -> &ParallelPort {
        EcsCore::<C>::parallel_port(self)
    }

    fn change_parallel_port<R>(&mut self, change: impl FnOnce(&mut ParallelPort) -> R) -> R {
        EcsCore::<C>::change_parallel_port(self, change)
    }

    fn extra_joysticks(&self) -> common_commodore_amiga::ExtraJoysticks {
        EcsCore::<C>::extra_joysticks(self)
    }

    fn restore_extra_joysticks(&mut self, joysticks: common_commodore_amiga::ExtraJoysticks) {
        EcsCore::<C>::restore_extra_joysticks(self, joysticks);
    }

    fn set_controller_ports_empty(&mut self, empty: bool) {
        EcsCore::<C>::set_controller_ports_empty(self, empty);
    }

    fn pot_charge(&self) -> common_commodore_amiga_ocs::PotCharge {
        EcsCore::<C>::pot_charge(self)
    }

    fn restore_pot_charge(&mut self, charge: common_commodore_amiga_ocs::PotCharge) {
        EcsCore::<C>::restore_pot_charge(self, charge);
    }

    fn serial_port(&self) -> common_commodore_amiga_ocs::SerialPort {
        EcsCore::<C>::serial_port(self)
    }

    fn restore_serial_port(&mut self, port: common_commodore_amiga_ocs::SerialPort) {
        EcsCore::<C>::restore_serial_port(self, port);
    }

    fn cpu_clocks_owed(&self) -> i32 {
        EcsCore::<C>::cpu_clocks_owed(self)
    }

    fn restore_cpu_clocks_owed(&mut self, clocks: i32) {
        EcsCore::<C>::restore_cpu_clocks_owed(self, clocks);
    }

    fn fit_floppy_drive(&mut self, unit: usize) -> bool {
        self.fit_drive(unit)
    }

    fn floppy_drive_fitted(&self, unit: usize) -> bool {
        self.drives().is_fitted(unit)
    }

    fn insert_floppy(
        &mut self,
        unit: usize,
        adf: Adf,
        change_pending: bool,
        writable: bool,
    ) -> bool {
        self.mount_adf_in(unit, adf, change_pending, writable)
    }

    fn reattach_floppy(&mut self, unit: usize, adf: Adf, writable: bool) -> bool {
        self.reattach_adf_in(unit, adf, writable)
    }

    fn eject_floppy(&mut self, unit: usize) {
        self.eject_disk_in(unit);
    }

    fn floppy_image_bytes(&self, unit: usize) -> Option<Vec<u8>> {
        self.drives().drive(unit)?.save_adf()
    }

    fn floppy_image_writable(&self, unit: usize) -> Option<bool> {
        self.drives()
            .drive(unit)?
            .diagnostic_snapshot()
            .disk_writable
    }

    fn snapshot_state(&self) -> Self::Snapshot {
        EcsCore::<C>::snapshot_state(self)
    }

    fn restore_snapshot_state(&mut self, snapshot: Self::Snapshot) -> Result<(), String> {
        if self.gayle_diagnostic_snapshot().is_none() && !snapshot.rtc_present() {
            return Err("A500+ onboard RTC must be present".to_owned());
        }
        EcsCore::<C>::restore_snapshot_state(self, snapshot)
    }

    fn validate_configuration(&self, config: AmigaConfig) -> Result<(), String> {
        validate_live_dma_pipeline(self.agnus())?;
        self.denise().validate_pending_bitplane_dma()?;
        validate_machine_configuration(
            config,
            MachineConfigurationState {
                region: self.region(),
                agnus_id: self.agnus().agnus_id,
                cpu_model: self.active_cpu().model(),
                cpu_variant_state_coherent: self.active_cpu().variant_state_is_coherent(),
                cpu_clock_numerator: self.cpu_clock().numerator(),
                cpu_clock_denominator: self.cpu_clock().denominator(),
                cpu_domain_phase_coherent: self.cpu_domain_phase_is_coherent(),
                chip_ram_bytes: self.memory().chip_ram_size(),
                slow_ram_bytes: self.memory().slow_ram_size(),
                fast_ram: self.autoconfig().map_or(&[], std::slice::from_ref),
                a530_config: None,
                a530_ram_bytes: None,
                a530_autoconfig_state: None,
                a530_configuration_coherent: true,
                synchronized_bridge_present: false,
                synchronized_bridge_coherent: true,
                gayle_present: self.gayle_diagnostic_snapshot().is_some(),
                gary_gayle_decode_enabled: self.gary().gayle_present(),
            },
        )
    }

    fn variant_query_paths() -> &'static [&'static str] {
        ECS_VARIANT_QUERY_PATHS
    }

    fn resolve_variant_query(&self, path: &str) -> Result<Option<Value>, QueryError> {
        // Folded chip snapshots (#456): grouped `agnus` / `paula` / `cia`
        // / `blitter` / `chipset` / `denise` / `disk` objects +
        // per-field leaves, including the ECS programmable-timing state.
        if let Some(value) = resolve_chip_query(self, path) {
            return Ok(Some(value));
        }
        let value = match path {
            "memory.overlay" => json!(self.memory().overlay()),
            "cpu.pc" => json!(self.cpu().regs.pc),
            "cpu.sr" => json!(self.cpu().regs.sr),
            "cpu.ipl" => json!(self.cpu().ipl),
            "sprite0.dma_on" => json!(self.agnus().sprite_dma_on(0)),
            "sprite0.vstart" => json!(self.agnus().sprite_vstart(0)),
            "sprite0.vstop" => json!(self.agnus().sprite_vstop(0)),
            "sprite0.pixels_rendered" => {
                json!(self.denise().ocs.sprite_pixels_rendered(0))
            }
            "sprite0.ptr" => json!(self.agnus().spr_pt[0]),
            "debug.dsk_write_count" => json!(self.debug_dsk_log.len()),
            "debug.last_dsk_write" => {
                json!(self.debug_dsk_log.last().map(|(cck, pc, reg, val)| {
                    json!({"cck": cck, "pc": pc, "reg": reg, "val": val})
                }))
            }
            "display.color00" => json!(self.color(0)),
            "display.color01" => json!(self.color(1)),
            "keyboard.state" => json!(self.keyboard().debug_state_name()),
            "keyboard.queued" => json!(self.keyboard().queued_key_count()),
            "input.joy0dat" => json!(self.joy0dat()),
            "input.joy1dat" => json!(self.joy1dat()),
            _ => return Ok(None),
        };
        Ok(Some(value))
    }
}

/// Fixed A500Plus Pal runtime.
pub type AmigaA500PlusPalRuntime =
    AmigaRuntime<machine_commodore_amiga_a500_plus_pal::AmigaA500Plus>;
/// Fixed A500Plus Ntsc runtime.
pub type AmigaA500PlusNtscRuntime =
    AmigaRuntime<machine_commodore_amiga_a500_plus_ntsc::AmigaA500Plus>;
/// Fixed A600 Pal runtime.
pub type AmigaA600PalRuntime = AmigaRuntime<machine_commodore_amiga_a600_pal::AmigaA600>;
/// Fixed A600 Ntsc runtime.
pub type AmigaA600NtscRuntime = AmigaRuntime<machine_commodore_amiga_a600_ntsc::AmigaA600>;

// ===================================================================
// Fixed A1200 owners — shared AGA chipset and 68EC020 wiring.
//
// The chip stack uses AGA Alice (Agnus replacement) + AGA Lisa (Denise
// replacement, exposed as `Denise<DeniseAga>`) + Paula 8364 + the same
// two-CIA pair + the AGA-specific Gayle controller (IDE + control
// registers). For the trait impl, the surface is mechanically the same
// as OCS / ECS — only the snapshot type and query-path catalogue differ
// (A1000 paths drop; Akiko remains future CD32 board work).
// ===================================================================

/// AGA query paths. Drops the A1000-only paths (no A1200 bootstrap ROM
/// or WOM) and adds AGA-specific paths as Phase 2 chip-level tools
/// land. CPU / Agnus / Paula / disk / keyboard paths share the same
/// names as OCS / ECS so curriculum scripts targeting "cpu.pc"
/// work across the family.
const AGA_VARIANT_QUERY_PATHS: &[&str] = amiga_variant_query_paths!(
    "aga",
    "aga.deniseid",
    "aga.bplcon3",
    "aga.bplcon3_bank",
    "aga.bplcon3_loct",
    "aga.bplcon4",
    "aga.spr_width",
    "aga.ham_prev_rgb24",
    "aga.programmed_hblank_active",
    "aga.vertical_blanking",
    "aga.vertical_blanking.previous_horizontal_strobe",
    "aga.vertical_blanking.pending_fixed",
    "aga.vertical_blanking.pending_programmed",
    "aga.vertical_blanking.fixed_active",
    "aga.vertical_blanking.programmed_active",
    "aga.delayed_color_write",
    "aga.pending_early_color_write",
    "aga.programmed_hblank_input",
    "aga.programmed_hblank_visible",
    "aga.programmed_hblank_pipeline",
    "aga.bplcon1_visible",
    "aga.bplcon1_pipeline",
    "aga.palette_24_nonzero_per_bank",
    "aga.palette_24",
    "aga.palette_genlock",
    "aga.palette_24_bank0",
    "aga.ocs_palette_12bit",
);

impl<C: A1200Configuration> AmigaMachine for A1200Core<C> {
    const CHIPSET_FB_WIDTH: u32 = common_commodore_amiga_aga::FB_WIDTH;
    const CHIPSET_FB_HEIGHT: u32 = FB_HEIGHT;

    type Snapshot = AmigaA1200Snapshot;

    fn snapshot_c1_bus_sync(state: &Self::Snapshot) -> common_commodore_amiga::c1_sync::C1BusSync {
        state.c1_bus_sync()
    }

    fn set_snapshot_c1_bus_sync(
        state: &mut Self::Snapshot,
        sync: common_commodore_amiga::c1_sync::C1BusSync,
    ) {
        state.set_c1_bus_sync(sync);
    }

    fn snapshot_prefetch_interrupt_level(state: &Self::Snapshot) -> Option<u8> {
        state.prefetch_interrupt_level()
    }

    fn restore_snapshot_prefetch_interrupt_level(
        state: &mut Self::Snapshot,
        level: Option<u8>,
    ) -> Result<(), String> {
        state.restore_prefetch_interrupt_level(level)
    }

    fn snapshot_paula_ipl_stage(
        state: &Self::Snapshot,
    ) -> common_commodore_amiga::paula_ipl::PaulaIplStage {
        state.paula_ipl_stage()
    }

    fn set_snapshot_paula_ipl_stage(
        state: &mut Self::Snapshot,
        stage: common_commodore_amiga::paula_ipl::PaulaIplStage,
    ) {
        state.set_paula_ipl_stage(stage);
    }

    fn snapshot_ersy_beam_readback(state: &Self::Snapshot) -> Option<[u16; 2]> {
        state.ersy_beam_readback()
    }

    fn restore_snapshot_ersy_beam_readback(state: &mut Self::Snapshot, readback: Option<[u16; 2]>) {
        state.restore_ersy_beam_readback(readback);
    }

    fn snapshot_blitter_b_shift_latch(state: &Self::Snapshot) -> Option<(u16, u16)> {
        state.blitter_b_shift_latch()
    }

    fn restore_snapshot_blitter_b_shift_latch(
        state: &mut Self::Snapshot,
        latch: Option<(u16, u16)>,
    ) {
        state.restore_blitter_b_shift_latch(latch);
    }

    fn snapshot_blitter_d_hold(state: &Self::Snapshot) -> u16 {
        state.blitter_d_hold()
    }

    fn restore_snapshot_blitter_d_hold(state: &mut Self::Snapshot, word: u16) {
        state.restore_blitter_d_hold(word);
    }

    fn snapshot_sprite_enable_history(state: &Self::Snapshot) -> [bool; 2] {
        state.sprite_enable_history()
    }

    fn restore_snapshot_sprite_enable_history(
        state: &mut Self::Snapshot,
        history: Option<[bool; 2]>,
    ) {
        state.restore_sprite_enable_history(history);
    }

    fn snapshot_denise_shifter_stages(state: &Self::Snapshot) -> DeniseShifterStages {
        state.denise_shifter_stages()
    }

    fn restore_snapshot_denise_shifter_stages(
        state: &mut Self::Snapshot,
        stages: DeniseShifterStages,
    ) {
        state.restore_denise_shifter_stages(stages);
    }

    fn snapshot_display_gate_delay(state: &Self::Snapshot) -> u8 {
        state.display_gate_delay()
    }

    fn restore_snapshot_display_gate_delay(
        state: &mut Self::Snapshot,
        delay: Option<u8>,
    ) -> Result<(), String> {
        state.restore_display_gate_delay(delay)
    }

    fn snapshot_interrupt_level_history(
        state: &Self::Snapshot,
    ) -> motorola_68000::interrupt_sample::InterruptLevelHistory {
        state.interrupt_level_history()
    }

    fn restore_snapshot_interrupt_level_history(
        state: &mut Self::Snapshot,
        history: motorola_68000::interrupt_sample::InterruptLevelHistory,
    ) {
        state.restore_interrupt_level_history(history);
    }

    fn snapshot_blitter_interrupt_stage(
        state: &Self::Snapshot,
    ) -> common_commodore_amiga::BlitterInterruptStage {
        state.blitter_interrupt_stage()
    }

    fn set_snapshot_blitter_interrupt_stage(
        state: &mut Self::Snapshot,
        stage: common_commodore_amiga::BlitterInterruptStage,
    ) {
        state.set_blitter_interrupt_stage(stage);
    }

    fn snapshot_copper_pending_jump(state: &Self::Snapshot) -> Option<u8> {
        state.copper_pending_jump()
    }

    fn restore_snapshot_copper_pending_jump(
        state: &mut Self::Snapshot,
        jump: Option<u8>,
    ) -> Result<(), String> {
        state.restore_copper_pending_jump(jump)
    }

    fn settle_snapshot_paula_ipl_stage(state: &mut Self::Snapshot) {
        state.settle_paula_ipl_stage();
    }

    fn build(firmware: &[u8], config: AmigaConfig) -> Self {
        crate::runtime::build_amiga_a1200(config, firmware)
    }

    fn has_ide_media(&self) -> bool {
        self.gayle_diagnostic_snapshot().ide.drive_attached
    }

    fn attach_ide(
        &mut self,
        image: Vec<u8>,
        geometry: IdeGeometry,
        writable: bool,
    ) -> Result<(), String> {
        if writable {
            self.attach_writable_ide(image, geometry)
        } else {
            self.attach_read_only_ide(image, geometry)
        }
        .map_err(|err| err.to_string())
    }

    fn ide_snapshot(&self) -> Option<GayleIdeState> {
        A1200Core::<C>::ide_snapshot(self)
    }

    fn restore_ide_snapshot(&mut self, state: GayleIdeState) -> Result<(), String> {
        A1200Core::<C>::restore_ide_snapshot(self, state)
            .map_err(|_| "invalid Gayle IDE state".into())
    }

    fn export_writable_ide(&self) -> Option<&[u8]> {
        A1200Core::<C>::export_writable_ide(self)
    }

    fn save_pcmcia_slot(&self) -> Option<PcmciaSlotSave> {
        A1200Core::<C>::save_pcmcia_slot(self)
    }

    fn restore_pcmcia_slot(&mut self, save: PcmciaSlotSave) -> Result<(), String> {
        A1200Core::<C>::restore_pcmcia_slot(self, save);
        Ok(())
    }

    fn compact_flash(&self) -> Option<&CompactFlashCard> {
        A1200Core::<C>::compact_flash(self)
    }

    fn insert_compact_flash(&mut self, card: CompactFlashCard) -> Result<(), String> {
        A1200Core::<C>::insert_compact_flash(self, card);
        Ok(())
    }

    fn keep_pcmcia_card_from(&mut self, previous: &mut Self) {
        A1200Core::<C>::keep_pcmcia_card_from(self, previous);
    }

    fn rebuild(&mut self, firmware: &[u8], config: AmigaConfig) {
        let mut rebuilt = Self::build(firmware, config);
        rebuilt.remount_ide_from(self);
        rebuilt.remount_pcmcia_from(self);
        *self = rebuilt;
    }

    fn tick(&mut self) {
        A1200Core::<C>::tick(self);
    }

    fn advance_to_cpu_boundary(&mut self) -> bool {
        A1200Core::<C>::advance_to_cpu_boundary(self)
    }

    fn drain_cpu_boundaries(&mut self) -> impl Iterator<Item = CpuTraceEntry> {
        A1200Core::<C>::drain_cpu_boundaries(self).map(|boundary| {
            (
                boundary.system_tick,
                boundary.instr_start_pc,
                boundary.sr,
                boundary.opcode,
            )
        })
    }

    fn frame_ticks(&self) -> u64 {
        match self.region() {
            AgnusRegion::Pal => crate::A500_PAL_FRAME_TICKS,
            AgnusRegion::Ntsc => crate::A500_NTSC_FRAME_TICKS,
        }
    }

    fn set_display_deferral(&mut self, enabled: bool) {
        if enabled {
            A1200Core::<C>::set_drawing_thread(self, true);
        }
        A1200Core::<C>::set_display_deferral(self, enabled);
    }

    fn video_field_count(&self) -> u64 {
        self.denise()
            .completed_display_field_count(self.agnus().vbl_count)
    }

    fn cck_hz(&self) -> u64 {
        // AGA uses the same master clock as OCS / ECS (28.375160 MHz
        // PAL, 28.636360 MHz NTSC); the chip-RAM bus is double-pumped
        // for 32-bit fetches but the CCK rate at master/8 is unchanged.
        match self.region() {
            AgnusRegion::Pal => crate::A500_PAL_CCK_HZ,
            AgnusRegion::Ntsc => crate::A500_NTSC_CCK_HZ,
        }
    }

    fn chipset_framebuffer(&self) -> &[u32] {
        self.denise().framebuffer()
    }

    fn mix_audio_stereo(&self) -> (f32, f32) {
        self.paula().mix_audio_stereo()
    }

    fn audio_output_levels(&self) -> u64 {
        self.paula().output_levels()
    }

    fn led_filter_engaged(&self) -> bool {
        self.cia_a().power_led()
    }

    fn key_event(&mut self, code: u8, pressed: bool) {
        A1200Core::<C>::key_event(self, code, pressed);
    }

    fn move_mouse_port0(&mut self, dx: i32, dy: i32) {
        A1200Core::<C>::move_mouse_port0(self, dx, dy);
    }

    fn set_mouse_button_port0(&mut self, button: &str, pressed: bool) {
        A1200Core::<C>::set_mouse_button_port0(self, button, pressed);
    }

    fn set_joystick_control(&mut self, port: u8, name: &str, pressed: bool) {
        let _ = A1200Core::<C>::set_joystick_control(self, port, name, pressed);
    }

    fn set_parallel_joysticks(&mut self, fitted: bool) {
        A1200Core::<C>::set_parallel_joysticks(self, fitted);
    }

    fn parallel_port(&self) -> &ParallelPort {
        A1200Core::<C>::parallel_port(self)
    }

    fn change_parallel_port<R>(&mut self, change: impl FnOnce(&mut ParallelPort) -> R) -> R {
        A1200Core::<C>::change_parallel_port(self, change)
    }

    fn extra_joysticks(&self) -> common_commodore_amiga::ExtraJoysticks {
        A1200Core::<C>::extra_joysticks(self)
    }

    fn restore_extra_joysticks(&mut self, joysticks: common_commodore_amiga::ExtraJoysticks) {
        A1200Core::<C>::restore_extra_joysticks(self, joysticks);
    }

    fn set_controller_ports_empty(&mut self, empty: bool) {
        A1200Core::<C>::set_controller_ports_empty(self, empty);
    }

    fn pot_charge(&self) -> common_commodore_amiga_ocs::PotCharge {
        A1200Core::<C>::pot_charge(self)
    }

    fn restore_pot_charge(&mut self, charge: common_commodore_amiga_ocs::PotCharge) {
        A1200Core::<C>::restore_pot_charge(self, charge);
    }

    fn serial_port(&self) -> common_commodore_amiga_ocs::SerialPort {
        A1200Core::<C>::serial_port(self)
    }

    fn restore_serial_port(&mut self, port: common_commodore_amiga_ocs::SerialPort) {
        A1200Core::<C>::restore_serial_port(self, port);
    }

    fn cpu_clocks_owed(&self) -> i32 {
        A1200Core::<C>::cpu_clocks_owed(self)
    }

    fn restore_cpu_clocks_owed(&mut self, clocks: i32) {
        A1200Core::<C>::restore_cpu_clocks_owed(self, clocks);
    }

    fn last_cpu_chip_bus_cck(&self) -> Option<u64> {
        A1200Core::<C>::last_cpu_chip_bus_cck(self)
    }

    fn restore_last_cpu_chip_bus_cck(&mut self, cck: Option<u64>) -> Result<(), String> {
        A1200Core::<C>::restore_last_cpu_chip_bus_cck(self, cck)
    }

    fn fit_floppy_drive(&mut self, unit: usize) -> bool {
        self.fit_drive(unit)
    }

    fn floppy_drive_fitted(&self, unit: usize) -> bool {
        self.drives().is_fitted(unit)
    }

    fn insert_floppy(
        &mut self,
        unit: usize,
        adf: Adf,
        change_pending: bool,
        writable: bool,
    ) -> bool {
        self.mount_adf_in(unit, adf, change_pending, writable)
    }

    fn reattach_floppy(&mut self, unit: usize, adf: Adf, writable: bool) -> bool {
        self.reattach_adf_in(unit, adf, writable)
    }

    fn eject_floppy(&mut self, unit: usize) {
        self.eject_disk_in(unit);
    }

    fn floppy_image_bytes(&self, unit: usize) -> Option<Vec<u8>> {
        self.drives().drive(unit)?.save_adf()
    }

    fn floppy_image_writable(&self, unit: usize) -> Option<bool> {
        self.drives()
            .drive(unit)?
            .diagnostic_snapshot()
            .disk_writable
    }

    fn snapshot_state(&self) -> Self::Snapshot {
        A1200Core::<C>::snapshot_state(self)
    }

    fn restore_snapshot_state(&mut self, snapshot: Self::Snapshot) -> Result<(), String> {
        A1200Core::<C>::restore_snapshot_state(self, snapshot)
    }

    fn validate_configuration(&self, config: AmigaConfig) -> Result<(), String> {
        validate_live_dma_pipeline(self.agnus())?;
        self.denise().validate_pending_bitplane_dma()?;
        validate_machine_configuration(
            config,
            MachineConfigurationState {
                region: self.region(),
                agnus_id: self.agnus().agnus_id,
                cpu_model: self.active_cpu().model(),
                cpu_variant_state_coherent: self.active_cpu().variant_state_is_coherent(),
                cpu_clock_numerator: self.cpu_clock().numerator(),
                cpu_clock_denominator: self.cpu_clock().denominator(),
                cpu_domain_phase_coherent: self.cpu_domain_phase_is_coherent(),
                chip_ram_bytes: self.memory().chip_ram_size(),
                slow_ram_bytes: self.memory().slow_ram_size(),
                fast_ram: self.autoconfig().map_or(&[], std::slice::from_ref),
                a530_config: None,
                a530_ram_bytes: None,
                a530_autoconfig_state: None,
                a530_configuration_coherent: true,
                synchronized_bridge_present: false,
                synchronized_bridge_coherent: true,
                gayle_present: true,
                gary_gayle_decode_enabled: self.gary().gayle_present(),
            },
        )
    }

    fn variant_query_paths() -> &'static [&'static str] {
        AGA_VARIANT_QUERY_PATHS
    }

    fn resolve_variant_query(&self, path: &str) -> Result<Option<Value>, QueryError> {
        // Folded chip snapshots (#456): the shared `agnus` / `paula` /
        // `cia` / `blitter` / `chipset` / `disk` groups plus the
        // AGA-only `aga` group (Lisa registers + 24-bit palette).
        if let Some(value) = resolve_chip_query(self, path) {
            return Ok(Some(value));
        }
        if is_chip(path, "aga") {
            return Ok(aga_snapshot(self).and_then(|snap| chip_field(path, "aga", snap)));
        }
        let value = match path {
            "memory.overlay" => json!(self.memory().overlay()),
            "cpu.pc" => json!(self.cpu().regs.pc),
            "cpu.sr" => json!(self.cpu().regs.sr),
            "cpu.ipl" => json!(self.cpu().ipl),
            "sprite0.dma_on" => json!(self.agnus().sprite_dma_on(0)),
            "sprite0.vstart" => json!(self.agnus().sprite_vstart(0)),
            "sprite0.vstop" => json!(self.agnus().sprite_vstop(0)),
            "sprite0.pixels_rendered" => {
                json!(self.denise().ocs.sprite_pixels_rendered(0))
            }
            "sprite0.ptr" => json!(self.agnus().spr_pt[0]),
            "debug.dsk_write_count" => json!(self.debug_dsk_log.len()),
            "debug.last_dsk_write" => {
                json!(self.debug_dsk_log.last().map(|(cck, pc, reg, val)| {
                    json!({"cck": cck, "pc": pc, "reg": reg, "val": val})
                }))
            }
            "display.color00" => json!(self.color(0)),
            "display.color01" => json!(self.color(1)),
            "keyboard.state" => json!(self.keyboard().debug_state_name()),
            "keyboard.queued" => json!(self.keyboard().queued_key_count()),
            "input.joy0dat" => json!(self.joy0dat()),
            "input.joy1dat" => json!(self.joy1dat()),
            _ => return Ok(None),
        };
        Ok(Some(value))
    }
}

/// Fixed PAL A1200 runtime.
pub type AmigaA1200PalRuntime = AmigaRuntime<AmigaA1200Pal>;
/// Fixed NTSC A1200 runtime.
pub type AmigaA1200NtscRuntime = AmigaRuntime<AmigaA1200Ntsc>;

// ===================================================================
// AmigaRuntimeKind — runtime-time dispatch over OCS / ECS / AGA.
//
// Verifier binaries (emu198x-amiga) take a
// `--model` argument that may pick either an OCS or an ECS variant.
// Storing a concrete `AmigaA500Rev5PalRuntime` field in the binary forces
// every model through OCS chips even when the Model is ECS-flavoured
// (e.g. `A500PlusEcsPal`). `AmigaRuntimeKind` is the dispatcher: it
// wraps the active chipset-tier runtime and forwards the `MachineCore`
// surface to the inner case selected by the model.
// ===================================================================

/// Runtime-time dispatch over the available Amiga machine kinds.
/// Constructed via `AmigaRuntimeKind::new(model, firmware)` (or
/// `from_firmware` / `blank`); the inner case matches the model's OCS,
/// ECS or AGA tier. Implements `MachineCore` so callers can drive it like
/// any other runtime.
// One instance per session, held for its lifetime; boxing the larger
// variant would only add heap indirection to the hot per-tick
// `MachineCore` forwarding path.
//
// Each regional motherboard has its own fixed type and dispatch arm.
// See `decisions/amiga-remaining-board-owners.md` for the override
// of the historical chipset-only grouping.
#[allow(clippy::large_enum_variant)]
pub enum AmigaRuntimeKind {
    /// Fixed PAL A1000 bootstrap/WOM owner.
    A1000Pal(AmigaA1000PalRuntime),
    A1000Ntsc(AmigaA1000NtscRuntime),
    A500Rev5Pal(AmigaA500Rev5PalRuntime),
    A500Rev5Ntsc(AmigaA500Rev5NtscRuntime),
    A500Rev6APal(AmigaA500Rev6APalRuntime),
    A500Rev6ANtsc(AmigaA500Rev6ANtscRuntime),
    A2000CrRev6Pal(AmigaA2000CrRev6PalRuntime),
    A2000CrRev6Ntsc(AmigaA2000CrRev6NtscRuntime),
    /// ECS chip stack — A500+ and A600 today; A3000 follows once its
    /// machine-specific chips are ported.
    /// Fixed A500Plus Pal owner.
    A500PlusPal(AmigaA500PlusPalRuntime),
    /// Fixed A500Plus Ntsc owner.
    A500PlusNtsc(AmigaA500PlusNtscRuntime),
    /// Fixed A600 Pal owner.
    A600Pal(AmigaA600PalRuntime),
    /// Fixed A600 Ntsc owner.
    A600Ntsc(AmigaA600NtscRuntime),
    /// Fixed PAL A1200 AGA owner.
    AgaPal(AmigaA1200PalRuntime),
    /// Fixed NTSC A1200 AGA owner.
    AgaNtsc(AmigaA1200NtscRuntime),
}

pub(crate) const PCMCIA_SLOT: &str = "pcmcia-0";

/// Fit a hard disk, or say why this machine couldn't use it.
fn fit_hdf<M: AmigaMachine>(
    runtime: &mut AmigaRuntime<M>,
    image: Vec<u8>,
    writable: bool,
) -> Result<(), String> {
    hard_disk::check_driver(runtime.firmware_rom())?;
    let geometry = hard_disk::geometry(&image)?;
    runtime.machine_mut().attach_ide(image, geometry, writable)
}

impl AmigaRuntimeKind {
    /// Fit a write-protected hard disk holding `image` to an A600 or A1200.
    ///
    /// # Errors
    ///
    /// Returns [`emu198x_shell::MachineError::InvalidMedia`] for an image that
    /// the machine's own Kickstart couldn't use, and for a model without the
    /// IDE connector. The reason says what to do about it.
    pub fn mount_read_only_hdf(
        &mut self,
        image: Vec<u8>,
    ) -> Result<(), emu198x_shell::MachineError> {
        self.mount_hdf(image, false)
    }

    /// Fit a hard disk that the guest can write to, in memory only. A save
    /// holds the whole disk.
    ///
    /// # Errors
    ///
    /// As [`Self::mount_read_only_hdf`].
    pub fn mount_writable_hdf(
        &mut self,
        image: Vec<u8>,
    ) -> Result<(), emu198x_shell::MachineError> {
        self.mount_hdf(image, true)
    }

    fn mount_hdf(
        &mut self,
        image: Vec<u8>,
        writable: bool,
    ) -> Result<(), emu198x_shell::MachineError> {
        match self {
            Self::A600Pal(runtime) => fit_hdf(runtime, image, writable),
            Self::A600Ntsc(runtime) => fit_hdf(runtime, image, writable),
            Self::AgaPal(runtime) => fit_hdf(runtime, image, writable),
            Self::AgaNtsc(runtime) => fit_hdf(runtime, image, writable),
            _ => Err("only an A600 or A1200 has a connector for this hard disk".into()),
        }
        .map_err(|reason| emu198x_shell::MachineError::InvalidMedia {
            slot: hard_disk::HDF_SLOT.into(),
            reason,
        })
    }

    /// Put a battery-backed RAM card holding `image` in the PCMCIA slot of an
    /// A600 or A1200. The guest can write to it if `writable`, in memory only;
    /// a save holds the card and what was written.
    ///
    /// # Errors
    ///
    /// Returns [`emu198x_shell::MachineError::InvalidMedia`] for a size no card
    /// has, and for a model without the slot.
    pub fn insert_memory_card(
        &mut self,
        image: Vec<u8>,
        writable: bool,
    ) -> Result<(), emu198x_shell::MachineError> {
        let invalid = |reason: String| emu198x_shell::MachineError::InvalidMedia {
            slot: PCMCIA_SLOT.into(),
            reason,
        };
        let card = RamCard::new(image, writable).map_err(|err| invalid(err.to_string()))?;
        match self {
            Self::A600Pal(runtime) => runtime.machine_mut().insert_ram_card(card).map(drop),
            Self::A600Ntsc(runtime) => runtime.machine_mut().insert_ram_card(card).map(drop),
            Self::AgaPal(runtime) => {
                runtime.machine_mut().insert_ram_card(card);
                Ok(())
            }
            Self::AgaNtsc(runtime) => {
                runtime.machine_mut().insert_ram_card(card);
                Ok(())
            }
            _ => Err(card),
        }
        .map_err(|_| invalid("only an A600 or A1200 has a PCMCIA slot".into()))
    }

    /// Put a CompactFlash card holding `image`, a raw copy of its sectors, in the
    /// PCMCIA slot of an A600 or A1200. The guest can write to it if `writable`,
    /// in memory only; a save holds the whole card.
    ///
    /// # Errors
    ///
    /// Returns [`emu198x_shell::MachineError::InvalidMedia`] for an image that
    /// is empty, over 4 GiB or not a whole number of 512-byte sectors, and for a
    /// model without the slot.
    pub fn insert_compact_flash(
        &mut self,
        image: Vec<u8>,
        writable: bool,
    ) -> Result<(), emu198x_shell::MachineError> {
        let insert = |card| match self {
            Self::A600Pal(runtime) => {
                AmigaMachine::insert_compact_flash(runtime.machine_mut(), card)
            }
            Self::A600Ntsc(runtime) => {
                AmigaMachine::insert_compact_flash(runtime.machine_mut(), card)
            }
            Self::AgaPal(runtime) => {
                AmigaMachine::insert_compact_flash(runtime.machine_mut(), card)
            }
            Self::AgaNtsc(runtime) => {
                AmigaMachine::insert_compact_flash(runtime.machine_mut(), card)
            }
            _ => Err("only an A600 or A1200 has a PCMCIA slot".into()),
        };
        hard_disk::compact_flash(image, writable)
            .and_then(insert)
            .map_err(|reason| emu198x_shell::MachineError::InvalidMedia {
                slot: PCMCIA_SLOT.into(),
                reason,
            })
    }

    /// This runtime's save in the version-68 layout; see
    /// [`AmigaRuntime::snapshot_in_v68_layout`].
    #[doc(hidden)]
    pub fn snapshot_in_v68_layout(&self) -> Result<Vec<u8>, emu198x_shell::MachineError> {
        match self {
            Self::A1000Pal(rt) => rt.snapshot_in_v68_layout(),
            Self::A1000Ntsc(rt) => rt.snapshot_in_v68_layout(),
            Self::A500Rev5Pal(rt) => rt.snapshot_in_v68_layout(),
            Self::A500Rev5Ntsc(rt) => rt.snapshot_in_v68_layout(),
            Self::A500Rev6APal(rt) => rt.snapshot_in_v68_layout(),
            Self::A500Rev6ANtsc(rt) => rt.snapshot_in_v68_layout(),
            Self::A2000CrRev6Pal(rt) => rt.snapshot_in_v68_layout(),
            Self::A2000CrRev6Ntsc(rt) => rt.snapshot_in_v68_layout(),
            Self::A500PlusPal(rt) => rt.snapshot_in_v68_layout(),
            Self::A500PlusNtsc(rt) => rt.snapshot_in_v68_layout(),
            Self::A600Pal(rt) => rt.snapshot_in_v68_layout(),
            Self::A600Ntsc(rt) => rt.snapshot_in_v68_layout(),
            Self::AgaPal(rt) => rt.snapshot_in_v68_layout(),
            Self::AgaNtsc(rt) => rt.snapshot_in_v68_layout(),
        }
    }

    /// This runtime's save in the layout before version 81; see
    /// [`AmigaRuntime::snapshot_in_v78_layout`].
    #[doc(hidden)]
    pub fn snapshot_in_v78_layout(&self) -> Result<Vec<u8>, emu198x_shell::MachineError> {
        match self {
            Self::A1000Pal(rt) => rt.snapshot_in_v78_layout(),
            Self::A1000Ntsc(rt) => rt.snapshot_in_v78_layout(),
            Self::A500Rev5Pal(rt) => rt.snapshot_in_v78_layout(),
            Self::A500Rev5Ntsc(rt) => rt.snapshot_in_v78_layout(),
            Self::A500Rev6APal(rt) => rt.snapshot_in_v78_layout(),
            Self::A500Rev6ANtsc(rt) => rt.snapshot_in_v78_layout(),
            Self::A2000CrRev6Pal(rt) => rt.snapshot_in_v78_layout(),
            Self::A2000CrRev6Ntsc(rt) => rt.snapshot_in_v78_layout(),
            Self::A500PlusPal(rt) => rt.snapshot_in_v78_layout(),
            Self::A500PlusNtsc(rt) => rt.snapshot_in_v78_layout(),
            Self::A600Pal(rt) => rt.snapshot_in_v78_layout(),
            Self::A600Ntsc(rt) => rt.snapshot_in_v78_layout(),
            Self::AgaPal(rt) => rt.snapshot_in_v78_layout(),
            Self::AgaNtsc(rt) => rt.snapshot_in_v78_layout(),
        }
    }

    /// Construct using the model's preset RAM layout. Picks the OCS, ECS or
    /// AGA runtime tier from the model.
    ///
    /// # Errors
    /// Returns the underlying `MachineError` from the dispatched
    /// runtime constructor.
    pub fn new(model: Model, firmware_rom: Vec<u8>) -> Result<Self, emu198x_shell::MachineError> {
        Self::with_config(model.config(), firmware_rom)
    }

    /// Construct the selected fixed owner with explicit RAM and add-ons.
    pub fn with_config(
        config: AmigaConfig,
        firmware_rom: Vec<u8>,
    ) -> Result<Self, emu198x_shell::MachineError> {
        let model = config.model();
        if model.is_aga() {
            if model.is_ntsc() {
                AmigaA1200NtscRuntime::with_config(config, firmware_rom).map(Self::AgaNtsc)
            } else {
                AmigaA1200PalRuntime::with_config(config, firmware_rom).map(Self::AgaPal)
            }
        } else if model.is_ecs() {
            match model {
                Model::A500PlusEcsPal => AmigaA500PlusPalRuntime::with_config(config, firmware_rom)
                    .map(Self::A500PlusPal),
                Model::A500PlusEcsNtsc => {
                    AmigaA500PlusNtscRuntime::with_config(config, firmware_rom)
                        .map(Self::A500PlusNtsc)
                }
                Model::A600EcsPal => {
                    AmigaA600PalRuntime::with_config(config, firmware_rom).map(Self::A600Pal)
                }
                Model::A600EcsNtsc => {
                    AmigaA600NtscRuntime::with_config(config, firmware_rom).map(Self::A600Ntsc)
                }
                _ => unreachable!("ECS model branch"),
            }
        } else {
            match model {
                Model::A1000OcsPal => {
                    AmigaA1000PalRuntime::with_config(config, firmware_rom).map(Self::A1000Pal)
                }
                Model::A1000OcsNtsc => {
                    AmigaA1000NtscRuntime::with_config(config, firmware_rom).map(Self::A1000Ntsc)
                }
                Model::A500OcsPal | Model::A500OcsPalA501 | Model::A500OcsPalGvpA530 => {
                    AmigaA500Rev5PalRuntime::with_config(config, firmware_rom)
                        .map(Self::A500Rev5Pal)
                }
                Model::A500OcsNtsc | Model::A500OcsNtscA501 | Model::A500OcsNtscGvpA530 => {
                    AmigaA500Rev5NtscRuntime::with_config(config, firmware_rom)
                        .map(Self::A500Rev5Ntsc)
                }
                Model::A500OcsPalMaxed => {
                    AmigaA500Rev6APalRuntime::with_config(config, firmware_rom)
                        .map(Self::A500Rev6APal)
                }
                Model::A500OcsNtscMaxed => {
                    AmigaA500Rev6ANtscRuntime::with_config(config, firmware_rom)
                        .map(Self::A500Rev6ANtsc)
                }
                Model::A2000OcsPal => AmigaA2000CrRev6PalRuntime::with_config(config, firmware_rom)
                    .map(Self::A2000CrRev6Pal),
                Model::A2000OcsNtsc => {
                    AmigaA2000CrRev6NtscRuntime::with_config(config, firmware_rom)
                        .map(Self::A2000CrRev6Ntsc)
                }
                _ => unreachable!("OCS-shaped branch"),
            }
        }
    }

    /// Construct the selected fixed owner from a profile firmware set, with
    /// explicit RAM and add-ons.
    ///
    /// # Errors
    ///
    /// Returns an error if the firmware is missing or invalid, or the
    /// configuration is not one the model's hardware allows.
    pub fn from_firmware_with_config(
        config: AmigaConfig,
        firmware: &emu198x_shell::FirmwareSet<'_>,
    ) -> Result<Self, emu198x_shell::MachineError> {
        let model = config.model();
        firmware.validate_for_profile(&crate::profile_for(model))?;
        let firmware_id = crate::runtime::firmware_id_for_model(model);
        let image = firmware.bytes(firmware_id).ok_or_else(|| {
            emu198x_shell::MachineError::MissingFirmware {
                id: firmware_id.to_owned(),
            }
        })?;
        Self::with_config(config, image.to_vec())
    }

    /// Construct with a zero-filled placeholder firmware. Useful for
    /// tests and verifier dry-runs.
    #[must_use]
    pub fn blank(model: Model) -> Self {
        if model.is_aga() {
            if model.is_ntsc() {
                Self::AgaNtsc(AmigaA1200NtscRuntime::blank())
            } else {
                Self::AgaPal(AmigaA1200PalRuntime::blank())
            }
        } else if model.is_ecs() {
            match model {
                Model::A500PlusEcsPal => Self::A500PlusPal(AmigaA500PlusPalRuntime::blank()),
                Model::A500PlusEcsNtsc => Self::A500PlusNtsc(AmigaA500PlusNtscRuntime::blank()),
                Model::A600EcsPal => Self::A600Pal(AmigaA600PalRuntime::blank()),
                Model::A600EcsNtsc => Self::A600Ntsc(AmigaA600NtscRuntime::blank()),
                _ => unreachable!("ECS model branch"),
            }
        } else {
            match model {
                Model::A1000OcsPal => Self::A1000Pal(
                    AmigaA1000PalRuntime::blank_with_config(model.config())
                        .expect("matching fixed profile"),
                ),
                Model::A1000OcsNtsc => Self::A1000Ntsc(
                    AmigaA1000NtscRuntime::blank_with_config(model.config())
                        .expect("matching fixed profile"),
                ),
                Model::A500OcsPal | Model::A500OcsPalA501 | Model::A500OcsPalGvpA530 => {
                    Self::A500Rev5Pal(
                        AmigaA500Rev5PalRuntime::blank_with_config(model.config())
                            .expect("matching fixed profile"),
                    )
                }
                Model::A500OcsNtsc | Model::A500OcsNtscA501 | Model::A500OcsNtscGvpA530 => {
                    Self::A500Rev5Ntsc(
                        AmigaA500Rev5NtscRuntime::blank_with_config(model.config())
                            .expect("matching fixed profile"),
                    )
                }
                Model::A500OcsPalMaxed => Self::A500Rev6APal(
                    AmigaA500Rev6APalRuntime::blank_with_config(model.config())
                        .expect("matching fixed profile"),
                ),
                Model::A500OcsNtscMaxed => Self::A500Rev6ANtsc(
                    AmigaA500Rev6ANtscRuntime::blank_with_config(model.config())
                        .expect("matching fixed profile"),
                ),
                Model::A2000OcsPal => Self::A2000CrRev6Pal(
                    AmigaA2000CrRev6PalRuntime::blank_with_config(model.config())
                        .expect("matching fixed profile"),
                ),
                Model::A2000OcsNtsc => Self::A2000CrRev6Ntsc(
                    AmigaA2000CrRev6NtscRuntime::blank_with_config(model.config())
                        .expect("matching fixed profile"),
                ),
                _ => unreachable!("OCS-shaped branch"),
            }
        }
    }

    /// Active model — same on each inner case.
    #[must_use]
    pub fn model(&self) -> Model {
        match self {
            Self::A1000Pal(rt) => rt.model(),
            Self::A1000Ntsc(rt) => rt.model(),
            Self::A500Rev5Pal(rt) => rt.model(),
            Self::A500Rev5Ntsc(rt) => rt.model(),
            Self::A500Rev6APal(rt) => rt.model(),
            Self::A500Rev6ANtsc(rt) => rt.model(),
            Self::A2000CrRev6Pal(rt) => rt.model(),
            Self::A2000CrRev6Ntsc(rt) => rt.model(),
            Self::A500PlusPal(rt) => rt.model(),
            Self::A500PlusNtsc(rt) => rt.model(),
            Self::A600Pal(rt) => rt.model(),
            Self::A600Ntsc(rt) => rt.model(),
            Self::AgaPal(rt) => rt.model(),
            Self::AgaNtsc(rt) => rt.model(),
        }
    }

    /// Read-back: was this runtime constructed against the ECS chip
    /// stack? Equivalent to `self.model().is_ecs()` but reads the
    /// dispatched-case directly.
    #[must_use]
    pub fn is_ecs(&self) -> bool {
        matches!(
            self,
            Self::A500PlusPal(_) | Self::A500PlusNtsc(_) | Self::A600Pal(_) | Self::A600Ntsc(_)
        )
    }

    /// Read-back: was this runtime constructed against the AGA chip
    /// stack? Equivalent to `self.model().is_aga()` but reads the
    /// dispatched-case directly.
    #[must_use]
    pub fn is_aga(&self) -> bool {
        matches!(self, Self::AgaPal(_) | Self::AgaNtsc(_))
    }

    /// Fit empty drives so the machine has `count` drives, DF0 included;
    /// see [`AmigaRuntime::fit_floppy_drives`].
    ///
    /// # Errors
    ///
    /// Returns an error when `count` is outside 1 to 4.
    pub fn fit_floppy_drives(&mut self, count: usize) -> Result<(), emu198x_shell::MachineError> {
        match self {
            Self::A1000Pal(rt) => rt.fit_floppy_drives(count),
            Self::A1000Ntsc(rt) => rt.fit_floppy_drives(count),
            Self::A500Rev5Pal(rt) => rt.fit_floppy_drives(count),
            Self::A500Rev5Ntsc(rt) => rt.fit_floppy_drives(count),
            Self::A500Rev6APal(rt) => rt.fit_floppy_drives(count),
            Self::A500Rev6ANtsc(rt) => rt.fit_floppy_drives(count),
            Self::A2000CrRev6Pal(rt) => rt.fit_floppy_drives(count),
            Self::A2000CrRev6Ntsc(rt) => rt.fit_floppy_drives(count),
            Self::A500PlusPal(rt) => rt.fit_floppy_drives(count),
            Self::A500PlusNtsc(rt) => rt.fit_floppy_drives(count),
            Self::A600Pal(rt) => rt.fit_floppy_drives(count),
            Self::A600Ntsc(rt) => rt.fit_floppy_drives(count),
            Self::AgaPal(rt) => rt.fit_floppy_drives(count),
            Self::AgaNtsc(rt) => rt.fit_floppy_drives(count),
        }
    }

    /// Whether a drive is fitted at `unit` (0 = DF0).
    #[must_use]
    pub fn floppy_drive_fitted(&self, unit: usize) -> bool {
        match self {
            Self::A1000Pal(rt) => rt.floppy_drive_fitted(unit),
            Self::A1000Ntsc(rt) => rt.floppy_drive_fitted(unit),
            Self::A500Rev5Pal(rt) => rt.floppy_drive_fitted(unit),
            Self::A500Rev5Ntsc(rt) => rt.floppy_drive_fitted(unit),
            Self::A500Rev6APal(rt) => rt.floppy_drive_fitted(unit),
            Self::A500Rev6ANtsc(rt) => rt.floppy_drive_fitted(unit),
            Self::A2000CrRev6Pal(rt) => rt.floppy_drive_fitted(unit),
            Self::A2000CrRev6Ntsc(rt) => rt.floppy_drive_fitted(unit),
            Self::A500PlusPal(rt) => rt.floppy_drive_fitted(unit),
            Self::A500PlusNtsc(rt) => rt.floppy_drive_fitted(unit),
            Self::A600Pal(rt) => rt.floppy_drive_fitted(unit),
            Self::A600Ntsc(rt) => rt.floppy_drive_fitted(unit),
            Self::AgaPal(rt) => rt.floppy_drive_fitted(unit),
            Self::AgaNtsc(rt) => rt.floppy_drive_fitted(unit),
        }
    }

    /// Whether the runtime mixes mechanical floppy drive sounds.
    #[must_use]
    pub fn drive_sounds_enabled(&self) -> bool {
        match self {
            Self::A1000Pal(rt) => rt.drive_sounds_enabled(),
            Self::A1000Ntsc(rt) => rt.drive_sounds_enabled(),
            Self::A500Rev5Pal(rt) => rt.drive_sounds_enabled(),
            Self::A500Rev5Ntsc(rt) => rt.drive_sounds_enabled(),
            Self::A500Rev6APal(rt) => rt.drive_sounds_enabled(),
            Self::A500Rev6ANtsc(rt) => rt.drive_sounds_enabled(),
            Self::A2000CrRev6Pal(rt) => rt.drive_sounds_enabled(),
            Self::A2000CrRev6Ntsc(rt) => rt.drive_sounds_enabled(),
            Self::A500PlusPal(rt) => rt.drive_sounds_enabled(),
            Self::A500PlusNtsc(rt) => rt.drive_sounds_enabled(),
            Self::A600Pal(rt) => rt.drive_sounds_enabled(),
            Self::A600Ntsc(rt) => rt.drive_sounds_enabled(),
            Self::AgaPal(rt) => rt.drive_sounds_enabled(),
            Self::AgaNtsc(rt) => rt.drive_sounds_enabled(),
        }
    }

    /// Enable or disable mechanical floppy drive sounds for this session.
    pub fn set_drive_sounds(&mut self, enabled: bool) {
        match self {
            Self::A1000Pal(rt) => rt.set_drive_sounds(enabled),
            Self::A1000Ntsc(rt) => rt.set_drive_sounds(enabled),
            Self::A500Rev5Pal(rt) => rt.set_drive_sounds(enabled),
            Self::A500Rev5Ntsc(rt) => rt.set_drive_sounds(enabled),
            Self::A500Rev6APal(rt) => rt.set_drive_sounds(enabled),
            Self::A500Rev6ANtsc(rt) => rt.set_drive_sounds(enabled),
            Self::A2000CrRev6Pal(rt) => rt.set_drive_sounds(enabled),
            Self::A2000CrRev6Ntsc(rt) => rt.set_drive_sounds(enabled),
            Self::A500PlusPal(rt) => rt.set_drive_sounds(enabled),
            Self::A500PlusNtsc(rt) => rt.set_drive_sounds(enabled),
            Self::A600Pal(rt) => rt.set_drive_sounds(enabled),
            Self::A600Ntsc(rt) => rt.set_drive_sounds(enabled),
            Self::AgaPal(rt) => rt.set_drive_sounds(enabled),
            Self::AgaNtsc(rt) => rt.set_drive_sounds(enabled),
        }
    }

    /// Whether the four-player joystick adapter is in the parallel port.
    #[must_use]
    pub fn parallel_joysticks_fitted(&self) -> bool {
        match self {
            Self::A1000Pal(rt) => rt.parallel_joysticks_fitted(),
            Self::A1000Ntsc(rt) => rt.parallel_joysticks_fitted(),
            Self::A500Rev5Pal(rt) => rt.parallel_joysticks_fitted(),
            Self::A500Rev5Ntsc(rt) => rt.parallel_joysticks_fitted(),
            Self::A500Rev6APal(rt) => rt.parallel_joysticks_fitted(),
            Self::A500Rev6ANtsc(rt) => rt.parallel_joysticks_fitted(),
            Self::A2000CrRev6Pal(rt) => rt.parallel_joysticks_fitted(),
            Self::A2000CrRev6Ntsc(rt) => rt.parallel_joysticks_fitted(),
            Self::A500PlusPal(rt) => rt.parallel_joysticks_fitted(),
            Self::A500PlusNtsc(rt) => rt.parallel_joysticks_fitted(),
            Self::A600Pal(rt) => rt.parallel_joysticks_fitted(),
            Self::A600Ntsc(rt) => rt.parallel_joysticks_fitted(),
            Self::AgaPal(rt) => rt.parallel_joysticks_fitted(),
            Self::AgaNtsc(rt) => rt.parallel_joysticks_fitted(),
        }
    }

    /// Whether both controller ports are empty.
    #[must_use]
    pub fn controller_ports_empty(&self) -> bool {
        match self {
            Self::A1000Pal(rt) => rt.controller_ports_empty(),
            Self::A1000Ntsc(rt) => rt.controller_ports_empty(),
            Self::A500Rev5Pal(rt) => rt.controller_ports_empty(),
            Self::A500Rev5Ntsc(rt) => rt.controller_ports_empty(),
            Self::A500Rev6APal(rt) => rt.controller_ports_empty(),
            Self::A500Rev6ANtsc(rt) => rt.controller_ports_empty(),
            Self::A2000CrRev6Pal(rt) => rt.controller_ports_empty(),
            Self::A2000CrRev6Ntsc(rt) => rt.controller_ports_empty(),
            Self::A500PlusPal(rt) => rt.controller_ports_empty(),
            Self::A500PlusNtsc(rt) => rt.controller_ports_empty(),
            Self::A600Pal(rt) => rt.controller_ports_empty(),
            Self::A600Ntsc(rt) => rt.controller_ports_empty(),
            Self::AgaPal(rt) => rt.controller_ports_empty(),
            Self::AgaNtsc(rt) => rt.controller_ports_empty(),
        }
    }

    /// Fit or remove the four-player joystick adapter in the parallel port. Input
    /// ports 3 and 4 reach its joysticks. A saved state restores the adapter it
    /// was taken with.
    pub fn set_parallel_joysticks(&mut self, fitted: bool) {
        match self {
            Self::A1000Pal(rt) => rt.set_parallel_joysticks(fitted),
            Self::A1000Ntsc(rt) => rt.set_parallel_joysticks(fitted),
            Self::A500Rev5Pal(rt) => rt.set_parallel_joysticks(fitted),
            Self::A500Rev5Ntsc(rt) => rt.set_parallel_joysticks(fitted),
            Self::A500Rev6APal(rt) => rt.set_parallel_joysticks(fitted),
            Self::A500Rev6ANtsc(rt) => rt.set_parallel_joysticks(fitted),
            Self::A2000CrRev6Pal(rt) => rt.set_parallel_joysticks(fitted),
            Self::A2000CrRev6Ntsc(rt) => rt.set_parallel_joysticks(fitted),
            Self::A500PlusPal(rt) => rt.set_parallel_joysticks(fitted),
            Self::A500PlusNtsc(rt) => rt.set_parallel_joysticks(fitted),
            Self::A600Pal(rt) => rt.set_parallel_joysticks(fitted),
            Self::A600Ntsc(rt) => rt.set_parallel_joysticks(fitted),
            Self::AgaPal(rt) => rt.set_parallel_joysticks(fitted),
            Self::AgaNtsc(rt) => rt.set_parallel_joysticks(fitted),
        }
    }

    /// Plug a printer into the parallel port, in place of anything else there,
    /// with somewhere for its bytes to go. It stays through a reset and a
    /// restored state.
    pub fn connect_printer(&mut self, output: PrinterOutput) {
        match self {
            Self::A1000Pal(rt) => rt.connect_printer(output),
            Self::A1000Ntsc(rt) => rt.connect_printer(output),
            Self::A500Rev5Pal(rt) => rt.connect_printer(output),
            Self::A500Rev5Ntsc(rt) => rt.connect_printer(output),
            Self::A500Rev6APal(rt) => rt.connect_printer(output),
            Self::A500Rev6ANtsc(rt) => rt.connect_printer(output),
            Self::A2000CrRev6Pal(rt) => rt.connect_printer(output),
            Self::A2000CrRev6Ntsc(rt) => rt.connect_printer(output),
            Self::A500PlusPal(rt) => rt.connect_printer(output),
            Self::A500PlusNtsc(rt) => rt.connect_printer(output),
            Self::A600Pal(rt) => rt.connect_printer(output),
            Self::A600Ntsc(rt) => rt.connect_printer(output),
            Self::AgaPal(rt) => rt.connect_printer(output),
            Self::AgaNtsc(rt) => rt.connect_printer(output),
        }
    }

    /// Unplug the printer and return its output, to plug into another machine.
    pub fn disconnect_printer(&mut self) -> Option<PrinterOutput> {
        match self {
            Self::A1000Pal(rt) => rt.disconnect_printer(),
            Self::A1000Ntsc(rt) => rt.disconnect_printer(),
            Self::A500Rev5Pal(rt) => rt.disconnect_printer(),
            Self::A500Rev5Ntsc(rt) => rt.disconnect_printer(),
            Self::A500Rev6APal(rt) => rt.disconnect_printer(),
            Self::A500Rev6ANtsc(rt) => rt.disconnect_printer(),
            Self::A2000CrRev6Pal(rt) => rt.disconnect_printer(),
            Self::A2000CrRev6Ntsc(rt) => rt.disconnect_printer(),
            Self::A500PlusPal(rt) => rt.disconnect_printer(),
            Self::A500PlusNtsc(rt) => rt.disconnect_printer(),
            Self::A600Pal(rt) => rt.disconnect_printer(),
            Self::A600Ntsc(rt) => rt.disconnect_printer(),
            Self::AgaPal(rt) => rt.disconnect_printer(),
            Self::AgaNtsc(rt) => rt.disconnect_printer(),
        }
    }

    /// Why the printer went off line, when its output could not be written.
    #[must_use]
    pub fn printer_error(&self) -> Option<&str> {
        match self {
            Self::A1000Pal(rt) => rt.printer_error(),
            Self::A1000Ntsc(rt) => rt.printer_error(),
            Self::A500Rev5Pal(rt) => rt.printer_error(),
            Self::A500Rev5Ntsc(rt) => rt.printer_error(),
            Self::A500Rev6APal(rt) => rt.printer_error(),
            Self::A500Rev6ANtsc(rt) => rt.printer_error(),
            Self::A2000CrRev6Pal(rt) => rt.printer_error(),
            Self::A2000CrRev6Ntsc(rt) => rt.printer_error(),
            Self::A500PlusPal(rt) => rt.printer_error(),
            Self::A500PlusNtsc(rt) => rt.printer_error(),
            Self::A600Pal(rt) => rt.printer_error(),
            Self::A600Ntsc(rt) => rt.printer_error(),
            Self::AgaPal(rt) => rt.printer_error(),
            Self::AgaNtsc(rt) => rt.printer_error(),
        }
    }

    /// Unplug whatever is in both controller ports, or plug it back in. A saved
    /// state restores the ports as they were.
    pub fn set_controller_ports_empty(&mut self, empty: bool) {
        match self {
            Self::A1000Pal(rt) => rt.set_controller_ports_empty(empty),
            Self::A1000Ntsc(rt) => rt.set_controller_ports_empty(empty),
            Self::A500Rev5Pal(rt) => rt.set_controller_ports_empty(empty),
            Self::A500Rev5Ntsc(rt) => rt.set_controller_ports_empty(empty),
            Self::A500Rev6APal(rt) => rt.set_controller_ports_empty(empty),
            Self::A500Rev6ANtsc(rt) => rt.set_controller_ports_empty(empty),
            Self::A2000CrRev6Pal(rt) => rt.set_controller_ports_empty(empty),
            Self::A2000CrRev6Ntsc(rt) => rt.set_controller_ports_empty(empty),
            Self::A500PlusPal(rt) => rt.set_controller_ports_empty(empty),
            Self::A500PlusNtsc(rt) => rt.set_controller_ports_empty(empty),
            Self::A600Pal(rt) => rt.set_controller_ports_empty(empty),
            Self::A600Ntsc(rt) => rt.set_controller_ports_empty(empty),
            Self::AgaPal(rt) => rt.set_controller_ports_empty(empty),
            Self::AgaNtsc(rt) => rt.set_controller_ports_empty(empty),
        }
    }

    /// Advance exactly to the next active-CPU instruction boundary.
    ///
    /// Returns completed Amiga system ticks. A higher-clocked processor can
    /// reach a boundary part-way through a tick, in which case zero complete
    /// ticks may be reported while the remaining CPU edges are retained. If
    /// `tick_limit` is reached first, returns the complete ticks consumed
    /// without implying that a boundary was crossed; compare
    /// [`AmigaLiveAccess::cpu_instruction_starts`] before and after when the
    /// distinction matters.
    pub(crate) fn step_cpu_instruction(&mut self, tick_limit: u64) -> u64 {
        let completed_ticks = self.step_cpu_instruction_no_resync(tick_limit);
        self.resync_debug_output();
        completed_ticks
    }

    pub(crate) fn resync_debug_output(&mut self) {
        match self {
            Self::A1000Pal(runtime) => runtime.refresh_rgba_framebuffer(),
            Self::A1000Ntsc(runtime) => runtime.refresh_rgba_framebuffer(),
            Self::A500Rev5Pal(runtime) => runtime.refresh_rgba_framebuffer(),
            Self::A500Rev5Ntsc(runtime) => runtime.refresh_rgba_framebuffer(),
            Self::A500Rev6APal(runtime) => runtime.refresh_rgba_framebuffer(),
            Self::A500Rev6ANtsc(runtime) => runtime.refresh_rgba_framebuffer(),
            Self::A2000CrRev6Pal(runtime) => runtime.refresh_rgba_framebuffer(),
            Self::A2000CrRev6Ntsc(runtime) => runtime.refresh_rgba_framebuffer(),
            Self::A500PlusPal(runtime) => runtime.refresh_rgba_framebuffer(),
            Self::A500PlusNtsc(runtime) => runtime.refresh_rgba_framebuffer(),
            Self::A600Pal(runtime) => runtime.refresh_rgba_framebuffer(),
            Self::A600Ntsc(runtime) => runtime.refresh_rgba_framebuffer(),
            Self::AgaPal(runtime) => runtime.refresh_rgba_framebuffer(),
            Self::AgaNtsc(runtime) => runtime.refresh_rgba_framebuffer(),
        }
    }

    /// Advance the CPU while leaving derived display output for the caller.
    pub(crate) fn step_cpu_instruction_no_resync(&mut self, tick_limit: u64) -> u64 {
        let start_tick = AmigaLiveAccess::tick_count(self);
        let start_instruction = AmigaLiveAccess::cpu_instruction_starts(self);
        let mut completed_ticks = 0;

        while AmigaLiveAccess::cpu_instruction_starts(self) == start_instruction
            && completed_ticks < tick_limit
        {
            let crossed_boundary = match self {
                Self::A1000Pal(runtime) => runtime.advance_to_cpu_boundary_traced(),
                Self::A1000Ntsc(runtime) => runtime.advance_to_cpu_boundary_traced(),
                Self::A500Rev5Pal(runtime) => runtime.advance_to_cpu_boundary_traced(),
                Self::A500Rev5Ntsc(runtime) => runtime.advance_to_cpu_boundary_traced(),
                Self::A500Rev6APal(runtime) => runtime.advance_to_cpu_boundary_traced(),
                Self::A500Rev6ANtsc(runtime) => runtime.advance_to_cpu_boundary_traced(),
                Self::A2000CrRev6Pal(runtime) => runtime.advance_to_cpu_boundary_traced(),
                Self::A2000CrRev6Ntsc(runtime) => runtime.advance_to_cpu_boundary_traced(),
                Self::A500PlusPal(runtime) => runtime.advance_to_cpu_boundary_traced(),
                Self::A500PlusNtsc(runtime) => runtime.advance_to_cpu_boundary_traced(),
                Self::A600Pal(runtime) => runtime.advance_to_cpu_boundary_traced(),
                Self::A600Ntsc(runtime) => runtime.advance_to_cpu_boundary_traced(),
                Self::AgaPal(runtime) => runtime.advance_to_cpu_boundary_traced(),
                Self::AgaNtsc(runtime) => runtime.advance_to_cpu_boundary_traced(),
            };
            completed_ticks = AmigaLiveAccess::tick_count(self).wrapping_sub(start_tick);
            if crossed_boundary {
                break;
            }
        }

        completed_ticks
    }
}

impl emu198x_shell::FamilyRuntime for AmigaRuntimeKind {
    type Model = Model;

    /// Construct the dispatched variant from the profile's firmware set,
    /// picking OCS / ECS / AGA by `Model`. This is the shell-level
    /// constructor `HeadlessSession::swap_machine` drives, so a future
    /// Amiga `set_machine` tool gets variant swapping for free (#456).
    ///
    /// # Errors
    /// Returns the underlying `MachineError` from the dispatched runtime
    /// constructor.
    fn from_firmware(
        model: Self::Model,
        firmware: &emu198x_shell::FirmwareSet<'_>,
    ) -> Result<Self, emu198x_shell::MachineError> {
        if model.is_aga() {
            if model.is_ntsc() {
                AmigaA1200NtscRuntime::from_firmware(model, firmware).map(Self::AgaNtsc)
            } else {
                AmigaA1200PalRuntime::from_firmware(model, firmware).map(Self::AgaPal)
            }
        } else if model.is_ecs() {
            match model {
                Model::A500PlusEcsPal => {
                    AmigaA500PlusPalRuntime::from_firmware(model, firmware).map(Self::A500PlusPal)
                }
                Model::A500PlusEcsNtsc => {
                    AmigaA500PlusNtscRuntime::from_firmware(model, firmware).map(Self::A500PlusNtsc)
                }
                Model::A600EcsPal => {
                    AmigaA600PalRuntime::from_firmware(model, firmware).map(Self::A600Pal)
                }
                Model::A600EcsNtsc => {
                    AmigaA600NtscRuntime::from_firmware(model, firmware).map(Self::A600Ntsc)
                }
                _ => unreachable!("ECS model branch"),
            }
        } else {
            match model {
                Model::A1000OcsPal => {
                    AmigaA1000PalRuntime::from_firmware(model, firmware).map(Self::A1000Pal)
                }
                Model::A1000OcsNtsc => {
                    AmigaA1000NtscRuntime::from_firmware(model, firmware).map(Self::A1000Ntsc)
                }
                Model::A500OcsPal | Model::A500OcsPalA501 | Model::A500OcsPalGvpA530 => {
                    AmigaA500Rev5PalRuntime::from_firmware(model, firmware).map(Self::A500Rev5Pal)
                }
                Model::A500OcsNtsc | Model::A500OcsNtscA501 | Model::A500OcsNtscGvpA530 => {
                    AmigaA500Rev5NtscRuntime::from_firmware(model, firmware).map(Self::A500Rev5Ntsc)
                }
                Model::A500OcsPalMaxed => {
                    AmigaA500Rev6APalRuntime::from_firmware(model, firmware).map(Self::A500Rev6APal)
                }
                Model::A500OcsNtscMaxed => {
                    AmigaA500Rev6ANtscRuntime::from_firmware(model, firmware)
                        .map(Self::A500Rev6ANtsc)
                }
                Model::A2000OcsPal => AmigaA2000CrRev6PalRuntime::from_firmware(model, firmware)
                    .map(Self::A2000CrRev6Pal),
                Model::A2000OcsNtsc => AmigaA2000CrRev6NtscRuntime::from_firmware(model, firmware)
                    .map(Self::A2000CrRev6Ntsc),
                _ => unreachable!("OCS-shaped branch"),
            }
        }
    }

    /// Native frame length in machine ticks, read from the active
    /// variant's chipset (`AmigaMachine::frame_ticks`) so a swap re-paces
    /// the session to the new variant's video timing rather than assuming
    /// the PAL-OCS constant.
    fn native_frame_ticks(&self) -> u64 {
        match self {
            Self::A1000Pal(rt) => rt.machine().frame_ticks(),
            Self::A1000Ntsc(rt) => rt.machine().frame_ticks(),
            Self::A500Rev5Pal(rt) => rt.machine().frame_ticks(),
            Self::A500Rev5Ntsc(rt) => rt.machine().frame_ticks(),
            Self::A500Rev6APal(rt) => rt.machine().frame_ticks(),
            Self::A500Rev6ANtsc(rt) => rt.machine().frame_ticks(),
            Self::A2000CrRev6Pal(rt) => rt.machine().frame_ticks(),
            Self::A2000CrRev6Ntsc(rt) => rt.machine().frame_ticks(),
            Self::A500PlusPal(rt) => rt.machine().frame_ticks(),
            Self::A500PlusNtsc(rt) => rt.machine().frame_ticks(),
            Self::A600Pal(rt) => rt.machine().frame_ticks(),
            Self::A600Ntsc(rt) => rt.machine().frame_ticks(),
            Self::AgaPal(rt) => rt.machine().frame_ticks(),
            Self::AgaNtsc(rt) => rt.machine().frame_ticks(),
        }
    }

    fn variant_ids() -> &'static [&'static str] {
        &Model::VARIANT_IDS
    }

    fn model_from_id(id: &str) -> Option<Model> {
        Model::from_variant_id(id)
    }

    fn variant_id(model: Model) -> &'static str {
        model.variant_id()
    }

    fn profile_for(model: Model) -> emu198x_shell::MachineProfile {
        crate::profiles::profile_for(model)
    }

    fn rom_convention() -> emu198x_shell::RomConvention {
        emu198x_shell::RomConvention {
            env_var: Some("EMU198X_AMIGA_ROM_DIR"),
            dirs: &["commodore-amiga", "amiga"],
        }
    }

    fn firmware_sources(model: Model) -> Vec<emu198x_shell::FirmwareSource> {
        model.firmware_sources()
    }

    fn known_firmware(model: Model) -> &'static [emu198x_shell::KnownFirmware] {
        crate::known_firmware::known_firmware(model)
    }

    fn interleaved_firmware(model: Model) -> &'static [emu198x_shell::InterleavedFirmware] {
        crate::known_firmware::interleaved_firmware(model)
    }
}

impl emu198x_shell::MachineCore for AmigaRuntimeKind {
    fn profile(&self) -> &emu198x_shell::MachineProfile {
        match self {
            Self::A1000Pal(rt) => rt.profile(),
            Self::A1000Ntsc(rt) => rt.profile(),
            Self::A500Rev5Pal(rt) => rt.profile(),
            Self::A500Rev5Ntsc(rt) => rt.profile(),
            Self::A500Rev6APal(rt) => rt.profile(),
            Self::A500Rev6ANtsc(rt) => rt.profile(),
            Self::A2000CrRev6Pal(rt) => rt.profile(),
            Self::A2000CrRev6Ntsc(rt) => rt.profile(),
            Self::A500PlusPal(rt) => rt.profile(),
            Self::A500PlusNtsc(rt) => rt.profile(),
            Self::A600Pal(rt) => rt.profile(),
            Self::A600Ntsc(rt) => rt.profile(),
            Self::AgaPal(rt) => rt.profile(),
            Self::AgaNtsc(rt) => rt.profile(),
        }
    }

    fn set_machine<Q: emu198x_shell::SessionQueryProvider<Self>>(
        session: &mut emu198x_shell::HeadlessSession<Self, Q>,
        machine: &str,
    ) -> Result<emu198x_shell::VariantSwitched, emu198x_shell::LoaderError> {
        let drive_sounds = session.machine().drive_sounds_enabled();
        let four_joysticks = session.machine().parallel_joysticks_fitted();
        let ports_empty = session.machine().controller_ports_empty();
        let printer = session.machine_mut().disconnect_printer();
        let switched = emu198x_shell::swap_variant(session, machine);
        if let Some(printer) = printer {
            session.machine_mut().connect_printer(printer);
        }
        let switched = switched?;
        session.machine_mut().set_drive_sounds(drive_sounds);
        session.machine_mut().set_parallel_joysticks(four_joysticks);
        session
            .machine_mut()
            .set_controller_ports_empty(ports_empty);
        Ok(switched)
    }

    fn time(&self) -> emu198x_shell::MachineTime {
        match self {
            Self::A1000Pal(rt) => rt.time(),
            Self::A1000Ntsc(rt) => rt.time(),
            Self::A500Rev5Pal(rt) => rt.time(),
            Self::A500Rev5Ntsc(rt) => rt.time(),
            Self::A500Rev6APal(rt) => rt.time(),
            Self::A500Rev6ANtsc(rt) => rt.time(),
            Self::A2000CrRev6Pal(rt) => rt.time(),
            Self::A2000CrRev6Ntsc(rt) => rt.time(),
            Self::A500PlusPal(rt) => rt.time(),
            Self::A500PlusNtsc(rt) => rt.time(),
            Self::A600Pal(rt) => rt.time(),
            Self::A600Ntsc(rt) => rt.time(),
            Self::AgaPal(rt) => rt.time(),
            Self::AgaNtsc(rt) => rt.time(),
        }
    }

    fn reset(&mut self, kind: emu198x_shell::ResetKind) {
        match self {
            Self::A1000Pal(rt) => rt.reset(kind),
            Self::A1000Ntsc(rt) => rt.reset(kind),
            Self::A500Rev5Pal(rt) => rt.reset(kind),
            Self::A500Rev5Ntsc(rt) => rt.reset(kind),
            Self::A500Rev6APal(rt) => rt.reset(kind),
            Self::A500Rev6ANtsc(rt) => rt.reset(kind),
            Self::A2000CrRev6Pal(rt) => rt.reset(kind),
            Self::A2000CrRev6Ntsc(rt) => rt.reset(kind),
            Self::A500PlusPal(rt) => rt.reset(kind),
            Self::A500PlusNtsc(rt) => rt.reset(kind),
            Self::A600Pal(rt) => rt.reset(kind),
            Self::A600Ntsc(rt) => rt.reset(kind),
            Self::AgaPal(rt) => rt.reset(kind),
            Self::AgaNtsc(rt) => rt.reset(kind),
        }
    }

    fn load_media(
        &mut self,
        media: &emu198x_shell::MediaSet<'_>,
    ) -> Result<(), emu198x_shell::MachineError> {
        match self {
            Self::A1000Pal(rt) => rt.load_media(media),
            Self::A1000Ntsc(rt) => rt.load_media(media),
            Self::A500Rev5Pal(rt) => rt.load_media(media),
            Self::A500Rev5Ntsc(rt) => rt.load_media(media),
            Self::A500Rev6APal(rt) => rt.load_media(media),
            Self::A500Rev6ANtsc(rt) => rt.load_media(media),
            Self::A2000CrRev6Pal(rt) => rt.load_media(media),
            Self::A2000CrRev6Ntsc(rt) => rt.load_media(media),
            Self::A500PlusPal(rt) => rt.load_media(media),
            Self::A500PlusNtsc(rt) => rt.load_media(media),
            Self::A600Pal(rt) => rt.load_media(media),
            Self::A600Ntsc(rt) => rt.load_media(media),
            Self::AgaPal(rt) => rt.load_media(media),
            Self::AgaNtsc(rt) => rt.load_media(media),
        }
    }

    fn export_media(
        &self,
        slot: &str,
        format: &str,
    ) -> Result<Vec<u8>, emu198x_shell::MachineError> {
        match self {
            Self::A1000Pal(rt) => rt.export_media(slot, format),
            Self::A1000Ntsc(rt) => rt.export_media(slot, format),
            Self::A500Rev5Pal(rt) => rt.export_media(slot, format),
            Self::A500Rev5Ntsc(rt) => rt.export_media(slot, format),
            Self::A500Rev6APal(rt) => rt.export_media(slot, format),
            Self::A500Rev6ANtsc(rt) => rt.export_media(slot, format),
            Self::A2000CrRev6Pal(rt) => rt.export_media(slot, format),
            Self::A2000CrRev6Ntsc(rt) => rt.export_media(slot, format),
            Self::A500PlusPal(rt) => rt.export_media(slot, format),
            Self::A500PlusNtsc(rt) => rt.export_media(slot, format),
            Self::A600Pal(rt) => rt.export_media(slot, format),
            Self::A600Ntsc(rt) => rt.export_media(slot, format),
            Self::AgaPal(rt) => rt.export_media(slot, format),
            Self::AgaNtsc(rt) => rt.export_media(slot, format),
        }
    }

    fn eject_media(&mut self, slot: &str) -> Result<(), emu198x_shell::MachineError> {
        match self {
            Self::A1000Pal(rt) => rt.eject_media(slot),
            Self::A1000Ntsc(rt) => rt.eject_media(slot),
            Self::A500Rev5Pal(rt) => rt.eject_media(slot),
            Self::A500Rev5Ntsc(rt) => rt.eject_media(slot),
            Self::A500Rev6APal(rt) => rt.eject_media(slot),
            Self::A500Rev6ANtsc(rt) => rt.eject_media(slot),
            Self::A2000CrRev6Pal(rt) => rt.eject_media(slot),
            Self::A2000CrRev6Ntsc(rt) => rt.eject_media(slot),
            Self::A500PlusPal(rt) => rt.eject_media(slot),
            Self::A500PlusNtsc(rt) => rt.eject_media(slot),
            Self::A600Pal(rt) => rt.eject_media(slot),
            Self::A600Ntsc(rt) => rt.eject_media(slot),
            Self::AgaPal(rt) => rt.eject_media(slot),
            Self::AgaNtsc(rt) => rt.eject_media(slot),
        }
    }

    fn run_frame(
        &mut self,
        host: &mut emu198x_shell::HostIo<'_>,
    ) -> Result<emu198x_shell::RunResult, emu198x_shell::MachineError> {
        match self {
            Self::A1000Pal(rt) => rt.run_frame(host),
            Self::A1000Ntsc(rt) => rt.run_frame(host),
            Self::A500Rev5Pal(rt) => rt.run_frame(host),
            Self::A500Rev5Ntsc(rt) => rt.run_frame(host),
            Self::A500Rev6APal(rt) => rt.run_frame(host),
            Self::A500Rev6ANtsc(rt) => rt.run_frame(host),
            Self::A2000CrRev6Pal(rt) => rt.run_frame(host),
            Self::A2000CrRev6Ntsc(rt) => rt.run_frame(host),
            Self::A500PlusPal(rt) => rt.run_frame(host),
            Self::A500PlusNtsc(rt) => rt.run_frame(host),
            Self::A600Pal(rt) => rt.run_frame(host),
            Self::A600Ntsc(rt) => rt.run_frame(host),
            Self::AgaPal(rt) => rt.run_frame(host),
            Self::AgaNtsc(rt) => rt.run_frame(host),
        }
    }

    fn run_until(
        &mut self,
        target: emu198x_shell::MachineTime,
        host: &mut emu198x_shell::HostIo<'_>,
    ) -> Result<emu198x_shell::RunResult, emu198x_shell::MachineError> {
        match self {
            Self::A1000Pal(rt) => rt.run_until(target, host),
            Self::A1000Ntsc(rt) => rt.run_until(target, host),
            Self::A500Rev5Pal(rt) => rt.run_until(target, host),
            Self::A500Rev5Ntsc(rt) => rt.run_until(target, host),
            Self::A500Rev6APal(rt) => rt.run_until(target, host),
            Self::A500Rev6ANtsc(rt) => rt.run_until(target, host),
            Self::A2000CrRev6Pal(rt) => rt.run_until(target, host),
            Self::A2000CrRev6Ntsc(rt) => rt.run_until(target, host),
            Self::A500PlusPal(rt) => rt.run_until(target, host),
            Self::A500PlusNtsc(rt) => rt.run_until(target, host),
            Self::A600Pal(rt) => rt.run_until(target, host),
            Self::A600Ntsc(rt) => rt.run_until(target, host),
            Self::AgaPal(rt) => rt.run_until(target, host),
            Self::AgaNtsc(rt) => rt.run_until(target, host),
        }
    }

    fn snapshot(&self) -> Result<Vec<u8>, emu198x_shell::MachineError> {
        match self {
            Self::A1000Pal(rt) => rt.snapshot(),
            Self::A1000Ntsc(rt) => rt.snapshot(),
            Self::A500Rev5Pal(rt) => rt.snapshot(),
            Self::A500Rev5Ntsc(rt) => rt.snapshot(),
            Self::A500Rev6APal(rt) => rt.snapshot(),
            Self::A500Rev6ANtsc(rt) => rt.snapshot(),
            Self::A2000CrRev6Pal(rt) => rt.snapshot(),
            Self::A2000CrRev6Ntsc(rt) => rt.snapshot(),
            Self::A500PlusPal(rt) => rt.snapshot(),
            Self::A500PlusNtsc(rt) => rt.snapshot(),
            Self::A600Pal(rt) => rt.snapshot(),
            Self::A600Ntsc(rt) => rt.snapshot(),
            Self::AgaPal(rt) => rt.snapshot(),
            Self::AgaNtsc(rt) => rt.snapshot(),
        }
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<(), emu198x_shell::MachineError> {
        match self {
            Self::A1000Pal(rt) => rt.restore(bytes),
            Self::A1000Ntsc(rt) => rt.restore(bytes),
            Self::A500Rev5Pal(rt) => rt.restore(bytes),
            Self::A500Rev5Ntsc(rt) => rt.restore(bytes),
            Self::A500Rev6APal(rt) => rt.restore(bytes),
            Self::A500Rev6ANtsc(rt) => rt.restore(bytes),
            Self::A2000CrRev6Pal(rt) => rt.restore(bytes),
            Self::A2000CrRev6Ntsc(rt) => rt.restore(bytes),
            Self::A500PlusPal(rt) => rt.restore(bytes),
            Self::A500PlusNtsc(rt) => rt.restore(bytes),
            Self::A600Pal(rt) => rt.restore(bytes),
            Self::A600Ntsc(rt) => rt.restore(bytes),
            Self::AgaPal(rt) => rt.restore(bytes),
            Self::AgaNtsc(rt) => rt.restore(bytes),
        }
    }

    fn command(
        &mut self,
        command: &emu198x_shell::ControlCommand,
    ) -> Result<(), emu198x_shell::MachineError> {
        match self {
            Self::A1000Pal(rt) => rt.command(command),
            Self::A1000Ntsc(rt) => rt.command(command),
            Self::A500Rev5Pal(rt) => rt.command(command),
            Self::A500Rev5Ntsc(rt) => rt.command(command),
            Self::A500Rev6APal(rt) => rt.command(command),
            Self::A500Rev6ANtsc(rt) => rt.command(command),
            Self::A2000CrRev6Pal(rt) => rt.command(command),
            Self::A2000CrRev6Ntsc(rt) => rt.command(command),
            Self::A500PlusPal(rt) => rt.command(command),
            Self::A500PlusNtsc(rt) => rt.command(command),
            Self::A600Pal(rt) => rt.command(command),
            Self::A600Ntsc(rt) => rt.command(command),
            Self::AgaPal(rt) => rt.command(command),
            Self::AgaNtsc(rt) => rt.command(command),
        }
    }

    fn capabilities(&self) -> emu198x_shell::CapabilitySet {
        match self {
            Self::A1000Pal(rt) => rt.capabilities(),
            Self::A1000Ntsc(rt) => rt.capabilities(),
            Self::A500Rev5Pal(rt) => rt.capabilities(),
            Self::A500Rev5Ntsc(rt) => rt.capabilities(),
            Self::A500Rev6APal(rt) => rt.capabilities(),
            Self::A500Rev6ANtsc(rt) => rt.capabilities(),
            Self::A2000CrRev6Pal(rt) => rt.capabilities(),
            Self::A2000CrRev6Ntsc(rt) => rt.capabilities(),
            Self::A500PlusPal(rt) => rt.capabilities(),
            Self::A500PlusNtsc(rt) => rt.capabilities(),
            Self::A600Pal(rt) => rt.capabilities(),
            Self::A600Ntsc(rt) => rt.capabilities(),
            Self::AgaPal(rt) => rt.capabilities(),
            Self::AgaNtsc(rt) => rt.capabilities(),
        }
    }

    // Forwarded like everything else on this enum. `MachineCore::display` has
    // a default of `None`, so an unforwarded method here does not fail to
    // compile — it silently answers "no display stated" for a machine whose
    // inner runtime states one, and the harness falls back to square pixels.
    fn display(&self) -> Option<emu198x_shell::display::Display> {
        match self {
            Self::A1000Pal(rt) => rt.display(),
            Self::A1000Ntsc(rt) => rt.display(),
            Self::A500Rev5Pal(rt) => rt.display(),
            Self::A500Rev5Ntsc(rt) => rt.display(),
            Self::A500Rev6APal(rt) => rt.display(),
            Self::A500Rev6ANtsc(rt) => rt.display(),
            Self::A2000CrRev6Pal(rt) => rt.display(),
            Self::A2000CrRev6Ntsc(rt) => rt.display(),
            Self::A500PlusPal(rt) => rt.display(),
            Self::A500PlusNtsc(rt) => rt.display(),
            Self::A600Pal(rt) => rt.display(),
            Self::A600Ntsc(rt) => rt.display(),
            Self::AgaPal(rt) => rt.display(),
            Self::AgaNtsc(rt) => rt.display(),
        }
    }

    fn picture_area(&self) -> Option<emu198x_shell::display::PictureArea> {
        match self {
            Self::A1000Pal(rt) => rt.picture_area(),
            Self::A1000Ntsc(rt) => rt.picture_area(),
            Self::A500Rev5Pal(rt) => rt.picture_area(),
            Self::A500Rev5Ntsc(rt) => rt.picture_area(),
            Self::A500Rev6APal(rt) => rt.picture_area(),
            Self::A500Rev6ANtsc(rt) => rt.picture_area(),
            Self::A2000CrRev6Pal(rt) => rt.picture_area(),
            Self::A2000CrRev6Ntsc(rt) => rt.picture_area(),
            Self::A500PlusPal(rt) => rt.picture_area(),
            Self::A500PlusNtsc(rt) => rt.picture_area(),
            Self::A600Pal(rt) => rt.picture_area(),
            Self::A600Ntsc(rt) => rt.picture_area(),
            Self::AgaPal(rt) => rt.picture_area(),
            Self::AgaNtsc(rt) => rt.picture_area(),
        }
    }

    // The Amiga joins the shared debug tier via `impl DebugPrimitives` (see
    // `debug.rs`), which the shell's blanket impl turns into `DebugTarget`.
    // Always present: the family enum is always backed by a live machine.
    fn debug_target(&self) -> Option<&dyn emu198x_shell::DebugTarget> {
        Some(self)
    }
    fn debug_target_mut(&mut self) -> Option<&mut dyn emu198x_shell::DebugTarget> {
        Some(self)
    }

    // The Amiga joins the shared watch tier via `impl WatchTarget` below; it
    // exposes the memory-write surface only (Paula, not an AY-3-8912).
    fn watch_target(&self) -> Option<&dyn emu198x_shell::WatchTarget> {
        Some(self)
    }
    fn watch_target_mut(&mut self) -> Option<&mut dyn emu198x_shell::WatchTarget> {
        Some(self)
    }

    fn keyboard_target(&self) -> Option<&dyn emu198x_shell::KeyboardTarget> {
        Some(self)
    }
}

/// Keyboard description for the shared `press_key` / `press_keys` / `type_string`
/// tools. The Amiga has a real Shift-aware `keys_for_char` and the full HRM
/// rawkey vocabulary (including the two Amiga keys for the Ctrl-Amiga-Amiga
/// reset), so it carries a bespoke impl rather than the ASCII default.
impl emu198x_shell::KeyboardTarget for AmigaRuntimeKind {
    fn key_name_is_valid(&self, name: &str) -> bool {
        crate::input::key_name_is_valid(name)
    }

    fn key_names_hint(&self) -> &'static str {
        "A-Z, 0-9, F1-F10, Space, Return, Esc, Tab, Backspace, Delete, Help, \
         cursor Up/Down/Left/Right, LShift/RShift, Ctrl, LAlt/RAlt, Caps, \
         LAmiga/RAmiga (or raw-NN)"
    }

    fn keys_for_char(&self, ch: char) -> Option<Vec<String>> {
        crate::input::keys_for_char(ch).map(|keys| keys.into_iter().map(str::to_owned).collect())
    }

    fn key_timing(&self) -> emu198x_shell::KeyTiming {
        emu198x_shell::KeyTiming {
            default_hold_frames: crate::DEFAULT_KEY_HOLD_FRAMES,
            max_hold_frames: crate::MAX_KEY_HOLD_FRAMES,
            // press_key settles 1 frame after release; type_string runs 2 between
            // characters with no extra repeat settle (the 2-frame gap separates
            // identical keys).
            press_settle_frames: 1,
            inter_key_settle_frames: 2,
            repeat_settle_frames: 0,
            default_type_settle_frames: crate::DEFAULT_TYPE_SETTLE_FRAMES,
        }
    }
}

/// Memory-write watch over the shared [`emu198x_shell::WatchTarget`]. The
/// Amiga stamps each write with its colour-clock count and byte/word width
/// (preserved through `WatchMemoryRecord::cck` / `size_bytes`), and grows the
/// capture buffer without limit (so `start` reports capacity `0` = unbounded).
/// No AY surface — the Amiga's sound chip is Paula.
impl emu198x_shell::WatchTarget for AmigaRuntimeKind {
    fn supports_memory_watch(&self) -> bool {
        true
    }

    fn start_memory_watch(
        &mut self,
        addr: u32,
        len: u32,
    ) -> Result<u32, emu198x_shell::WatchError> {
        AmigaLiveAccess::set_watch(self, Some((addr, len)));
        Ok(0)
    }

    fn clear_memory_watch(&mut self) -> (bool, u32) {
        let had_watch = AmigaLiveAccess::watch_range(self).is_some();
        let captured = AmigaLiveAccess::watch_log(self).len() as u32;
        AmigaLiveAccess::set_watch(self, None);
        (had_watch, captured)
    }

    fn memory_watch_range(&self) -> Option<(u32, u32)> {
        AmigaLiveAccess::watch_range(self)
    }

    fn memory_watch_records(&self) -> Option<Vec<emu198x_shell::WatchMemoryRecord>> {
        // `Some` only while armed, matching the shared shape (a `None` range
        // reports as "no active watch" rather than an empty log).
        AmigaLiveAccess::watch_range(self)?;
        Some(
            AmigaLiveAccess::watch_log(self)
                .iter()
                .map(|record| emu198x_shell::WatchMemoryRecord {
                    pc: record.pc,
                    addr: record.addr,
                    value: u32::from(record.value),
                    cck: Some(record.cck),
                    size_bytes: if record.is_word { 2 } else { 1 },
                    source: Some(match record.source {
                        common_commodore_amiga::AmigaMemoryWriteSource::Cpu => {
                            emu198x_shell::WatchMemorySource::Cpu
                        }
                        common_commodore_amiga::AmigaMemoryWriteSource::Blitter => {
                            emu198x_shell::WatchMemorySource::Blitter
                        }
                        common_commodore_amiga::AmigaMemoryWriteSource::DiskDma => {
                            emu198x_shell::WatchMemorySource::DiskDma
                        }
                    }),
                })
                .collect(),
        )
    }
}

// Audio-control surface. AudioControls and PaulaChannel are the same
// types in both machine crates (re-exported from commodore-paula-8364),
// so the wrapper just dispatches.
impl AmigaRuntimeKind {
    #[must_use]
    pub fn audio_controls(&self) -> common_commodore_amiga_ocs::AudioControls {
        match self {
            Self::A1000Pal(rt) => rt.audio_controls(),
            Self::A1000Ntsc(rt) => rt.audio_controls(),
            Self::A500Rev5Pal(rt) => rt.audio_controls(),
            Self::A500Rev5Ntsc(rt) => rt.audio_controls(),
            Self::A500Rev6APal(rt) => rt.audio_controls(),
            Self::A500Rev6ANtsc(rt) => rt.audio_controls(),
            Self::A2000CrRev6Pal(rt) => rt.audio_controls(),
            Self::A2000CrRev6Ntsc(rt) => rt.audio_controls(),
            Self::A500PlusPal(rt) => rt.audio_controls(),
            Self::A500PlusNtsc(rt) => rt.audio_controls(),
            Self::A600Pal(rt) => rt.audio_controls(),
            Self::A600Ntsc(rt) => rt.audio_controls(),
            Self::AgaPal(rt) => rt.audio_controls(),
            Self::AgaNtsc(rt) => rt.audio_controls(),
        }
    }

    pub fn set_audio_controls(&mut self, controls: common_commodore_amiga_ocs::AudioControls) {
        match self {
            Self::A1000Pal(rt) => rt.set_audio_controls(controls),
            Self::A1000Ntsc(rt) => rt.set_audio_controls(controls),
            Self::A500Rev5Pal(rt) => rt.set_audio_controls(controls),
            Self::A500Rev5Ntsc(rt) => rt.set_audio_controls(controls),
            Self::A500Rev6APal(rt) => rt.set_audio_controls(controls),
            Self::A500Rev6ANtsc(rt) => rt.set_audio_controls(controls),
            Self::A2000CrRev6Pal(rt) => rt.set_audio_controls(controls),
            Self::A2000CrRev6Ntsc(rt) => rt.set_audio_controls(controls),
            Self::A500PlusPal(rt) => rt.set_audio_controls(controls),
            Self::A500PlusNtsc(rt) => rt.set_audio_controls(controls),
            Self::A600Pal(rt) => rt.set_audio_controls(controls),
            Self::A600Ntsc(rt) => rt.set_audio_controls(controls),
            Self::AgaPal(rt) => rt.set_audio_controls(controls),
            Self::AgaNtsc(rt) => rt.set_audio_controls(controls),
        }
    }

    pub fn set_audio_channel_enabled(
        &mut self,
        channel: common_commodore_amiga_ocs::PaulaChannel,
        enabled: bool,
    ) {
        match self {
            Self::A1000Pal(rt) => rt.set_audio_channel_enabled(channel, enabled),
            Self::A1000Ntsc(rt) => rt.set_audio_channel_enabled(channel, enabled),
            Self::A500Rev5Pal(rt) => rt.set_audio_channel_enabled(channel, enabled),
            Self::A500Rev5Ntsc(rt) => rt.set_audio_channel_enabled(channel, enabled),
            Self::A500Rev6APal(rt) => rt.set_audio_channel_enabled(channel, enabled),
            Self::A500Rev6ANtsc(rt) => rt.set_audio_channel_enabled(channel, enabled),
            Self::A2000CrRev6Pal(rt) => rt.set_audio_channel_enabled(channel, enabled),
            Self::A2000CrRev6Ntsc(rt) => rt.set_audio_channel_enabled(channel, enabled),
            Self::A500PlusPal(rt) => rt.set_audio_channel_enabled(channel, enabled),
            Self::A500PlusNtsc(rt) => rt.set_audio_channel_enabled(channel, enabled),
            Self::A600Pal(rt) => rt.set_audio_channel_enabled(channel, enabled),
            Self::A600Ntsc(rt) => rt.set_audio_channel_enabled(channel, enabled),
            Self::AgaPal(rt) => rt.set_audio_channel_enabled(channel, enabled),
            Self::AgaNtsc(rt) => rt.set_audio_channel_enabled(channel, enabled),
        }
    }

    pub fn set_audio_channel_gain(
        &mut self,
        channel: common_commodore_amiga_ocs::PaulaChannel,
        gain: f32,
    ) {
        match self {
            Self::A1000Pal(rt) => rt.set_audio_channel_gain(channel, gain),
            Self::A1000Ntsc(rt) => rt.set_audio_channel_gain(channel, gain),
            Self::A500Rev5Pal(rt) => rt.set_audio_channel_gain(channel, gain),
            Self::A500Rev5Ntsc(rt) => rt.set_audio_channel_gain(channel, gain),
            Self::A500Rev6APal(rt) => rt.set_audio_channel_gain(channel, gain),
            Self::A500Rev6ANtsc(rt) => rt.set_audio_channel_gain(channel, gain),
            Self::A2000CrRev6Pal(rt) => rt.set_audio_channel_gain(channel, gain),
            Self::A2000CrRev6Ntsc(rt) => rt.set_audio_channel_gain(channel, gain),
            Self::A500PlusPal(rt) => rt.set_audio_channel_gain(channel, gain),
            Self::A500PlusNtsc(rt) => rt.set_audio_channel_gain(channel, gain),
            Self::A600Pal(rt) => rt.set_audio_channel_gain(channel, gain),
            Self::A600Ntsc(rt) => rt.set_audio_channel_gain(channel, gain),
            Self::AgaPal(rt) => rt.set_audio_channel_gain(channel, gain),
            Self::AgaNtsc(rt) => rt.set_audio_channel_gain(channel, gain),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Model;
    use emu198x_shell::{MachineCore, ResetKind, WatchMemorySource, WatchTarget};

    #[test]
    fn shared_watch_maps_all_amiga_writer_sources() {
        let mut runtime = AmigaRuntimeKind::blank(Model::A500OcsPal);
        WatchTarget::start_memory_watch(&mut runtime, 0x78000, 2).expect("arm memory watch");
        let AmigaRuntimeKind::A500Rev5Pal(machine_runtime) = &mut runtime else {
            panic!("A500 OCS must use the OCS runtime arm");
        };
        machine_runtime
            .machine_mut()
            .debug_memory_watch_writes
            .extend([
                common_commodore_amiga::AmigaMemoryWriteRecord {
                    cck: 1,
                    pc: 0x100,
                    addr: 0x78000,
                    value: 0x1111,
                    is_word: true,
                    source: common_commodore_amiga::AmigaMemoryWriteSource::Cpu,
                },
                common_commodore_amiga::AmigaMemoryWriteRecord {
                    cck: 2,
                    pc: 0x102,
                    addr: 0x78000,
                    value: 0x2222,
                    is_word: true,
                    source: common_commodore_amiga::AmigaMemoryWriteSource::Blitter,
                },
                common_commodore_amiga::AmigaMemoryWriteRecord {
                    cck: 3,
                    pc: 0x104,
                    addr: 0x78000,
                    value: 0x3333,
                    is_word: true,
                    source: common_commodore_amiga::AmigaMemoryWriteSource::DiskDma,
                },
            ]);

        let records = WatchTarget::memory_watch_records(&runtime).expect("armed watch log");
        assert_eq!(
            records
                .iter()
                .map(|record| record.source)
                .collect::<Vec<_>>(),
            vec![
                Some(WatchMemorySource::Cpu),
                Some(WatchMemorySource::Blitter),
                Some(WatchMemorySource::DiskDma),
            ]
        );
    }

    /// Spec invariant: every advertised variant query path is unique.
    /// Doubles would silently clobber each other in a sorted listing.
    #[test]
    fn ocs_variant_query_paths_are_unique() {
        let mut sorted: Vec<&&str> = OCS_VARIANT_QUERY_PATHS.iter().collect();
        sorted.sort();
        let mut deduped = sorted.clone();
        deduped.dedup();
        assert_eq!(sorted.len(), deduped.len(), "duplicate variant query paths");
    }

    #[test]
    fn ecs_variant_query_paths_are_unique() {
        let mut sorted: Vec<&&str> = ECS_VARIANT_QUERY_PATHS.iter().collect();
        sorted.sort();
        let mut deduped = sorted.clone();
        deduped.dedup();
        assert_eq!(
            sorted.len(),
            deduped.len(),
            "duplicate ECS variant query paths"
        );
    }

    #[test]
    fn autoconfig_chain_rejects_downstream_progress_while_a530_is_visible() {
        let mut downstream = AutoconfigBoard::fast_ram(1024);
        downstream.write_word(0x4A, 0x0000);

        let error = validate_autoconfig_chain(
            Some(AutoconfigState::Unconfigured),
            Some(1024 * 1024),
            std::slice::from_ref(&downstream),
        )
        .expect_err("the downstream board cannot be probed before the A530");
        assert!(error.contains("advanced before"));
    }

    #[test]
    fn autoconfig_chain_rejects_overlapping_configured_ranges() {
        let mut downstream = AutoconfigBoard::fast_ram(1024);
        downstream.write_word(0x4A, 0x0000);
        downstream.write_word(0x48, 0x2000);

        let error = validate_autoconfig_chain(
            Some(AutoconfigState::Configured { base: 0x0020_0000 }),
            Some(1024 * 1024),
            std::slice::from_ref(&downstream),
        )
        .expect_err("two boards cannot own the same mapped range");
        assert!(error.contains("overlap"));
    }

    #[test]
    fn autoconfig_chain_accepts_ordered_non_overlapping_ranges() {
        let mut downstream = AutoconfigBoard::fast_ram(1024);
        downstream.write_word(0x4A, 0x0000);
        downstream.write_word(0x48, 0x4000);

        validate_autoconfig_chain(
            Some(AutoconfigState::Configured { base: 0x0020_0000 }),
            Some(1024 * 1024),
            std::slice::from_ref(&downstream),
        )
        .expect("the downstream board may configure after the A530");
    }

    #[test]
    fn model_builders_install_the_canonical_agnus_identity() {
        for model in [
            Model::A1000OcsPal,
            Model::A1000OcsNtsc,
            Model::A500OcsPal,
            Model::A500OcsNtsc,
            Model::A500OcsPalA501,
            Model::A500OcsNtscA501,
            Model::A2000OcsPal,
            Model::A2000OcsNtsc,
            Model::A500OcsPalMaxed,
            Model::A500OcsNtscMaxed,
            Model::A500PlusEcsPal,
            Model::A500PlusEcsNtsc,
            Model::A600EcsPal,
            Model::A600EcsNtsc,
            Model::A1200AgaPal,
            Model::A1200AgaNtsc,
            Model::A500OcsPalGvpA530,
            Model::A500OcsNtscGvpA530,
        ] {
            let mut runtime = AmigaRuntimeKind::blank(model);
            assert_eq!(
                AmigaLiveAccess::agnus(&runtime).agnus_id,
                expected_agnus_id(model),
                "{model:?} builder installed the wrong VPOSR identity"
            );
            runtime.reset(ResetKind::Hard);
            assert_eq!(
                AmigaLiveAccess::agnus(&runtime).agnus_id,
                expected_agnus_id(model),
                "{model:?} hard reset installed the wrong VPOSR identity"
            );
        }
    }

    #[test]
    fn configuration_validation_rejects_original_agnus_region_id_mismatch() {
        let runtime = crate::AmigaA500Rev5PalRuntime::blank_with_config(Model::A500OcsPal.config())
            .expect("matching fixed owner");
        let machine = runtime.machine();
        let error = validate_machine_configuration(
            runtime.config(),
            MachineConfigurationState {
                region: machine.region(),
                agnus_id: 0x1000,
                cpu_model: machine.active_cpu().model(),
                cpu_variant_state_coherent: machine.active_cpu().variant_state_is_coherent(),
                cpu_clock_numerator: machine.cpu_clock().numerator(),
                cpu_clock_denominator: machine.cpu_clock().denominator(),
                cpu_domain_phase_coherent: machine.cpu_domain_phase_is_coherent(),
                chip_ram_bytes: machine.memory().chip_ram_size(),
                slow_ram_bytes: machine.memory().slow_ram_size(),
                fast_ram: &[],
                a530_config: None,
                a530_ram_bytes: None,
                a530_autoconfig_state: None,
                a530_configuration_coherent: true,
                synchronized_bridge_present: false,
                synchronized_bridge_coherent: true,
                gayle_present: false,
                gary_gayle_decode_enabled: machine.gary().gayle_present(),
            },
        )
        .expect_err("PAL timing with the original NTSC identity must be rejected");

        assert!(error.contains("Agnus identity mismatch"));
    }

    #[test]
    fn aga_variant_query_paths_are_unique() {
        let mut sorted: Vec<&&str> = AGA_VARIANT_QUERY_PATHS.iter().collect();
        sorted.sort();
        let mut deduped = sorted.clone();
        deduped.dedup();
        assert_eq!(
            sorted.len(),
            deduped.len(),
            "duplicate AGA variant query paths"
        );
    }

    #[test]
    fn blank_dispatches_a1200_to_aga_variant() {
        let kind = AmigaRuntimeKind::blank(Model::A1200AgaPal);
        assert!(kind.is_aga(), "A1200 should land in the Aga arm");
        assert!(!kind.is_ecs());
        assert_eq!(kind.model(), Model::A1200AgaPal);
    }

    #[test]
    fn blank_dispatches_a500_to_ocs_variant() {
        let kind = AmigaRuntimeKind::blank(Model::A500OcsPal);
        assert!(!kind.is_aga());
        assert!(!kind.is_ecs());
        assert_eq!(kind.model(), Model::A500OcsPal);
    }

    #[test]
    fn blank_dispatches_a500plus_to_ecs_variant() {
        let kind = AmigaRuntimeKind::blank(Model::A500PlusEcsPal);
        assert!(kind.is_ecs());
        assert!(!kind.is_aga());
        assert_eq!(kind.model(), Model::A500PlusEcsPal);
    }

    #[test]
    fn blank_dispatches_a600_to_ecs_variant() {
        let kind = AmigaRuntimeKind::blank(Model::A600EcsPal);
        assert!(kind.is_ecs(), "A600 should land in the Ecs arm");
        assert!(!kind.is_aga());
        assert_eq!(kind.model(), Model::A600EcsPal);
    }

    #[test]
    fn blank_dispatches_a2000_to_its_fixed_owner() {
        let kind = AmigaRuntimeKind::blank(Model::A2000OcsPal);
        assert!(!kind.is_aga());
        assert!(!kind.is_ecs(), "A2000 should land in the Ocs arm");
        assert_eq!(kind.model(), Model::A2000OcsPal);
        let AmigaRuntimeKind::A2000CrRev6Pal(mut runtime) = kind else {
            panic!("A2000 should use its fixed rev-6 PAL owner");
        };
        assert_eq!(
            runtime.machine().agnus().agnus_id,
            0x2000,
            "the OCS-shaped A2000 still carries Fat Agnus 8372A"
        );
        assert!(runtime.machine().uses_fat_agnus_8372a());
        runtime.reset(ResetKind::Hard);
        assert_eq!(
            runtime.machine().agnus().agnus_id,
            0x2000,
            "hard reset must preserve the model's explicit Agnus revision"
        );
        assert!(
            runtime.machine().uses_fat_agnus_8372a(),
            "hard reset must preserve the concrete Fat Agnus extension layer"
        );
    }
}
