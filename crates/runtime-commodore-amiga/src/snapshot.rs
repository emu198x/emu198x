//! Postcard-encoded snapshot envelope for the Amiga runtime.
//!
//! Splits the snapshot/restore plumbing out of `runtime.rs` so the
//! versioned envelope and the encode/decode machinery have one home.
//! `MachineCore::snapshot` and `MachineCore::restore` are thin
//! delegators that call into [`encode`] and [`decode`].
//!
//! The envelope is generic over `M: AmigaMachine` so it works for
//! any variant. The variant-specific bits (chip-stack snapshot +
//! reconstruction state) is typed as `M::Snapshot`; the runtime-wide bits
//! (canonical configuration, time, frame
//! counters, audio accumulator, inserted floppy bytes) are common to
//! every variant.

use common_commodore_amiga_ocs::{PotCharge, SerialPort};
use emu198x_shell::{MachineError, MachineTime};
use serde::{Deserialize, Serialize};

use crate::AmigaConfig;
use crate::runtime::AmigaRuntime;
use crate::variants::{AmigaMachine, DeniseShifterStages};
use common_commodore_amiga::c1_sync::{C1BusSync, EnvelopeCarriesC1Sync};
use common_commodore_amiga::paula_ipl::PaulaIplStage;
use common_commodore_amiga::{
    BlitterInterruptStage, ExtraJoysticks, InvalidRamCardSize, PcmciaSlotSave, PrinterHandshake,
};
use emu198x_commodore_gayle::{CompactFlashCard, GayleIdeState};
use emu198x_peripheral_commodore_amiga_floppy::MAX_DRIVES;
use motorola_68000::bus::BusStatus;
use motorola_68000::interrupt_sample::InterruptLevelHistory;

// Version 50 retains Copper's historical BFD-blocked reason and the complete
// Agnus service-stage owner, the Copper word read in the first fetch cell,
// and that cell's actual Copper use across half-CCK restore.
// The ongoing DMA extension also retains Agnus reservation/address/service
// descriptors; incomplete or malformed addressed requests fail candidate validation.
// Denise retains its independent horizontal counter, pending RGA strobe and
// next-counter commit, including the boundary between the two output ticks.
// Version 49 cannot recover these stages at restore.
// Version 51 retains effective DDF comparators and the shared pending write.
// Version 50 cannot reconstruct a write that straddles the comparator stage.
// Version 52 retains the horizontal Denise display-window latch.
// A counter reset cannot reconstruct whether its stop comparison occurred.
// Version 53 retains timed Denise window registers and per-sample output gates.
// Version 54 retains ECS CSYNC blanking samples across CCK and half-CCK stages.
// Version 55 retains Lisa's strobe-driven fixed/programmed vertical blanking.
// Version 56 retains OCS fixed horizontal blanking across counter resets.
// Version 57 retains the full 65,536-CCK Paula period counter.
// Version 58 retains Paula loop conditions and one-CCK IRQ delivery.
// Version 59 retains the sampled manual-audio stop/continue decision.
// Version 60 retains early audio sampling phases across DMA mode changes.
// Version 61 retains partial host-sample areas and analog filter history.
// Version 62 retains band-limited output tails and aligned LED control.
// Version 63 retains drives DF1 to DF3 and the media in each.
// Version 64 retains a pending 680x0 trace exception.
// Version 65 retains a 68000 instruction's early final prefetch.
// Version 66 retains an accelerator bridge's count of motherboard slots.
// Version 67 requires the fitted A500+ RTC. The explicit version-66 reader
// enables only its saved presence flag, preserving clock history and all
// other fields; other models retain their version-66 payloads unchanged.
// Version 68 also requires the A2000's fitted RTC. The explicit v66/v67
// migration enables only its saved presence flag, retaining all clock history.
// Version 69 appends the 68000's C1 bus-cycle state (a pending answer and the
// previous CCK's DMA occupancy) after the unchanged version-68 envelope, so
// versions 66 to 68 still decode and start with no cycle in flight.
// Version 70 appends the 68000's prefetch interrupt latch and Paula's IPL
// output stage after that, so versions 66 to 69 still decode: their CPU
// restores with no latched level, as after reset, and the stage settles at
// Paula's current level, which those saves drove the pins with directly.
// Version 71 appends the beam readback latch. Older saves with ERSY set
// initialize the latch from their saved internal beam position.
// Version 72 appends a Copper jump strobed while Copper DMA was off. Older
// saves restore with no jump pending.
// Version 73 appends the B shifter's held word and previous input.
// Older saves retain the pre-latch interpretation of the saved B register.
// Version 74 drops the previous CCK's DMA occupancy and the IPL stage's write
// hold, and holds one more IPL level. A C1-synchronised access now uses its
// own CCK's cell, and every change to Paula's level takes the same delay
// (amiga-cpu-bus-cycles-sync-to-c1.md, motorola-68000-interrupt-sample-point.md).
// Older saves keep a pending answer and settle the stage at Paula's level.
// Version 75 appends whether sprite DMA was enabled as each of the last two
// CCKs ended. Older saves take the current setting for both.
// Version 76 appends the blitter interrupts between Agnus and INTREQ. Older
// saves restore with none in flight: their INTREQ already shows them.
// Version 77 appends what the 8372A and Alice bitplane run logic remembers
// from the last three CCKs. Older saves take the current settings.
// Version 78 appends the 68000's interrupt level history: the level of each
// of the last ten clocks, and how far back the current instruction takes
// it. Older saves restore with an empty history.
// Version 79 appends Gayle's IDE image and task file when a disk is mounted.
// With an empty IDE slot we still write the version-78 layout.
// Version 80 appends the IDE state, if any, then the joysticks beyond control
// port 2. We write it only when a joystick in control port 1 has a switch
// held, or the four-player adapter is fitted.
// Version 81 drops Denise's raster framebuffer, which nothing drew to, from the
// body: about 5.7 MB of black. It always carries the version-80 tail.
// Version 82 appends the charge on the controller ports' button lines. Older
// saves restore with a mouse and joystick pulling the lines up.
// Version 83 appends the words in flight on the serial port. Older saves
// restore with the port idle.
// Version 84 appends the clocks a 68020 still owes its instruction's minimum
// time. Older saves restore owing none.
// Version 85 appends the last CCK in which an A1200's CPU used the chip bus.
// Older saves restore with none, so the CPU may use the next CCK.
// Version 86 appends Denise's BPLCON writes still on their way to the shifters.
// Older saves restore with none in flight.
/// The version that first appended Denise's shifter stages.
const DENISE_STAGES_TAIL: u32 = 86;
// Version 87 appends the history of the A1000's fixed audio filter. Only an
// A1000 writes it; every other model still writes version 86. Older A1000 saves
// start the new poles at the filter's last output.
// Version 88 appends what Gayle holds about its PCMCIA slot beyond its registers.
// Only an A600 or A1200 with a card in the slot, or with card reset asserted,
// wrote it. The card wasn't in the save: it stayed in the slot.
// Version 89 adds the place software has reached in Gayle's identification, and
// a RAM card with its contents. It replaces version 88.
// Version 90 appends a CompactFlash card with its contents to version 89. It is
// written only with one in the slot.
/// The version that first appended a CompactFlash card.
const COMPACT_FLASH_TAIL: u32 = 90;
// Version 91 appends the A1000's filter, the PCMCIA slot and a CompactFlash
// card, each if the save has it, then how far a printer in the parallel port has got with a byte. Only
// a machine with a printer writes it. The printer itself is the session's: a
// save neither plugs one in nor takes one out.
// Version 92 always appends those four, each marked as there or not, then the
// last word the blitter made for D. A line one word wide writes that word first.
// Every machine writes version 92. Older saves restore with it at zero.
const SNAPSHOT_VERSION: u32 = 92;
/// The version that first appended a printer's handshake.
const PRINTER_TAIL: u32 = 91;
/// The version that first appended a RAM card.
const RAM_CARD_TAIL: u32 = 89;
/// The version that first appended the PCMCIA slot.
const PCMCIA_TAIL: u32 = 88;
/// The version that first appended the A1000's audio filter.
const A1000_FILTER_TAIL: u32 = 87;
/// The version that first appended the A1200 CPU's last chip-bus cycle.
const CHIP_BUS_TAIL: u32 = 85;
/// The version that first appended the clocks the CPU owes.
const CLOCKS_OWED_TAIL: u32 = 84;
/// The version that first appended the serial port.
const SERIAL_PORT_TAIL: u32 = 83;
/// The version that first appended the charge on the controller ports' lines.
const POT_CHARGE_TAIL: u32 = 82;
/// The version that first left Denise's raster framebuffer out of the body.
const LEAN_BODY: u32 = 81;
/// The version that first appended the joysticks beyond control port 2.
const JOYSTICK_TAIL: u32 = 80;
const IDE_TAIL: u32 = 79;
const INTERRUPT_HISTORY_TAIL: u32 = 78;
/// The version that first appended the display gate delay.
const DISPLAY_GATE_TAIL: u32 = 77;
/// The version that first appended the blitter interrupts in flight.
const BLITTER_INTERRUPT_TAIL: u32 = 76;
/// The version that first appended the sprite-enable history.
const SPRITE_ENABLE_TAIL: u32 = 75;
/// The version that gave a C1-synchronised access its own CCK's cell.
const OWN_CELL_TAIL: u32 = 74;
/// The version that first appended the B shifter latch.
const B_SHIFT_TAIL: u32 = 73;
const COPPER_JUMP_TAIL: u32 = 72;
/// The version that first appended the beam readback latch.
const ERSY_TAIL: u32 = 71;
/// The version that first appended the prefetch latch and Paula IPL stage.
const IPL_TAIL: u32 = 70;
/// The version that first appended the C1 bus-cycle state.
const C1_TAIL: u32 = 69;

/// State the envelope carries after its version-68 body, outside the machine
/// payload's own serde layout. Each version appends its fields here, so the
/// body keeps its version-68 bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct EnvelopeTail {
    /// Version 69.
    c1_bus_sync: C1BusSync,
    /// Version 70.
    prefetch_interrupt_level: Option<u8>,
    /// Version 70.
    paula_ipl_stage: PaulaIplStage,
}

/// The C1 state versions 69 to 73 wrote: a pending answer, then the previous
/// CCK's number and whether DMA held it.
type C1BusSyncV69 = (Option<BusStatus>, Option<(u16, bool)>);

/// The tail versions 70 to 73 wrote.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
struct EnvelopeTailV70 {
    c1_bus_sync: C1BusSyncV69,
    prefetch_interrupt_level: Option<u8>,
    /// Four levels and the write hold.
    paula_ipl_stage: (u64, u8),
}

impl From<EnvelopeTailV70> for EnvelopeTail {
    fn from(old: EnvelopeTailV70) -> Self {
        Self {
            c1_bus_sync: C1BusSync::with_pending_answer(old.c1_bus_sync.0),
            prefetch_interrupt_level: old.prefetch_interrupt_level,
            // The migration settles the stage.
            paula_ipl_stage: PaulaIplStage::default(),
        }
    }
}

/// Fixed-size so frozen tests can compare the entire preceding v72 save.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
struct BShiftTail {
    hold: [u8; 2],
    previous: [u8; 2],
    valid: bool,
}

impl BShiftTail {
    fn from_latch(latch: Option<(u16, u16)>) -> Self {
        latch.map_or_else(Self::default, |(hold, previous)| Self {
            hold: hold.to_be_bytes(),
            previous: previous.to_be_bytes(),
            valid: true,
        })
    }

    fn latch(self) -> Option<(u16, u16)> {
        self.valid.then(|| {
            (
                u16::from_be_bytes(self.hold),
                u16::from_be_bytes(self.previous),
            )
        })
    }
}

/// The interrupt level history as the tail stores it.
fn interrupt_history_parts(history: InterruptLevelHistory) -> (u32, u8) {
    (history.levels(), history.lookback())
}

/// Run `f` with the machine payload in the layout versions 68 to 80 used.
fn in_body_layout<R>(f: impl FnOnce() -> R) -> R {
    emu198x_commodore_denise_ocs::snapshot_layout::with_layout_before_raster_removal(|| {
        in_lean_layout(f)
    })
}

/// Run `f` with the machine payload in its current layout, which leaves out
/// everything the tail carries.
fn in_lean_layout<R>(f: impl FnOnce() -> R) -> R {
    let _c1 = EnvelopeCarriesC1Sync::enter();
    motorola_68000::snapshot_layout::with_layout_before_prefetch_latch(|| {
        common_commodore_amiga::paula_ipl::with_layout_before_paula_ipl_stage(|| {
            emu198x_commodore_agnus_ocs::snapshot_layout::with_layout_before_b_shift_latch(f)
        })
    })
}

/// Persistable Amiga runtime envelope. Wraps the variant's chip-stack
/// snapshot (`M::Snapshot`) with the surrounding runtime context
/// (canonical configuration, time, frame counters, audio
/// accumulator, and the bytes in each drive for re-mount on restore).
/// Versioned so future snapshot extensions can bump the major version
/// cleanly.
#[derive(Serialize, Deserialize)]
struct SnapshotEnvelopeV68<M: AmigaMachine> {
    version: u32,
    config: AmigaConfig,
    time: MachineTime,
    machine: M::Snapshot,
    /// Image in each drive, DF0 to DF3. Which drives are fitted travels
    /// in the machine snapshot.
    floppy_bytes: [Option<Vec<u8>>; MAX_DRIVES],
    floppy_writable: [bool; MAX_DRIVES],
    frame_count: u64,
    non_black_pixels: u32,
    non_white_pixels: u32,
    first_active_row: Option<u32>,
    audio_sample_accumulator: u64,
    audio_resampler: emu198x_shell::audio::band_limited::BandLimitedHistory,
    audio_led_history: u64,
    audio_filter_history: crate::audio_filter::AudioFilterHistory,
}

/// Encode a runtime as postcard bytes. Caller-side error type is
/// [`MachineError::InvalidSnapshot`] with the postcard reason.
pub(crate) fn encode<M: AmigaMachine>(runtime: &AmigaRuntime<M>) -> Result<Vec<u8>, MachineError> {
    encode_as(runtime, Layout::Current)
}

/// Encode a runtime as Emu198x did before version 81: as version 78, 79 or 80,
/// by what it has fitted. Only tests use it, to compare with frozen saves.
pub(crate) fn encode_in_v78_layout<M: AmigaMachine>(
    runtime: &AmigaRuntime<M>,
) -> Result<Vec<u8>, MachineError> {
    encode_as(runtime, Layout::BeforeV81)
}

/// Encode a runtime as Emu198x did before version 92: as version 86 to 91, by
/// what it has fitted. Only tests use it, to restore such a save.
#[cfg(test)]
fn encode_before_v92<M: AmigaMachine>(runtime: &AmigaRuntime<M>) -> Result<Vec<u8>, MachineError> {
    encode_as(runtime, Layout::BeforeV92)
}

/// Which versions of the save format to write.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    BeforeV81,
    BeforeV92,
    Current,
}

fn encode_as<M: AmigaMachine>(
    runtime: &AmigaRuntime<M>,
    layout: Layout,
) -> Result<Vec<u8>, MachineError> {
    let before_v81 = layout == Layout::BeforeV81;
    let ide = runtime.machine().ide_snapshot();
    let joysticks = runtime.machine().extra_joysticks();
    let mut floppy_bytes: [Option<Vec<u8>>; MAX_DRIVES] = Default::default();
    let mut floppy_writable = [false; MAX_DRIVES];
    for unit in 0..MAX_DRIVES {
        (floppy_bytes[unit], floppy_writable[unit]) = runtime.floppy_media(unit);
    }
    let a1000_filter = runtime.a1000_filter_history();
    let pcmcia = runtime.machine().save_pcmcia_slot();
    let compact_flash = runtime.machine().compact_flash();
    let printer = runtime.machine().parallel_port().printer_handshake();
    let envelope = SnapshotEnvelopeV68::<M> {
        version: if layout == Layout::Current {
            SNAPSHOT_VERSION
        } else if layout == Layout::BeforeV92 {
            if printer.is_some() {
                PRINTER_TAIL
            } else if compact_flash.is_some() {
                COMPACT_FLASH_TAIL
            } else if pcmcia.is_some() {
                RAM_CARD_TAIL
            } else if a1000_filter.is_some() {
                A1000_FILTER_TAIL
            } else {
                DENISE_STAGES_TAIL
            }
        } else if joysticks != ExtraJoysticks::default() {
            JOYSTICK_TAIL
        } else if ide.is_some() {
            IDE_TAIL
        } else {
            INTERRUPT_HISTORY_TAIL
        },
        config: runtime.config(),
        time: runtime.time_value(),
        machine: runtime.machine().snapshot_state(),
        floppy_bytes,
        floppy_writable,
        frame_count: runtime.frame_count(),
        non_black_pixels: runtime.non_black_pixels(),
        non_white_pixels: runtime.non_white_pixels(),
        first_active_row: runtime.first_active_row(),
        audio_sample_accumulator: runtime.audio_sample_accumulator(),
        audio_resampler: runtime.audio_resampler_history(),
        audio_led_history: runtime.audio_led_history(),
        audio_filter_history: runtime.audio_filter_history(),
    };
    let tail = EnvelopeTail {
        c1_bus_sync: M::snapshot_c1_bus_sync(&envelope.machine),
        prefetch_interrupt_level: M::snapshot_prefetch_interrupt_level(&envelope.machine),
        paula_ipl_stage: M::snapshot_paula_ipl_stage(&envelope.machine),
    };
    let ersy_beam_readback = M::snapshot_ersy_beam_readback(&envelope.machine);
    let copper_pending_jump = M::snapshot_copper_pending_jump(&envelope.machine);
    let b_shift = BShiftTail::from_latch(M::snapshot_blitter_b_shift_latch(&envelope.machine));
    let sprite_enable = M::snapshot_sprite_enable_history(&envelope.machine);
    let write = || {
        let bytes = postcard::to_allocvec(&(
            &envelope,
            tail,
            ersy_beam_readback,
            copper_pending_jump,
            b_shift,
            sprite_enable,
            M::snapshot_blitter_interrupt_stage(&envelope.machine),
            M::snapshot_display_gate_delay(&envelope.machine),
            interrupt_history_parts(M::snapshot_interrupt_level_history(&envelope.machine)),
        ))?;
        if envelope.version >= JOYSTICK_TAIL {
            let bytes = postcard::to_extend(&(ide, joysticks), bytes)?;
            if before_v81 {
                return Ok(bytes);
            }
            let bytes = postcard::to_extend(
                &(
                    runtime.machine().pot_charge(),
                    runtime.machine().serial_port(),
                    runtime.machine().cpu_clocks_owed(),
                    runtime.machine().last_cpu_chip_bus_cck(),
                    M::snapshot_denise_shifter_stages(&envelope.machine),
                ),
                bytes,
            )?;
            if layout == Layout::Current {
                let d_hold = M::snapshot_blitter_d_hold(&envelope.machine);
                let extras = (a1000_filter, pcmcia, compact_flash, printer, d_hold);
                return postcard::to_extend(&extras, bytes);
            }
            if let Some(printer) = printer {
                return postcard::to_extend(&(a1000_filter, pcmcia, compact_flash, printer), bytes);
            }
            // An A1000 has no PCMCIA slot, so a save has at most one of these.
            return match (a1000_filter, pcmcia) {
                (Some(history), _) => postcard::to_extend(&history, bytes),
                (None, Some(slot)) => match compact_flash {
                    Some(card) => postcard::to_extend(&(slot, card), bytes),
                    None => postcard::to_extend(&slot, bytes),
                },
                (None, None) => Ok(bytes),
            };
        }
        match ide {
            Some(ide) => postcard::to_extend(&ide, bytes),
            None => Ok(bytes),
        }
    };
    if before_v81 {
        in_body_layout(write)
    } else {
        in_lean_layout(write)
    }
    .map_err(|reason| MachineError::InvalidSnapshot {
        reason: reason.to_string(),
    })
}

/// Encode a runtime's envelope body alone, as version 68 wrote it. Only
/// tests use it, to compare a migrated save with the original bytes it came
/// from.
pub(crate) fn encode_in_v68_layout<M: AmigaMachine>(
    runtime: &AmigaRuntime<M>,
) -> Result<Vec<u8>, MachineError> {
    let bytes = encode(runtime)?;
    let (envelope, _) =
        in_lean_layout(|| postcard::from_bytes::<(SnapshotEnvelopeV68<M>, EnvelopeTail)>(&bytes))
            .map_err(|reason| MachineError::InvalidSnapshot {
            reason: reason.to_string(),
        })?;
    let mut body = in_body_layout(|| postcard::to_allocvec(&envelope)).map_err(|reason| {
        MachineError::InvalidSnapshot {
            reason: reason.to_string(),
        }
    })?;
    // A version this small is one postcard varint byte.
    body[0] = 68;
    Ok(body)
}

/// Decode postcard bytes into a runtime. Validates the version and
/// the model identifier; restores the machine state, the inserted
/// disk image, and the time / counters atomically. Clears the per-
/// frame audio drain buffer and refreshes the RGBA framebuffer so the
/// next `run_until` doesn't replay stale data.
pub(crate) fn decode<M: AmigaMachine>(
    runtime: &mut AmigaRuntime<M>,
    bytes: &[u8],
) -> Result<(), MachineError> {
    // Read the leading version varint before deserializing the versioned
    // machine payload. A schema change can otherwise fail inside postcard
    // before the explicit version check gets a chance to explain it.
    let (version, _) = postcard::take_from_bytes::<u32>(bytes).map_err(|reason| {
        MachineError::InvalidSnapshot {
            reason: reason.to_string(),
        }
    })?;
    if !(66..=SNAPSHOT_VERSION).contains(&version) {
        return Err(MachineError::InvalidSnapshot {
            reason: format!(
                "unsupported snapshot version {version}; expected 66 to {SNAPSHOT_VERSION}"
            ),
        });
    }

    let invalid = |reason: postcard::Error| MachineError::InvalidSnapshot {
        reason: reason.to_string(),
    };
    let mut sprite_enable = None;
    let mut blitter_interrupt = BlitterInterruptStage::default();
    let mut display_gate_delay = None;
    let mut interrupt_history = None;
    let mut ide = None;
    let mut joysticks = ExtraJoysticks::default();
    let mut pot_charge = PotCharge::default();
    let mut serial_port = SerialPort::default();
    let mut cpu_clocks_owed = 0;
    let mut last_cpu_chip_bus_cck = None;
    let mut denise_stages = DeniseShifterStages::default();
    let mut a1000_filter = None;
    let mut pcmcia = None;
    let mut compact_flash: Option<CompactFlashCard> = None;
    let mut printer = PrinterHandshake::default();
    let mut blitter_d_hold = 0;
    let read = || match version {
        SNAPSHOT_VERSION
        | PRINTER_TAIL
        | COMPACT_FLASH_TAIL
        | RAM_CARD_TAIL
        | PCMCIA_TAIL
        | A1000_FILTER_TAIL
        | DENISE_STAGES_TAIL
        | CHIP_BUS_TAIL
        | CLOCKS_OWED_TAIL
        | SERIAL_PORT_TAIL
        | POT_CHARGE_TAIL
        | LEAN_BODY
        | JOYSTICK_TAIL
        | IDE_TAIL
        | INTERRUPT_HISTORY_TAIL => {
            let (
                (envelope, tail, readback, jump, b_shift, history, interrupt, delay, levels),
                rest,
            ) = postcard::take_from_bytes::<(
                SnapshotEnvelopeV68<M>,
                EnvelopeTail,
                Option<[u16; 2]>,
                Option<u8>,
                BShiftTail,
                [bool; 2],
                BlitterInterruptStage,
                u8,
                (u32, u8),
            )>(bytes)?;
            let trailing = match version {
                SNAPSHOT_VERSION | PRINTER_TAIL | COMPACT_FLASH_TAIL | RAM_CARD_TAIL
                | PCMCIA_TAIL | A1000_FILTER_TAIL | DENISE_STAGES_TAIL | CHIP_BUS_TAIL
                | CLOCKS_OWED_TAIL | SERIAL_PORT_TAIL | POT_CHARGE_TAIL | LEAN_BODY
                | JOYSTICK_TAIL => {
                    let ((state, extra), trailing) =
                        postcard::take_from_bytes::<(Option<GayleIdeState>, ExtraJoysticks)>(rest)?;
                    ide = state;
                    joysticks = extra;
                    let mut trailing = trailing;
                    if version >= POT_CHARGE_TAIL {
                        (pot_charge, trailing) = postcard::take_from_bytes(trailing)?;
                    }
                    if version >= SERIAL_PORT_TAIL {
                        (serial_port, trailing) = postcard::take_from_bytes(trailing)?;
                    }
                    if version >= CLOCKS_OWED_TAIL {
                        (cpu_clocks_owed, trailing) = postcard::take_from_bytes(trailing)?;
                    }
                    if version >= CHIP_BUS_TAIL {
                        (last_cpu_chip_bus_cck, trailing) = postcard::take_from_bytes(trailing)?;
                    }
                    if version >= DENISE_STAGES_TAIL {
                        (denise_stages, trailing) = postcard::take_from_bytes(trailing)?;
                    }
                    if version == A1000_FILTER_TAIL {
                        let (history, rest) = postcard::take_from_bytes(trailing)?;
                        a1000_filter = Some(history);
                        trailing = rest;
                    }
                    if version == PCMCIA_TAIL {
                        let (slot, rest) = postcard::take_from_bytes(trailing)?;
                        pcmcia = Some(PcmciaSlotSave {
                            state: slot,
                            // Software always starts reading from the top.
                            id_register: 0,
                            ram_card: None,
                        });
                        trailing = rest;
                    }
                    if matches!(version, RAM_CARD_TAIL | COMPACT_FLASH_TAIL) {
                        let (slot, rest) = postcard::take_from_bytes(trailing)?;
                        pcmcia = Some(slot);
                        trailing = rest;
                    }
                    if version == COMPACT_FLASH_TAIL {
                        let (card, rest) = postcard::take_from_bytes(trailing)?;
                        compact_flash = Some(card);
                        trailing = rest;
                    }
                    if version == PRINTER_TAIL {
                        ((a1000_filter, pcmcia, compact_flash, printer), trailing) =
                            postcard::take_from_bytes(trailing)?;
                    }
                    if version == SNAPSHOT_VERSION {
                        let fitted: Option<PrinterHandshake>;
                        (
                            (a1000_filter, pcmcia, compact_flash, fitted, blitter_d_hold),
                            trailing,
                        ) = postcard::take_from_bytes(trailing)?;
                        printer = fitted.unwrap_or_default();
                    }
                    trailing
                }
                IDE_TAIL => {
                    let (state, trailing) = postcard::take_from_bytes::<GayleIdeState>(rest)?;
                    ide = Some(state);
                    trailing
                }
                _ => &[],
            };
            if !trailing.is_empty() {
                return Err(postcard::Error::DeserializeBadEncoding);
            }
            sprite_enable = Some(history);
            blitter_interrupt = interrupt;
            display_gate_delay = Some(delay);
            interrupt_history = Some(levels);
            Ok((envelope, tail, readback, jump, b_shift))
        }
        DISPLAY_GATE_TAIL => postcard::from_bytes::<(
            SnapshotEnvelopeV68<M>,
            EnvelopeTail,
            Option<[u16; 2]>,
            Option<u8>,
            BShiftTail,
            [bool; 2],
            BlitterInterruptStage,
            u8,
        )>(bytes)
        .map(
            |(envelope, tail, readback, jump, b_shift, history, interrupt, delay)| {
                sprite_enable = Some(history);
                blitter_interrupt = interrupt;
                display_gate_delay = Some(delay);
                (envelope, tail, readback, jump, b_shift)
            },
        ),
        BLITTER_INTERRUPT_TAIL => postcard::from_bytes::<(
            SnapshotEnvelopeV68<M>,
            EnvelopeTail,
            Option<[u16; 2]>,
            Option<u8>,
            BShiftTail,
            [bool; 2],
            BlitterInterruptStage,
        )>(bytes)
        .map(
            |(envelope, tail, readback, jump, b_shift, history, interrupt)| {
                sprite_enable = Some(history);
                blitter_interrupt = interrupt;
                (envelope, tail, readback, jump, b_shift)
            },
        ),
        SPRITE_ENABLE_TAIL => postcard::from_bytes::<(
            SnapshotEnvelopeV68<M>,
            EnvelopeTail,
            Option<[u16; 2]>,
            Option<u8>,
            BShiftTail,
            [bool; 2],
        )>(bytes)
        .map(|(envelope, tail, readback, jump, b_shift, history)| {
            sprite_enable = Some(history);
            (envelope, tail, readback, jump, b_shift)
        }),
        OWN_CELL_TAIL => postcard::from_bytes::<(
            SnapshotEnvelopeV68<M>,
            EnvelopeTail,
            Option<[u16; 2]>,
            Option<u8>,
            BShiftTail,
        )>(bytes),
        B_SHIFT_TAIL => postcard::from_bytes::<(
            SnapshotEnvelopeV68<M>,
            EnvelopeTailV70,
            Option<[u16; 2]>,
            Option<u8>,
            BShiftTail,
        )>(bytes)
        .map(|(envelope, tail, readback, jump, b_shift)| {
            (envelope, tail.into(), readback, jump, b_shift)
        }),
        COPPER_JUMP_TAIL => postcard::from_bytes::<(
            SnapshotEnvelopeV68<M>,
            EnvelopeTailV70,
            Option<[u16; 2]>,
            Option<u8>,
        )>(bytes)
        .map(|(envelope, tail, readback, jump)| {
            (envelope, tail.into(), readback, jump, BShiftTail::default())
        }),
        ERSY_TAIL => {
            postcard::from_bytes::<(SnapshotEnvelopeV68<M>, EnvelopeTailV70, Option<[u16; 2]>)>(
                bytes,
            )
            .map(|(envelope, tail, readback)| {
                (envelope, tail.into(), readback, None, BShiftTail::default())
            })
        }
        IPL_TAIL => postcard::from_bytes::<(SnapshotEnvelopeV68<M>, EnvelopeTailV70)>(bytes)
            .map(|(envelope, tail)| (envelope, tail.into(), None, None, BShiftTail::default())),
        C1_TAIL => postcard::from_bytes::<(SnapshotEnvelopeV68<M>, C1BusSyncV69)>(bytes).map(
            |(envelope, (pending_answer, _))| {
                (
                    envelope,
                    EnvelopeTail {
                        c1_bus_sync: C1BusSync::with_pending_answer(pending_answer),
                        ..EnvelopeTail::default()
                    },
                    None,
                    None,
                    BShiftTail::default(),
                )
            },
        ),
        _ => postcard::from_bytes::<SnapshotEnvelopeV68<M>>(bytes).map(|envelope| {
            (
                envelope,
                EnvelopeTail::default(),
                None,
                None,
                BShiftTail::default(),
            )
        }),
    };
    let (mut envelope, tail, ersy_beam_readback, copper_pending_jump, b_shift) =
        if version >= LEAN_BODY {
            in_lean_layout(read)
        } else {
            in_body_layout(read)
        }
        .map_err(invalid)?;
    M::set_snapshot_c1_bus_sync(&mut envelope.machine, tail.c1_bus_sync);
    M::restore_snapshot_prefetch_interrupt_level(
        &mut envelope.machine,
        tail.prefetch_interrupt_level,
    )
    .map_err(|reason| MachineError::InvalidSnapshot { reason })?;
    if version > B_SHIFT_TAIL {
        M::set_snapshot_paula_ipl_stage(&mut envelope.machine, tail.paula_ipl_stage);
    }
    debug_assert_eq!(envelope.version, version);
    if envelope.config.model() != runtime.model() {
        return Err(MachineError::InvalidSnapshot {
            reason: format!(
                "model mismatch: snapshot was {:?}, runtime is {:?}",
                envelope.config.model(),
                runtime.model()
            ),
        });
    }
    // The configuration's saved form holds the total. The boards are in the
    // machine, and must come to that total.
    let boards = M::snapshot_fast_boards_kb(&envelope.machine);
    if boards.len() > 1 {
        let config = envelope
            .config
            .with_fast_boards(&boards)
            .map_err(|reason| MachineError::InvalidSnapshot {
                reason: format!("invalid Amiga configuration: {reason}"),
            })?;
        if config.ram() != envelope.config.ram() {
            return Err(MachineError::InvalidSnapshot {
                reason: format!(
                    "fast RAM mismatch: the boards hold {boards:?} KiB, the configuration says {}",
                    envelope.config.ram().fast_kb
                ),
            });
        }
        envelope.config = config;
    }
    if let Err(error) = crate::runtime::validate_config(envelope.config, runtime.model().chipset())
    {
        return Err(MachineError::InvalidSnapshot {
            reason: format!("invalid Amiga configuration: {error}"),
        });
    }
    let mut persisted_adfs = Vec::new();
    for (unit, bytes) in envelope.floppy_bytes.iter().enumerate() {
        let writable = envelope.floppy_writable[unit];
        let Some(bytes) = bytes else {
            if writable {
                return Err(MachineError::InvalidSnapshot {
                    reason: format!("empty DF{unit} cannot be marked writable"),
                });
            }
            continue;
        };
        let adf = emu198x_peripheral_commodore_amiga_floppy::Adf::from_bytes(bytes.clone())
            .map_err(|reason| MachineError::InvalidSnapshot {
                reason: format!("invalid persisted DF{unit} image: {reason}"),
            })?;
        persisted_adfs.push((unit, adf, writable));
    }

    // Restore into a fresh candidate. A failed nested-state validation must
    // not pass through the live machine: machine diagnostics and watch state
    // are intentionally outside the persisted snapshot.
    if version == 66 {
        M::migrate_v66_snapshot(&mut envelope.machine, envelope.config);
    }
    if version <= 67 {
        M::migrate_v67_snapshot(&mut envelope.machine, envelope.config);
    }
    if version <= B_SHIFT_TAIL {
        M::settle_snapshot_paula_ipl_stage(&mut envelope.machine);
    }
    M::restore_snapshot_ersy_beam_readback(&mut envelope.machine, ersy_beam_readback);
    M::restore_snapshot_copper_pending_jump(&mut envelope.machine, copper_pending_jump)
        .map_err(|reason| MachineError::InvalidSnapshot { reason })?;
    M::restore_snapshot_blitter_b_shift_latch(&mut envelope.machine, b_shift.latch());
    M::restore_snapshot_blitter_d_hold(&mut envelope.machine, blitter_d_hold);
    M::restore_snapshot_sprite_enable_history(&mut envelope.machine, sprite_enable);
    M::restore_snapshot_display_gate_delay(&mut envelope.machine, display_gate_delay)
        .map_err(|reason| MachineError::InvalidSnapshot { reason })?;
    M::set_snapshot_blitter_interrupt_stage(&mut envelope.machine, blitter_interrupt);
    M::restore_snapshot_denise_shifter_stages(&mut envelope.machine, denise_stages);
    if let Some((levels, lookback)) = interrupt_history {
        let history = InterruptLevelHistory::new(levels, lookback)
            .map_err(|reason| MachineError::InvalidSnapshot { reason })?;
        M::restore_snapshot_interrupt_level_history(&mut envelope.machine, history);
    }
    let mut candidate_machine = M::build(runtime.firmware_rom(), envelope.config);
    candidate_machine
        .restore_snapshot_state(envelope.machine)
        .map_err(|reason| MachineError::InvalidSnapshot {
            reason: format!("machine state does not match Amiga configuration: {reason}"),
        })?;
    if let Some(ide) = ide {
        candidate_machine
            .restore_ide_snapshot(ide)
            .map_err(|reason| MachineError::InvalidSnapshot { reason })?;
    }
    if let Some(slot) = pcmcia {
        if slot.ram_card.as_ref().is_some_and(|card| !card.is_valid()) {
            return Err(MachineError::InvalidSnapshot {
                reason: InvalidRamCardSize.to_string(),
            });
        }
        candidate_machine
            .restore_pcmcia_slot(slot)
            .map_err(|reason| MachineError::InvalidSnapshot { reason })?;
    }
    if let Some(card) = compact_flash {
        if !card.is_valid() {
            return Err(MachineError::InvalidSnapshot {
                reason: "the CompactFlash card in the save is not one that can exist".into(),
            });
        }
        candidate_machine
            .insert_compact_flash(card)
            .map_err(|reason| MachineError::InvalidSnapshot { reason })?;
    }
    candidate_machine.restore_extra_joysticks(joysticks);
    candidate_machine.restore_pot_charge(pot_charge);
    candidate_machine.restore_serial_port(serial_port);
    candidate_machine.restore_cpu_clocks_owed(cpu_clocks_owed);
    candidate_machine
        .restore_last_cpu_chip_bus_cck(last_cpu_chip_bus_cck)
        .map_err(|reason| MachineError::InvalidSnapshot { reason })?;
    let expected_framebuffer_pixels =
        (M::CHIPSET_FB_WIDTH as usize).saturating_mul(M::CHIPSET_FB_HEIGHT as usize);
    validate_framebuffer_pixels(
        candidate_machine.chipset_framebuffer().len(),
        expected_framebuffer_pixels,
    )?;
    if let Err(reason) = candidate_machine.validate_configuration(envelope.config) {
        return Err(MachineError::InvalidSnapshot {
            reason: format!("machine state does not match Amiga configuration: {reason}"),
        });
    }
    let tick_hz = candidate_machine.cck_hz().saturating_mul(2);
    if tick_hz == 0 || envelope.audio_sample_accumulator >= tick_hz {
        return Err(MachineError::InvalidSnapshot {
            reason: format!(
                "audio sample accumulator {} is outside canonical range 0..{tick_hz}",
                envelope.audio_sample_accumulator
            ),
        });
    }

    let audio_resampler = emu198x_shell::audio::band_limited::BandLimitedStereo::from_history(
        &envelope.audio_resampler,
    )
    .ok_or_else(|| MachineError::InvalidSnapshot {
        reason: "invalid band-limited audio history".into(),
    })?;
    if envelope.audio_led_history >> emu198x_shell::audio::band_limited::DELAY != 0 {
        return Err(MachineError::InvalidSnapshot {
            reason: "invalid delayed audio LED history".into(),
        });
    }
    let audio_filter = crate::audio_filter::AmigaAudioFilter::from_history(
        envelope.config.model(),
        envelope.audio_filter_history,
        a1000_filter,
    )
    .ok_or_else(|| MachineError::InvalidSnapshot {
        reason: "invalid audio filter history".into(),
    })?;

    for (unit, adf, writable) in persisted_adfs {
        if !candidate_machine.reattach_floppy(unit, adf, writable) {
            return Err(MachineError::InvalidSnapshot {
                reason: format!("DF{unit} image persisted for a drive that is not fitted"),
            });
        }
    }

    // Every fallible parse and configuration check has completed. Commit the
    // candidate and its infallible runtime metadata as one restore operation.
    runtime.replace_machine(candidate_machine);
    runtime.restore_printer(printer);
    runtime.set_config(envelope.config);
    runtime.set_time(envelope.time);
    for (unit, bytes) in envelope.floppy_bytes.into_iter().enumerate() {
        runtime.set_floppy_media(unit, bytes, envelope.floppy_writable[unit]);
    }
    runtime.set_frame_count(envelope.frame_count);
    runtime.set_non_black_pixels(envelope.non_black_pixels);
    runtime.set_non_white_pixels(envelope.non_white_pixels);
    runtime.set_first_active_row(envelope.first_active_row);
    runtime.set_audio_sample_accumulator(envelope.audio_sample_accumulator);
    runtime.clear_audio_buffer();
    runtime.restore_audio_signal(audio_resampler, envelope.audio_led_history, audio_filter);
    runtime.refresh_rgba_framebuffer();
    runtime.clear_cpu_trace_after_restore();
    Ok(())
}

fn validate_framebuffer_pixels(actual: usize, expected: usize) -> Result<(), MachineError> {
    if actual != expected {
        return Err(MachineError::InvalidSnapshot {
            reason: format!("chipset framebuffer has {actual} pixels; expected exactly {expected}"),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use common_commodore_amiga::driver::AmigaDriver;

    /// Decode the body and version-70 prefix of an encoded runtime.
    fn open_envelope(bytes: &[u8]) -> (SnapshotEnvelopeV68<AmigaOcs>, EnvelopeTail) {
        in_lean_layout(|| postcard::from_bytes(bytes)).expect("decode internal envelope")
    }

    /// The tail a version 70 to 73 save of the same machine carried.
    fn v70_tail(tail: EnvelopeTail) -> EnvelopeTailV70 {
        EnvelopeTailV70 {
            prefetch_interrupt_level: tail.prefetch_interrupt_level,
            ..EnvelopeTailV70::default()
        }
    }

    /// Re-encode an envelope the way `encode` writes the current version.
    fn seal_envelope(
        envelope: &SnapshotEnvelopeV68<AmigaOcs>,
        tail: EnvelopeTail,
        copper_pending_jump: Option<u8>,
    ) -> Vec<u8> {
        in_lean_layout(|| {
            postcard::to_allocvec(&(
                envelope,
                tail,
                Option::<[u16; 2]>::None,
                copper_pending_jump,
                BShiftTail::default(),
                [false; 2],
                BlitterInterruptStage::default(),
                0_u8,
                (0_u32, 0_u8),
                (
                    Option::<GayleIdeState>::None,
                    ExtraJoysticks::default(),
                    (
                        PotCharge::default(),
                        SerialPort::default(),
                        0_i32,
                        Option::<u64>::None,
                        DeniseShifterStages::default(),
                    ),
                    (
                        Option::<crate::audio_filter::A1000FilterHistory>::None,
                        Option::<PcmciaSlotSave>::None,
                        Option::<CompactFlashCard>::None,
                        Option::<PrinterHandshake>::None,
                        0_u16,
                    ),
                ),
            ))
        })
        .expect("encode internal envelope")
    }
    use emu198x_commodore_agnus_ocs::{DmaTransfer, DmaTransferTarget};
    use emu198x_peripheral_commodore_amiga_floppy::{Adf, DD};
    use machine_commodore_amiga_a500_rev5_pal::AmigaA500Rev5 as AmigaOcs;
    use motorola_68000::CpuModel;

    use super::*;
    use crate::{AmigaA500PlusPalRuntime, AmigaA1200PalRuntime, AmigaLiveAccess, Model};

    #[test]
    fn extra_joysticks_survive_a_save_and_the_adapter_survives_a_reset() {
        use common_commodore_amiga::rtc::Msm6242Rtc;
        use emu198x_shell::{InputEvent, MachineCore, ResetKind};

        fn press(runtime: &mut AmigaA500PlusPalRuntime, port: u8, name: &'static str, on: bool) {
            let event = InputEvent::Button {
                port,
                name: name.into(),
                pressed: on,
            };
            crate::input::apply_input_event(runtime.machine_mut(), &event);
        }
        /// Its clock counts the machine's time, not the host's, so a second
        /// that passes during the test changes nothing.
        fn blank() -> AmigaA500PlusPalRuntime {
            let mut runtime = AmigaA500PlusPalRuntime::blank();
            *runtime.machine_mut().rtc_mut() = Msm6242Rtc::with_unix_seconds(0);
            runtime
        }
        let mut source = blank();
        press(&mut source, 3, "up", true);
        assert_eq!(
            encode(&source).expect("encode"),
            encode(&blank()).expect("encode"),
            "with no adapter, port 3 is dropped"
        );

        source.set_parallel_joysticks(true);
        press(&mut source, 1, "left", true);
        press(&mut source, 1, "fire", true);
        press(&mut source, 3, "up", true);
        press(&mut source, 4, "fire", true);
        let saved = encode(&source).expect("encode");
        assert_eq!(saved[0], SNAPSHOT_VERSION as u8);
        let mut restored = blank();
        decode(&mut restored, &saved).expect("restore");
        assert_eq!(encode(&restored).expect("encode again"), saved);

        // The restored machine knows what is still held.
        for runtime in [&mut source, &mut restored] {
            press(runtime, 1, "fire", false);
            press(runtime, 3, "up", false);
        }
        assert_eq!(
            encode(&restored).expect("encode"),
            encode(&source).expect("encode")
        );

        source.reset(ResetKind::Hard);
        assert!(source.parallel_joysticks_fitted());

        // A save without the adapter restores a machine without it.
        let plain = encode(&blank()).expect("encode");
        decode(&mut source, &plain).expect("restore");
        assert!(!source.parallel_joysticks_fitted());
    }

    #[test]
    fn empty_controller_ports_survive_a_reset_and_a_saved_state() {
        use crate::AmigaA500PlusPalRuntime;
        use emu198x_shell::{MachineCore, ResetKind};

        let mut source = AmigaA500PlusPalRuntime::blank();
        assert!(!source.controller_ports_empty());
        source.set_controller_ports_empty(true);
        source.reset(ResetKind::Hard);
        assert!(source.controller_ports_empty());

        let saved = encode(&source).expect("encode");
        let mut restored = AmigaA500PlusPalRuntime::blank();
        decode(&mut restored, &saved).expect("restore");
        assert_eq!(
            restored.machine().pot_charge(),
            source.machine().pot_charge()
        );
        assert!(restored.controller_ports_empty());

        // Older saves could not say, so the ports are taken to be in use.
        let old = encode_in_v78_layout(&source).expect("encode");
        decode(&mut restored, &old).expect("restore");
        assert!(!restored.controller_ports_empty());
    }

    #[test]
    fn an_a1200_restored_mid_instruction_keeps_its_clocks() {
        let mut source = AmigaA1200PalRuntime::blank();
        while source.machine().cpu_clocks_owed() <= 0 {
            source.machine_mut().tick();
        }
        let saved = encode(&source).expect("encode");
        let mut restored = AmigaA1200PalRuntime::blank();
        decode(&mut restored, &saved).expect("restore");
        assert_eq!(
            restored.machine().cpu_clocks_owed(),
            source.machine().cpu_clocks_owed()
        );
        for _ in 0..1000 {
            source.machine_mut().tick();
            restored.machine_mut().tick();
            assert_eq!(
                restored.machine().cpu_clocks_owed(),
                source.machine().cpu_clocks_owed()
            );
        }
    }

    #[test]
    fn an_a1200_restored_between_chip_bus_cycles_keeps_its_gap() {
        // move.l d0,$1000.w; bra.s back to it: writes reach chip RAM even while
        // the ROM covers it.
        let mut rom = vec![0; 512 * 1024];
        rom[..14].copy_from_slice(&[
            0, 0, 0x80, 0, 0, 0xF8, 0, 8, 0x21, 0xC0, 0x10, 0, 0x60, 0xFA,
        ]);
        let machine =
            || AmigaA1200PalRuntime::new(crate::Model::A1200AgaPal, rom.clone()).expect("A1200");
        let mut source = machine();
        for _ in 0..10_000 {
            source.machine_mut().tick();
            if source.machine().last_cpu_chip_bus_cck().is_some() {
                break;
            }
        }
        assert!(source.machine().last_cpu_chip_bus_cck().is_some());
        let saved = encode(&source).expect("encode");
        let mut restored = machine();
        decode(&mut restored, &saved).expect("restore");
        for _ in 0..1000 {
            assert_eq!(
                restored.machine().last_cpu_chip_bus_cck(),
                source.machine().last_cpu_chip_bus_cck()
            );
            source.machine_mut().tick();
            restored.machine_mut().tick();
        }

        // Version 84 ended before this field, and opens the next CCK.
        // Version 86 adds Denise's stages after it.
        let stages = postcard::to_allocvec(&DeniseShifterStages::default()).expect("encode stages");
        let field = postcard::to_allocvec(&source.machine().last_cpu_chip_bus_cck())
            .expect("encode field")
            .len()
            + stages.len();
        let mut old = encode_before_v92(&source).expect("encode");
        old.truncate(old.len() - field);
        old[0] = CLOCKS_OWED_TAIL as u8;
        decode(&mut restored, &old).expect("restore version 84");
        assert_eq!(restored.machine().last_cpu_chip_bus_cck(), None);
        assert_eq!(
            restored.machine().cpu_clocks_owed(),
            source.machine().cpu_clocks_owed()
        );

        // A cycle later than the clock can't have happened.
        let mut future = encode_before_v92(&source).expect("encode");
        future.truncate(future.len() - field);
        future.extend(postcard::to_allocvec(&Some(u64::MAX)).expect("encode field"));
        future.extend(stages);
        assert!(decode(&mut restored, &future).is_err());
    }

    #[test]
    fn a_scroll_and_a_dropped_word_in_denise_survive_a_saved_state() {
        use crate::AmigaA500Rev6APalRuntime;

        let stages = (Some((0x55, 2)), (1, 2));
        let mut source = AmigaA500Rev6APalRuntime::blank();
        let mut state = source.machine().snapshot_state();
        state.restore_denise_shifter_stages(stages);
        source
            .machine_mut()
            .restore_snapshot_state(state)
            .expect("install");
        let saved = encode(&source).expect("encode");
        let mut restored = AmigaA500Rev6APalRuntime::blank();
        let now = |runtime: &AmigaA500Rev6APalRuntime| {
            runtime.machine().snapshot_state().denise_shifter_stages()
        };
        decode(&mut restored, &saved).expect("restore");
        assert_eq!(now(&restored), stages);

        // Version 85 is version 86 without them.
        let mut saved = encode_before_v92(&source).expect("encode");
        let tail = postcard::to_allocvec(&stages).expect("encode");
        saved.truncate(saved.len() - tail.len());
        saved[0] = CHIP_BUS_TAIL as u8;
        decode(&mut restored, &saved).expect("restore a version 85 save");
        assert_eq!(now(&restored), DeniseShifterStages::default());
    }

    #[test]
    fn the_blitters_last_word_survives_a_saved_state() {
        fn check<M: AmigaMachine>(
            mut source: AmigaRuntime<M>,
            mut restored: AmigaRuntime<M>,
            old: u8,
        ) {
            let mut state = source.machine().snapshot_state();
            M::restore_snapshot_blitter_d_hold(&mut state, 0x1234);
            source
                .machine_mut()
                .restore_snapshot_state(state)
                .expect("install");
            let held = |runtime: &AmigaRuntime<M>| {
                M::snapshot_blitter_d_hold(&runtime.machine().snapshot_state())
            };
            let saved = encode(&source).expect("encode");
            assert_eq!(saved[0], SNAPSHOT_VERSION as u8);
            decode(&mut restored, &saved).expect("restore");
            assert_eq!(held(&restored), 0x1234);
            assert_eq!(encode(&restored).expect("encode again"), saved);

            // A save from before this field takes zero, and keeps the rest.
            let saved = encode_before_v92(&source).expect("encode");
            assert_eq!(saved[0], old);
            decode(&mut restored, &saved).expect("restore an older save");
            assert_eq!(held(&restored), 0);
            assert_eq!(encode_before_v92(&restored).expect("encode"), saved);
        }
        check(
            crate::AmigaA500Rev5PalRuntime::blank(),
            crate::AmigaA500Rev5PalRuntime::blank(),
            86,
        );
        check(
            crate::AmigaA1000PalRuntime::blank(),
            crate::AmigaA1000PalRuntime::blank(),
            87,
        );
        check(
            AmigaA1200PalRuntime::blank(),
            AmigaA1200PalRuntime::blank(),
            86,
        );
    }

    #[test]
    fn a_word_on_the_serial_port_survives_a_saved_state() {
        use crate::AmigaA500PlusPalRuntime;

        let mut source = AmigaA500PlusPalRuntime::blank();
        let paula = source.machine_mut().paula_mut();
        paula.write_serper(371);
        paula.write_serdat(0x0141);
        paula.tick_serial_cck();
        let saved = encode(&source).expect("encode");
        let mut restored = AmigaA500PlusPalRuntime::blank();
        decode(&mut restored, &saved).expect("restore");
        assert_ne!(restored.machine().serial_port(), SerialPort::default());
        assert_eq!(
            restored.machine().serial_port(),
            source.machine().serial_port()
        );

        // Version 82 is version 86 without the port, the CPU's state and
        // Denise's stages.
        let mut saved = encode_before_v92(&source).expect("encode");
        let port = postcard::to_allocvec(&(
            source.machine().serial_port(),
            source.machine().cpu_clocks_owed(),
            source.machine().last_cpu_chip_bus_cck(),
            DeniseShifterStages::default(),
        ))
        .expect("encode");
        saved.truncate(saved.len() - port.len());
        saved[0] = POT_CHARGE_TAIL as u8;
        decode(&mut restored, &saved).expect("restore a version 82 save");
        assert_eq!(restored.machine().serial_port(), SerialPort::default());
        assert_eq!(
            restored.machine().pot_charge(),
            source.machine().pot_charge()
        );
    }

    #[test]
    fn mounted_pal_a1200_hdf_survives_reset_and_restores_on_a_fresh_machine() {
        use crate::AmigaRuntimeKind;
        use emu198x_shell::{MachineCore, ResetKind};

        let mut runtime = AmigaRuntimeKind::blank(Model::A1200AgaPal);
        let old_state = runtime.snapshot().expect("unmounted snapshot");
        assert_eq!(old_state[0], SNAPSHOT_VERSION as u8);
        runtime
            .mount_read_only_hdf(vec![0; 2 * 1024 * 1024])
            .expect("valid HDF size");
        runtime.reset(ResetKind::Hard);
        let saved = runtime.snapshot().expect("mounted snapshot");
        assert_eq!(saved[0], SNAPSHOT_VERSION as u8);

        let mut restored = AmigaRuntimeKind::blank(Model::A1200AgaPal);
        restored.restore(&saved).expect("restore mounted disk");
        assert_eq!(restored.snapshot().expect("resave"), saved);
        assert!(restored.export_media("ide-0", "hdf").is_err());
        restored
            .restore(&old_state)
            .expect("restore legacy no-disk state");
        assert_eq!(restored.snapshot().expect("legacy layout"), old_state);
    }

    #[test]
    fn hdf_snapshot_restores_committed_sectors_and_a_partial_ata_write() {
        use crate::AmigaRuntimeKind;
        use emu198x_shell::{MachineCore, ResetKind};

        const DATA: u32 = 0x00da_0000;
        const SECTOR: u32 = 0x00da_000c;
        const STATUS: u32 = 0x00da_001c;

        let mut source = AmigaRuntimeKind::blank(Model::A1200AgaPal);
        source
            .mount_writable_hdf(vec![0; 2 * 1024 * 1024])
            .expect("mount");
        let AmigaRuntimeKind::AgaPal(source) = &mut source else {
            unreachable!("PAL A1200");
        };
        source.machine_mut().poke_byte(STATUS, 0x30);
        source.tick_traced();
        for _ in 0..256 {
            source.machine_mut().poke_word(DATA, 0x1234);
        }
        source.tick_traced();
        source.machine_mut().poke_byte(0x00da_0008, 1);
        source.machine_mut().poke_byte(SECTOR, 2);
        source.machine_mut().poke_byte(STATUS, 0x30);
        source.tick_traced();
        source.machine_mut().poke_word(DATA, 0xabcd);
        assert!(source.export_media("ide-0", "hdf").is_err());
        let saved = source.snapshot().expect("partial write snapshot");

        let mut restored = AmigaA1200PalRuntime::blank();
        let unmounted = restored.snapshot().expect("empty drive");
        assert!(restored.restore(&saved[..saved.len() - 1]).is_err());
        assert_eq!(
            restored.snapshot().expect("failed restore is atomic"),
            unmounted
        );
        restored.restore(&saved).expect("restore partial ATA write");
        assert_eq!(restored.snapshot().expect("resave partial write"), saved);
        for _ in 1..256 {
            restored.machine_mut().poke_word(DATA, 0x5678);
        }
        assert!(restored.export_media("ide-0", "hdf").is_err());
        restored.tick_traced();
        restored.reset(ResetKind::Hard);
        let bytes = restored
            .export_media("ide-0", "hdf")
            .expect("completed image");
        assert_eq!(&bytes[..512], &[0x12, 0x34].repeat(256));
        assert_eq!(&bytes[512..516], &[0xab, 0xcd, 0x56, 0x78]);
        assert_eq!(&bytes[516..1024], &[0x56, 0x78].repeat(254));
        assert!(restored.export_media("floppy-0", "hdf").is_err());
        assert!(restored.export_media("ide-0", "adf").is_err());
    }

    #[test]
    fn all_denise_variants_restore_pending_strobe_and_half_cck_counter_commit() {
        use common_commodore_amiga::denise::Denise;
        use common_commodore_amiga::denise_chip::DeniseChip;
        use common_commodore_amiga::denise_counter::DeniseStrobe;

        fn check<C: DeniseChip>(enhanced: bool) {
            let mut original = Denise::<C>::new();
            for _ in 0..64 {
                original.begin_counter_output_tick();
                original.end_counter_output_tick();
            }
            original.service_timing_strobe(DeniseStrobe::Equalisation);
            for position in [64, 65, 66, 67, if enhanced { 2 } else { 68 }] {
                let bytes = postcard::to_allocvec(&original).expect("encode Denise stages");
                let mut restored: Denise<C> =
                    postcard::from_bytes(&bytes).expect("decode Denise stages");
                restored
                    .validate_pending_bitplane_dma()
                    .expect("valid stages");
                assert_eq!(original.begin_counter_output_tick(), position);
                assert_eq!(restored.begin_counter_output_tick(), position);
                original.end_counter_output_tick();
                restored.end_counter_output_tick();
                assert_eq!(
                    original.board_pipeline_diagnostic_snapshot(),
                    restored.board_pipeline_diagnostic_snapshot()
                );
                assert_eq!(
                    postcard::to_allocvec(&original).expect("encode resumed Denise"),
                    postcard::to_allocvec(&restored).expect("encode restored Denise")
                );
            }
        }
        check::<emu198x_commodore_denise_ocs::DeniseOcs>(false);
        check::<common_commodore_amiga_ecs::DeniseEcs>(true);
        check::<emu198x_commodore_denise_aga::DeniseAga>(true);
    }

    #[test]
    fn restore_rejects_unexecutable_dma_states_without_mutating_runtime() {
        fn reject<M: AmigaMachine + AmigaDriver + AmigaLiveAccess>(
            mut source: AmigaRuntime<M>,
            mut target: AmigaRuntime<M>,
            channel: u8,
        ) {
            assert!(
                source
                    .machine_mut()
                    .agnus_mut()
                    .admit_dma_transfer(DmaTransfer {
                        target: if channel == 1 {
                            DmaTransferTarget::Strobe(
                                emu198x_commodore_agnus_ocs::DmaStrobe::Horizontal,
                            )
                        } else {
                            DmaTransferTarget::Audio {
                                channel,
                                reload: false,
                            }
                        },
                        address: 0x1000,
                    })
            );
            if channel == 1 {
                assert!(source.machine_mut().agnus_mut().begin_dma_cck().is_none());
            }
            let forged = encode(&source).expect("encode nested DMA target");
            if channel == 0 {
                decode(&mut target, &forged).expect("audio now has a connected live adapter");
                for _ in 0..100 {
                    source.tick_traced();
                    target.tick_traced();
                }
                assert_eq!(
                    encode(&source).expect("encode serviced audio"),
                    encode(&target).expect("encode replayed audio")
                );
                return;
            }
            for _ in 0..100 {
                target.tick_traced();
            }
            let before = encode(&target).expect("encode target before rejected DMA state");
            let error =
                decode(&mut target, &forged).expect_err("malformed DMA target must be rejected");
            assert!(matches!(error, MachineError::InvalidSnapshot { .. }));
            if channel == 1 {
                assert!(matches!(&error, MachineError::InvalidSnapshot { reason }
                    if reason == "machine state does not match Amiga configuration: saved DMA service has not retired"));
            }
            assert_eq!(
                encode(&target).expect("encode target after rejected DMA state"),
                before
            );
        }
        for channel in [0, 1, 4] {
            reject(
                crate::AmigaA500Rev5PalRuntime::blank_with_config(Model::A500OcsPal.config())
                    .expect("matching fixed owner"),
                crate::AmigaA500Rev5PalRuntime::blank_with_config(Model::A500OcsPal.config())
                    .expect("matching fixed owner"),
                channel,
            );
            reject(
                AmigaA500PlusPalRuntime::blank(),
                AmigaA500PlusPalRuntime::blank(),
                channel,
            );
            reject(
                AmigaA1200PalRuntime::blank(),
                AmigaA1200PalRuntime::blank(),
                channel,
            );
        }
    }

    #[test]
    fn restore_between_a_c1_access_and_its_answer_matches_an_uninterrupted_run() {
        // A C1-synchronised access is answered on the next tick
        // (amiga-cpu-bus-cycles-sync-to-c1.md). The answer travels in the
        // envelope.
        let config = Model::A500OcsPal.config();
        let mut original = crate::AmigaA500Rev5PalRuntime::blank_with_config(config)
            .expect("matching fixed owner");
        let pending = (0..10_000).any(|_| {
            original.tick_traced();
            original.machine().c1_bus_sync().answer_pending()
        });
        assert!(pending, "the guest makes a C1-synchronised access");
        let saved = encode(&original).expect("encode between access and answer");
        let (_, tail) = open_envelope(&saved);
        assert!(
            tail.c1_bus_sync.answer_pending(),
            "the envelope carries the answer"
        );

        let mut restored = crate::AmigaA500Rev5PalRuntime::blank_with_config(config)
            .expect("matching fixed owner");
        decode(&mut restored, &saved).expect("restore between access and answer");
        for _ in 0..2_000 {
            original.tick_traced();
            restored.tick_traced();
        }
        assert!(
            encode(&restored).expect("encode restored")
                == encode(&original).expect("encode original"),
            "the restored machine diverged from the uninterrupted one"
        );
    }

    #[test]
    fn the_interrupt_latch_and_paula_stage_travel_in_the_tail() {
        // Version 70 carries the 68000's prefetch interrupt latch and Paula's
        // IPL stage after the body (motorola-68000-interrupt-sample-point.md).
        let config = Model::A500OcsPal.config();
        let source = crate::AmigaA500Rev5PalRuntime::blank_with_config(config)
            .expect("matching fixed owner");
        let (envelope, mut tail) = open_envelope(&encode(&source).expect("encode source"));
        let mut in_flight = PaulaIplStage::settled(2);
        in_flight.end_system_tick(5);
        tail.prefetch_interrupt_level = Some(6);
        tail.paula_ipl_stage = in_flight;
        let saved = seal_envelope(&envelope, tail, None);

        let mut restored = crate::AmigaA500Rev5PalRuntime::blank_with_config(config)
            .expect("matching fixed owner");
        decode(&mut restored, &saved).expect("restore a latched level and a stage in flight");
        let (_, resaved) = open_envelope(&encode(&restored).expect("encode restored"));
        assert_eq!(resaved, tail, "the latch and the stage survive a restore");

        tail.prefetch_interrupt_level = Some(8);
        let forged = seal_envelope(&envelope, tail, None);
        let mut target = crate::AmigaA500Rev5PalRuntime::blank_with_config(config)
            .expect("matching fixed owner");
        assert!(
            matches!(
                decode(&mut target, &forged),
                Err(MachineError::InvalidSnapshot { .. })
            ),
            "a latched level must fit in three bits"
        );
    }

    #[test]
    fn a_v73_save_keeps_its_pending_answer_and_settles_the_paula_stage() {
        // Version 73 also held the previous cell's DMA occupancy and four
        // Paula levels with a write hold.
        let config = Model::A500OcsPal.config();
        let blank = || {
            crate::AmigaA500Rev5PalRuntime::blank_with_config(config).expect("matching fixed owner")
        };
        let mut source = blank();
        let pending = (0..10_000).any(|_| {
            source.tick_traced();
            source.machine().c1_bus_sync().answer_pending()
        });
        assert!(pending, "the guest makes a C1-synchronised access");
        let (mut envelope, tail) = open_envelope(&encode(&source).expect("encode source"));
        envelope.version = B_SHIFT_TAIL;
        let answer = BusStatus::Ready(0x1234);
        let old_tail = EnvelopeTailV70 {
            c1_bus_sync: (Some(answer), Some((7, true))),
            prefetch_interrupt_level: tail.prefetch_interrupt_level,
            paula_ipl_stage: (0o5555, 3),
        };
        let v73 = in_body_layout(|| {
            postcard::to_allocvec(&(
                &envelope,
                old_tail,
                Option::<[u16; 2]>::None,
                Option::<u8>::None,
                BShiftTail::default(),
            ))
        })
        .expect("encode v73");

        let mut restored = blank();
        decode(&mut restored, &v73).expect("restore v73");
        let (_, migrated) = open_envelope(&encode(&restored).expect("encode restored"));
        assert_eq!(
            migrated.c1_bus_sync,
            C1BusSync::with_pending_answer(Some(answer))
        );
        let level = restored.machine().paula().compute_ipl();
        assert_eq!(migrated.paula_ipl_stage, PaulaIplStage::settled(level));
    }

    #[test]
    fn the_sprite_enable_history_survives_and_seeds_from_dmacon_in_v74() {
        let config = Model::A500OcsPal.config();
        let blank = || {
            crate::AmigaA500Rev5PalRuntime::blank_with_config(config).expect("matching fixed owner")
        };
        let history = |runtime: &crate::AmigaA500Rev5PalRuntime| {
            runtime.machine().snapshot_state().sprite_enable_history()
        };
        // Stop in the CCK after DMACON switches sprites on, where the two
        // remembered settings differ.
        let mut source = blank();
        source.machine_mut().poke_word(0x00df_f096, 0x8220);
        let split = (0..8).any(|_| {
            source.tick_traced();
            history(&source) == [false, true]
        });
        assert!(split, "one remembered CCK is before the write, one after");

        let saved = encode(&source).expect("encode source");
        let mut restored = blank();
        decode(&mut restored, &saved).expect("restore the current version");
        assert_eq!(history(&restored), [false, true]);

        let (mut envelope, tail) = open_envelope(&saved);
        envelope.version = OWN_CELL_TAIL;
        let v74 = in_body_layout(|| {
            postcard::to_allocvec(&(
                &envelope,
                tail,
                Option::<[u16; 2]>::None,
                Option::<u8>::None,
                BShiftTail::default(),
            ))
        })
        .expect("encode v74");
        decode(&mut restored, &v74).expect("restore v74");
        assert_eq!(history(&restored), [true, true], "the current setting");
    }

    #[test]
    fn a_blitter_interrupt_in_flight_survives_restore_and_v75_has_none() {
        let config = Model::A500OcsPal.config();
        let blank = || {
            crate::AmigaA500Rev5PalRuntime::blank_with_config(config).expect("matching fixed owner")
        };
        let stage = |runtime: &crate::AmigaA500Rev5PalRuntime| {
            runtime.machine().snapshot_state().blitter_interrupt_stage()
        };
        let none = BlitterInterruptStage::default();
        // A one-word blit with no channels.
        let mut source = blank();
        for (register, value) in [(0x40, 0), (0x42, 0), (0x96, 0x8240), (0x58, 0x0041)] {
            source
                .machine_mut()
                .poke_word(0x00df_f000 + register, value);
        }
        let in_flight = (0..64).any(|_| {
            source.tick_traced();
            stage(&source) != none
        });
        assert!(in_flight, "the blit finishes");

        let saved = encode(&source).expect("encode source");
        let mut restored = blank();
        decode(&mut restored, &saved).expect("restore v76");
        assert_eq!(stage(&restored), stage(&source));

        let (mut envelope, tail) = open_envelope(&saved);
        envelope.version = SPRITE_ENABLE_TAIL;
        let v75 = in_body_layout(|| {
            postcard::to_allocvec(&(
                &envelope,
                tail,
                Option::<[u16; 2]>::None,
                Option::<u8>::None,
                BShiftTail::default(),
                [true, false],
            ))
        })
        .expect("encode v75");
        decode(&mut restored, &v75).expect("restore v75");
        assert_eq!(stage(&restored), none);
        assert_eq!(
            restored.machine().snapshot_state().sprite_enable_history(),
            [true, false]
        );
    }

    #[test]
    fn the_interrupt_level_history_survives_and_v77_restores_an_empty_one() {
        let history = |runtime: &AmigaA500PlusPalRuntime| {
            runtime.machine().snapshot_state().interrupt_level_history()
        };
        let source = AmigaA500PlusPalRuntime::blank();
        let saved = encode(&source).expect("encode source");
        let (envelope, tail): (
            SnapshotEnvelopeV68<machine_commodore_amiga_a500_plus_pal::AmigaA500Plus>,
            EnvelopeTail,
        ) = in_lean_layout(|| postcard::from_bytes(&saved)).expect("decode internal envelope");
        let seal = |version: u32, levels: Option<(u32, u8)>| {
            let mut envelope = in_body_layout(|| {
                postcard::from_bytes::<
                    SnapshotEnvelopeV68<machine_commodore_amiga_a500_plus_pal::AmigaA500Plus>,
                >(&postcard::to_allocvec(&envelope).expect("copy"))
            })
            .expect("copy envelope");
            envelope.version = version;
            let head = (
                &envelope,
                tail,
                Option::<[u16; 2]>::None,
                Option::<u8>::None,
                BShiftTail::default(),
                [false; 2],
                BlitterInterruptStage::default(),
                0_u8,
            );
            in_body_layout(|| match levels {
                Some(levels) => postcard::to_allocvec(&(
                    head.0, head.1, head.2, head.3, head.4, head.5, head.6, head.7, levels,
                )),
                None => postcard::to_allocvec(&head),
            })
            .expect("encode")
        };

        // Levels 1 to 7 over the last seven clocks, looking back six.
        let levels = 0o1234567;
        let mut restored = AmigaA500PlusPalRuntime::blank();
        decode(
            &mut restored,
            &seal(INTERRUPT_HISTORY_TAIL, Some((levels, 6))),
        )
        .expect("restore");
        assert_eq!(
            history(&restored),
            InterruptLevelHistory::new(levels, 6).expect("valid")
        );
        let resaved = encode(&restored).expect("encode restored");
        let mut again = AmigaA500PlusPalRuntime::blank();
        decode(&mut again, &resaved).expect("restore again");
        assert_eq!(history(&again), history(&restored));

        decode(&mut restored, &seal(DISPLAY_GATE_TAIL, None)).expect("restore v77");
        assert_eq!(history(&restored), InterruptLevelHistory::default());

        assert!(
            decode(
                &mut restored,
                &seal(INTERRUPT_HISTORY_TAIL, Some((1 << 30, 0)))
            )
            .is_err()
        );
        assert!(decode(&mut restored, &seal(INTERRUPT_HISTORY_TAIL, Some((0, 11)))).is_err());
    }

    #[test]
    fn the_display_gate_delay_survives_and_v76_takes_the_current_settings() {
        use machine_commodore_amiga_a500_plus_pal::AmigaA500Plus;

        let blank = AmigaA500PlusPalRuntime::blank;
        let delay = |runtime: &AmigaA500PlusPalRuntime| {
            runtime.machine().snapshot_state().display_gate_delay()
        };
        // BPLEN occupies the two lowest bits, newest first.
        let bplen = |runtime: &AmigaA500PlusPalRuntime| delay(runtime) & 0b11;
        let mut source = blank();
        source.machine_mut().poke_word(0x00df_f096, 0x8300);
        let in_flight = (0..8).any(|_| {
            source.tick_traced();
            bplen(&source) == 0b01
        });
        assert!(in_flight, "the write is on its way to the gate");

        let saved = encode(&source).expect("encode source");
        let mut restored = blank();
        decode(&mut restored, &saved).expect("restore the current version");
        assert_eq!(delay(&restored), delay(&source));

        let (mut envelope, tail): (SnapshotEnvelopeV68<AmigaA500Plus>, EnvelopeTail) =
            in_lean_layout(|| postcard::from_bytes(&saved)).expect("decode internal envelope");
        envelope.version = BLITTER_INTERRUPT_TAIL;
        let v76 = in_body_layout(|| {
            postcard::to_allocvec(&(
                &envelope,
                tail,
                Option::<[u16; 2]>::None,
                Option::<u8>::None,
                BShiftTail::default(),
                [false; 2],
                BlitterInterruptStage::default(),
            ))
        })
        .expect("encode v76");
        decode(&mut restored, &v76).expect("restore v76");
        assert_eq!(bplen(&restored), 0b11, "the current setting");

        envelope.version = IDE_TAIL;
        let invalid = in_body_layout(|| {
            postcard::to_allocvec(&(
                &envelope,
                tail,
                Option::<[u16; 2]>::None,
                Option::<u8>::None,
                BShiftTail::default(),
                [false; 2],
                BlitterInterruptStage::default(),
                0x40_u8,
                (0_u32, 0_u8),
            ))
        })
        .expect("encode an invalid delay");
        assert!(decode(&mut restored, &invalid).is_err());
    }

    #[test]
    fn ersy_readback_survives_v71_and_seeds_from_the_saved_beam_in_v70() {
        let config = Model::A500OcsPal.config();
        let blank = || {
            crate::AmigaA500Rev5PalRuntime::blank_with_config(config).expect("matching fixed owner")
        };
        let readback = |runtime: &crate::AmigaA500Rev5PalRuntime| {
            let agnus = runtime.machine().agnus();
            [agnus.vposr(), agnus.vhposr()]
        };
        let mut source = blank();
        let held = readback(&source);
        source.machine_mut().poke_word(0x00df_f100, 0x0102);
        for _ in 0..1_000 {
            source.tick_traced();
        }
        assert_eq!(readback(&source), held);
        let saved = encode(&source).expect("encode with ERSY set");

        source.machine_mut().poke_word(0x00df_f100, 0x0100);
        let live = readback(&source);
        assert_ne!(live, held);

        let mut restored = blank();
        decode(&mut restored, &saved).expect("restore v71");
        assert_eq!(readback(&restored), held);
        restored.machine_mut().poke_word(0x00df_f100, 0x0100);
        assert_eq!(readback(&restored), live);

        let (mut envelope, tail) = open_envelope(&saved);
        envelope.version = IPL_TAIL;
        let old_tail = v70_tail(tail);
        let legacy = in_body_layout(|| postcard::to_allocvec(&(&envelope, old_tail)))
            .expect("encode v70 without an ERSY latch");
        decode(&mut restored, &legacy).expect("restore v70");
        for _ in 0..200 {
            restored.tick_traced();
        }
        assert_eq!(readback(&restored), live);
        restored.machine_mut().poke_word(0x00df_f100, 0x0100);
        assert_ne!(readback(&restored), live);
    }

    #[test]
    fn a_pending_copper_jump_survives_restore_and_v71_saves_have_none() {
        let config = Model::A500OcsPal.config();
        let blank = || {
            crate::AmigaA500Rev5PalRuntime::blank_with_config(config).expect("matching fixed owner")
        };
        let pending =
            |runtime: &crate::AmigaA500Rev5PalRuntime| runtime.machine().copper().pending_jump;
        let mut source = blank();
        // DMACON: clear COPEN, then strobe COPJMP2 with Copper DMA off.
        source.machine_mut().poke_word(0x00df_f096, 0x0080);
        source.machine_mut().poke_word(0x00df_f08a, 0);
        assert_eq!(pending(&source), Some(2));
        let saved = encode(&source).expect("encode with a pending jump");

        let mut restored = blank();
        decode(&mut restored, &saved).expect("restore with pending jump");
        assert_eq!(pending(&restored), Some(2));

        let (envelope, tail) = open_envelope(&saved);
        let mut v71 = envelope;
        v71.version = ERSY_TAIL;
        let ersy: Option<[u16; 2]> = None;
        let old_tail = v70_tail(tail);
        let legacy = in_body_layout(|| postcard::to_allocvec(&(&v71, old_tail, ersy)))
            .expect("encode v71 without a pending jump");
        decode(&mut restored, &legacy).expect("restore v71");
        assert_eq!(pending(&restored), None);

        let (envelope, tail) = open_envelope(&saved);
        let forged = seal_envelope(&envelope, tail, Some(3));
        assert!(
            matches!(
                decode(&mut restored, &forged),
                Err(MachineError::InvalidSnapshot { .. })
            ),
            "a pending jump names list 1 or 2"
        );
    }

    #[test]
    fn framebuffer_validation_requires_the_exact_machine_shape() {
        assert!(validate_framebuffer_pixels(768 * 576, 768 * 576).is_ok());
        assert!(validate_framebuffer_pixels(768 * 576 - 1, 768 * 576).is_err());
        assert!(validate_framebuffer_pixels(768 * 576 + 1, 768 * 576).is_err());
    }

    #[test]
    fn restore_rejects_out_of_range_audio_phase_without_mutating_runtime() {
        let source = crate::AmigaA500Rev5PalRuntime::blank_with_config(Model::A500OcsPal.config())
            .expect("matching fixed owner");
        let encoded = encode(&source).expect("encode source snapshot");
        let (mut envelope, tail) = open_envelope(&encoded);
        envelope.audio_sample_accumulator = u64::MAX;
        let forged = seal_envelope(&envelope, tail, None);

        let mut target =
            crate::AmigaA500Rev5PalRuntime::blank_with_config(Model::A500OcsPal.config())
                .expect("matching fixed owner");
        for _ in 0..100 {
            target.tick_traced();
        }
        let before = encode(&target).expect("encode target before failed restore");

        let error =
            decode(&mut target, &forged).expect_err("out-of-range audio phase must be rejected");
        assert!(matches!(error, MachineError::InvalidSnapshot { .. }));
        assert_eq!(
            encode(&target).expect("encode target after failed restore"),
            before,
            "failed audio validation must leave persisted runtime state untouched"
        );
    }

    #[test]
    fn restore_rejects_machine_state_that_disagrees_with_a530_configuration() {
        let stock = crate::AmigaA500Rev5PalRuntime::blank_with_config(Model::A500OcsPal.config())
            .expect("matching fixed owner");
        let encoded = encode(&stock).expect("encode stock snapshot");
        let (mut envelope, tail) = open_envelope(&encoded);
        envelope.config = Model::A500OcsPalGvpA530.config();
        let forged = seal_envelope(&envelope, tail, None);

        let mut target =
            crate::AmigaA500Rev5PalRuntime::blank_with_config(Model::A500OcsPalGvpA530.config())
                .expect("matching fixed owner");
        target.machine_mut().poke_word(0x0020_0042, 0xA55A);
        target.cpu_trace_arm(None, 10_000);
        for _ in 0..2_000 {
            target.tick_traced();
        }
        assert!(
            !target.cpu_trace_entries().is_empty(),
            "test setup must capture trace entries"
        );
        target.machine_mut().debug_watch_addr = Some((0x0020_0042, 2));
        target
            .machine_mut()
            .debug_watch_writes
            .push((17, 0x00FC_0000, 0x0020_0042, 0xA55A, true));

        let persisted_before = encode(&target).expect("encode target before failed restore");
        let trace_before = target.cpu_trace_entries().to_vec();
        let watch_range_before = target.machine().debug_watch_addr;
        let watch_writes_before = target.machine().debug_watch_writes.clone();

        let error = decode(&mut target, &forged).expect_err("nested CPU mismatch must be rejected");

        assert!(
            matches!(error, MachineError::InvalidSnapshot { .. }),
            "unexpected restore error: {error:?}"
        );
        assert_eq!(
            encode(&target).expect("encode target after failed restore"),
            persisted_before,
            "failed nested validation must leave persisted runtime state untouched"
        );
        assert_eq!(
            target.cpu_trace_entries(),
            trace_before,
            "failed nested validation must retain observational trace state"
        );
        assert_eq!(
            target.machine().debug_watch_addr,
            watch_range_before,
            "failed nested validation must retain the public watch range"
        );
        assert_eq!(
            target.machine().debug_watch_writes,
            watch_writes_before,
            "failed nested validation must retain public watch diagnostics"
        );
        assert_eq!(
            target.machine().active_cpu().model(),
            CpuModel::M68EC030,
            "failed restore must leave the live machine in place"
        );
        assert!(target.machine().gvp_a530().is_some());
    }

    #[test]
    fn media_for_a_drive_that_is_not_fitted_is_rejected_without_mutating_runtime() {
        let source = crate::AmigaA500Rev5PalRuntime::blank_with_config(Model::A500OcsPal.config())
            .expect("matching fixed owner");
        let encoded = encode(&source).expect("encode source snapshot");
        let (mut envelope, tail) = open_envelope(&encoded);
        envelope.floppy_bytes[1] = Some(vec![0; DD.len()]);
        let forged = seal_envelope(&envelope, tail, None);

        let mut target =
            crate::AmigaA500Rev5PalRuntime::blank_with_config(Model::A500OcsPal.config())
                .expect("matching fixed owner");
        let before = encode(&target).expect("encode target before failed restore");
        let error = decode(&mut target, &forged).expect_err("DF1 media without DF1");

        assert!(
            matches!(error, MachineError::InvalidSnapshot { ref reason } if reason.contains("DF1"))
        );
        assert_eq!(
            encode(&target).expect("encode target after failed restore"),
            before,
            "failed media validation must leave all persisted runtime state untouched"
        );
    }

    #[test]
    fn malformed_persisted_media_is_rejected_without_mutating_runtime_or_trace() {
        let source = crate::AmigaA500Rev5PalRuntime::blank_with_config(Model::A500OcsPal.config())
            .expect("matching fixed owner");
        let encoded = encode(&source).expect("encode source snapshot");
        let (mut envelope, tail) = open_envelope(&encoded);
        envelope.floppy_bytes[0] = Some(vec![0; 17]);
        let forged = seal_envelope(&envelope, tail, None);

        let mut target =
            crate::AmigaA500Rev5PalRuntime::blank_with_config(Model::A500OcsPal.config())
                .expect("matching fixed owner");
        let target_media = vec![0; DD.len()];
        let target_adf = Adf::from_bytes(target_media.clone()).expect("decode valid target media");
        target.machine_mut().insert_adf(target_adf);
        target.set_floppy_media(0, Some(target_media), false);
        target.cpu_trace_arm(None, 10_000);
        for _ in 0..2_000 {
            target.tick_traced();
        }
        assert!(
            !target.cpu_trace_entries().is_empty(),
            "test setup must capture trace entries"
        );
        let before = encode(&target).expect("encode target before failed restore");
        let trace_before = target.cpu_trace_entries().to_vec();

        let error = decode(&mut target, &forged).expect_err("malformed DF0 must be rejected");

        assert!(matches!(error, MachineError::InvalidSnapshot { .. }));
        assert_eq!(
            encode(&target).expect("encode target after failed restore"),
            before,
            "failed media validation must leave all persisted runtime state untouched"
        );
        assert_eq!(
            target.cpu_trace_entries(),
            trace_before,
            "failed restore must retain observational trace state"
        );
    }

    #[test]
    fn successful_restore_clears_captured_trace_but_keeps_it_armed() {
        let source = crate::AmigaA500Rev5PalRuntime::blank_with_config(Model::A500OcsPal.config())
            .expect("matching fixed owner");
        let encoded = encode(&source).expect("encode source snapshot");
        let mut target =
            crate::AmigaA500Rev5PalRuntime::blank_with_config(Model::A500OcsPal.config())
                .expect("matching fixed owner");
        target.cpu_trace_arm(None, 10_000);
        for _ in 0..2_000 {
            target.tick_traced();
        }
        assert!(
            !target.cpu_trace_entries().is_empty(),
            "test setup must capture trace entries"
        );

        decode(&mut target, &encoded).expect("restore valid snapshot");

        assert!(target.cpu_trace_armed());
        assert!(target.cpu_trace_entries().is_empty());
    }

    #[test]
    fn restore_retains_live_audio_filter_response() {
        let mut source =
            crate::AmigaA500Rev5PalRuntime::blank_with_config(Model::A500OcsPal.config())
                .expect("matching fixed owner");
        for _ in 0..64 {
            let _ = source.filter_audio_for_test(0.75, -0.5, true);
        }
        let encoded = encode(&source).expect("encode live audio history");
        let mut target =
            crate::AmigaA500Rev5PalRuntime::blank_with_config(Model::A500OcsPal.config())
                .expect("matching fixed owner");
        decode(&mut target, &encoded).expect("restore live audio history");
        assert_eq!(
            target.filter_audio_for_test(0.25, -0.125, true),
            source.filter_audio_for_test(0.25, -0.125, true),
            "restore must preserve the next audible output"
        );
    }

    #[test]
    fn an_a1000_save_carries_its_own_filter() {
        let new = || {
            crate::AmigaA1000PalRuntime::blank_with_config(Model::A1000OcsPal.config())
                .expect("matching fixed owner")
        };
        let mut source = new();
        for _ in 0..64 {
            let _ = source.filter_audio_for_test(0.75, -0.5, false);
        }
        let encoded = encode(&source).expect("save");
        let mut target = new();
        decode(&mut target, &encoded).expect("restore");
        let next = source.filter_audio_for_test(0.25, -0.125, false);
        assert_eq!(target.filter_audio_for_test(0.25, -0.125, false), next);

        // Version 87 had the filter at its end, and no other model has one.
        let mut encoded = encode_before_v92(&source).expect("save");
        assert_eq!(encoded[0], A1000_FILTER_TAIL as u8);
        decode(&mut target, &encoded).expect("restore a version 87 save");
        assert_eq!(target.a1000_filter_history(), source.a1000_filter_history());
        // The same save as version 86 wrote it, without the 64 bytes at its end.
        // The new poles start at the filter's last output, not at silence.
        encoded.truncate(encoded.len() - 64);
        let mut old = encoded;
        old[0] = DENISE_STAGES_TAIL as u8;
        decode(&mut target, &old).expect("restore an older save");
        let settled = target.a1000_filter_history().expect("an A1000")[0][0];
        assert_eq!(settled, target.audio_filter_history().led_left[2]);
        assert!(settled > 0.0);

        // No other model has the filter.
        old[0] = A1000_FILTER_TAIL as u8;
        assert!(decode(&mut target, &old).is_err(), "cut short");
        let a500 = crate::AmigaA500Rev5PalRuntime::blank_with_config(Model::A500OcsPal.config())
            .expect("matching fixed owner");
        assert_eq!(a500.a1000_filter_history(), None);
    }

    #[test]
    fn malformed_audio_signal_is_rejected_atomically() {
        let source = crate::AmigaA500Rev5PalRuntime::blank_with_config(Model::A500OcsPal.config())
            .expect("matching fixed owner");
        let encoded = encode(&source).expect("encode source");
        for damage in 0..14 {
            let (mut envelope, tail) = open_envelope(&encoded);
            match damage {
                0 => envelope.audio_resampler.level[0] = f64::NAN,
                1 => envelope.audio_resampler.pending[1][1] = f64::INFINITY,
                2 => envelope.audio_resampler.level[0] = 1.01,
                3 => envelope.audio_filter_history.led_left[2] = f64::NAN,
                4 => envelope.audio_filter_history.led_right[3] = f64::INFINITY,
                5 => envelope.audio_filter_history.high[0] = 17.0,
                6 => envelope.audio_filter_history.low = None,
                7 => envelope.audio_filter_history.low = Some([f64::NEG_INFINITY, 0.0]),
                8 => envelope.audio_resampler.pending.clear(),
                9 => envelope.audio_resampler.pending.push([0.0; 2]),
                10 => envelope.audio_resampler.cursor = 96,
                11 => envelope.audio_resampler.pending[0][0] = 9.0,
                12 => envelope.audio_led_history = 1 << 48,
                13 => envelope.audio_resampler.pending[95][0] = f64::NAN,
                _ => unreachable!(),
            }
            let forged = seal_envelope(&envelope, tail, None);
            let mut target =
                crate::AmigaA500Rev5PalRuntime::blank_with_config(Model::A500OcsPal.config())
                    .expect("matching fixed owner");
            let _ = target.filter_audio_for_test(0.5, -0.5, true);
            let before = encode(&target).expect("encode warm target");
            let error = decode(&mut target, &forged).expect_err("reject malformed signal");
            assert!(matches!(error, MachineError::InvalidSnapshot { .. }));
            assert_eq!(before, encode(&target).expect("encode rejected target"));
        }
    }

    #[test]
    fn successful_restore_replaces_target_history_with_saved_silence() {
        let source = crate::AmigaA500Rev5PalRuntime::blank_with_config(Model::A500OcsPal.config())
            .expect("matching fixed owner");
        let encoded = encode(&source).expect("encode source snapshot");
        let mut target =
            crate::AmigaA500Rev5PalRuntime::blank_with_config(Model::A500OcsPal.config())
                .expect("matching fixed owner");

        for _ in 0..64 {
            let _ = target.filter_audio_for_test(0.75, -0.5, true);
        }
        decode(&mut target, &encoded).expect("restore valid snapshot");

        let restored = target.filter_audio_for_test(0.25, -0.125, false);
        let mut fresh =
            crate::AmigaA500Rev5PalRuntime::blank_with_config(Model::A500OcsPal.config())
                .expect("matching fixed owner");
        let expected = fresh.filter_audio_for_test(0.25, -0.125, false);
        assert_eq!(
            restored, expected,
            "restore must replace target history with the source's saved zero history"
        );
    }
}
