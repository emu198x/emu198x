//! Postcard-encoded snapshot envelope for the Mega Drive.
//!
//! Serialises the **live machine** (68000, Z80, VDP, YM2612, PSG, pads,
//! cartridge ROM and both RAMs) so a restore resumes exactly. Mirrors the
//! Master System's shape: a borrowing envelope for encode (no clone), an
//! owning envelope for decode.

use crate::machine::MegaDrive;
use common_sega_mega_drive::cartridge_eeprom::CartridgeEepromState;
use common_sega_mega_drive::cartridge_ram::CartridgeRamState;
use common_sega_mega_drive::{
    Adapter, BusTiming, CartridgeEeprom, CartridgeRam, InputDevices, MegaDriveState,
};
use emu198x_shell::{MachineCore, MachineError, MachineTime};
use serde::{Deserialize, Serialize};

use crate::runtime::MegaDriveRuntime;

/// Version 1 was the first; version 2 adds the Power Base Converter to the
/// machine and Mode 4 to the VDP; version 3 adds the 68000's prefetch
/// interrupt latch. Version 2 is read through the CPU's earlier layout and
/// restores with no latched level. The machine serialises positionally, so
/// any change to its layout needs a bump here.
///
/// Version 4 adds the 68000's interrupt level history. Version 3 is read
/// through the layout before it and restores with an empty history.
///
/// Version 7 marks saves whose PSG holds its noise clock's level (#211), in a
/// bit that version 4 left clear. An older release may not be able to read it.
/// The layout is the same, and an older save loads with the clock low.
/// Versions 8 and 9 are versions 5 and 6 with the same change.
///
/// Version 11 is version 7 followed by [`Extras`], whatever is plugged in. It
/// adds who has the 68000's bus (#2034); an older save restores with the
/// 68000 holding it, and a whole refresh interval to go.
const SNAPSHOT_VERSION: u16 = 11;
/// Version 12 is version 11 followed by the licence-check chip, boot ROM and
/// all. It is written only for a console that has one.
const TMSS_VERSION: u16 = 12;
/// Version 8 is version 7 followed by the adapter in the controller ports.
const ADAPTER_VERSION: u16 = 8;
/// Version 9 is version 7 followed by the adapter, if any, and the
/// cartridge's own RAM.
const CARTRIDGE_RAM_VERSION: u16 = 9;
/// Version 10 is version 7 followed by the adapter, if any, and the
/// cartridge's serial EEPROM. Earlier versions of such a cartridge's state
/// say nothing of it.
const CARTRIDGE_EEPROM_VERSION: u16 = 10;
/// Versions 8 and 9 from before the PSG saved its noise clock.
const ADAPTER_BEFORE_NOISE_CLOCK: u16 = 5;
const CARTRIDGE_RAM_BEFORE_NOISE_CLOCK: u16 = 6;
/// The last version saved before the 68000's prefetch interrupt latch.
const BEFORE_PREFETCH_LATCH: u16 = 2;
/// The last version saved before the 68000's interrupt level history.
const BEFORE_INTERRUPT_HISTORY: u16 = 3;

/// Borrowing envelope used during encode — avoids cloning the live machine.
#[derive(Serialize)]
struct MegaDriveSnapshotRefV1<'a> {
    version: u16,
    time: u64,
    model_id: &'a str,
    machine: Option<&'a MegaDrive>,
}

/// What a version-11 save holds after the machine. It is generic so that the
/// encoder can borrow each part.
#[derive(Serialize, Deserialize)]
struct Extras<B, A, R, E> {
    bus: B,
    adapter: Option<A>,
    cartridge_ram: Option<R>,
    cartridge_eeprom: Option<E>,
}
impl<B: Default, A, R, E> Default for Extras<B, A, R, E> {
    fn default() -> Self {
        Self {
            bus: B::default(),
            adapter: None,
            cartridge_ram: None,
            cartridge_eeprom: None,
        }
    }
}
type SavedExtras = Extras<BusTiming, Adapter, CartridgeRamState, CartridgeEepromState>;

/// Owning envelope used during decode.
#[derive(Deserialize)]
struct MegaDriveSnapshotV1 {
    version: u16,
    time: u64,
    model_id: String,
    machine: Option<MegaDriveState>,
}

pub(crate) fn encode(runtime: &MegaDriveRuntime) -> Result<Vec<u8>, MachineError> {
    let fresh = Adapter::new(runtime.input_devices());
    let adapter = runtime
        .machine()
        .map_or(fresh.as_ref(), |machine| machine.adapter());
    let cartridge_ram = runtime.machine().and_then(MegaDrive::cartridge_ram);
    let cartridge_eeprom = runtime.machine().and_then(MegaDrive::cartridge_eeprom);
    let tmss = runtime.machine().and_then(MegaDrive::tmss);
    let snapshot = MegaDriveSnapshotRefV1 {
        version: if tmss.is_some() {
            TMSS_VERSION
        } else {
            SNAPSHOT_VERSION
        },
        time: runtime.time().get(),
        model_id: runtime.model_id(),
        machine: runtime.machine(),
    };
    let bytes = postcard::to_allocvec(&snapshot).map_err(encode_failed)?;
    let extras = Extras {
        bus: runtime
            .machine()
            .map_or_else(BusTiming::default, |m| m.bus_timing().clone()),
        adapter,
        cartridge_ram: cartridge_ram.map(CartridgeRam::state),
        cartridge_eeprom: cartridge_eeprom.map(CartridgeEeprom::state),
    };
    let bytes = postcard::to_extend(&extras, bytes).map_err(encode_failed)?;
    match tmss {
        Some(tmss) => postcard::to_extend(tmss, bytes).map_err(encode_failed),
        None => Ok(bytes),
    }
}

fn encode_failed(reason: postcard::Error) -> MachineError {
    MachineError::InvalidSnapshot {
        reason: format!("encode failed: {reason}"),
    }
}

pub(crate) fn decode(runtime: &mut MegaDriveRuntime, bytes: &[u8]) -> Result<(), MachineError> {
    let (version, _) = postcard::take_from_bytes::<u16>(bytes).map_err(|reason| {
        MachineError::InvalidSnapshot {
            reason: format!("decode failed: {reason}"),
        }
    })?;
    if !(BEFORE_PREFETCH_LATCH..=TMSS_VERSION).contains(&version) {
        return Err(MachineError::InvalidSnapshot {
            reason: format!(
                "unsupported snapshot version {version}; expected {BEFORE_PREFETCH_LATCH} to {TMSS_VERSION}"
            ),
        });
    }
    let decode = || postcard::take_from_bytes::<MegaDriveSnapshotV1>(bytes);
    let (mut snapshot, rest) = match version {
        BEFORE_PREFETCH_LATCH => {
            motorola_68000::snapshot_layout::with_layout_before_prefetch_latch(decode)
        }
        BEFORE_INTERRUPT_HISTORY => {
            motorola_68000::snapshot_layout::with_layout_before_interrupt_history(decode)
        }
        _ => decode(),
    }
    .map_err(|reason| MachineError::InvalidSnapshot {
        reason: format!("decode failed: {reason}"),
    })?;
    debug_assert_eq!(snapshot.version, version);
    let mut tmss = None;
    let extras = match version {
        ADAPTER_VERSION | ADAPTER_BEFORE_NOISE_CLOCK => {
            postcard::from_bytes(rest).map(|adapter| SavedExtras {
                adapter: Some(adapter),
                ..SavedExtras::default()
            })
        }
        CARTRIDGE_RAM_VERSION | CARTRIDGE_RAM_BEFORE_NOISE_CLOCK => {
            postcard::from_bytes(rest).map(|(adapter, ram)| SavedExtras {
                adapter,
                cartridge_ram: Some(ram),
                ..SavedExtras::default()
            })
        }
        CARTRIDGE_EEPROM_VERSION => {
            postcard::from_bytes(rest).map(|(adapter, eeprom)| SavedExtras {
                adapter,
                cartridge_eeprom: Some(eeprom),
                ..SavedExtras::default()
            })
        }
        SNAPSHOT_VERSION => postcard::from_bytes(rest),
        TMSS_VERSION => postcard::from_bytes(rest).map(|(extras, chip)| {
            tmss = Some(chip);
            extras
        }),
        // The rest hold nothing but the machine.
        _ => Ok(SavedExtras::default()),
    }
    .map_err(|reason| MachineError::InvalidSnapshot {
        reason: format!("decode failed: {reason}"),
    })?;
    let Extras {
        bus,
        adapter,
        cartridge_ram: ram_state,
        cartridge_eeprom: eeprom_state,
    } = extras;
    let devices = adapter
        .as_ref()
        .map_or(InputDevices::Controllers, Adapter::devices);
    if let Some(machine) = &mut snapshot.machine {
        machine.bus = bus;
        machine.tmss = tmss;
        machine.adapter = adapter;
        machine.cartridge_eeprom = restored_cartridge_eeprom(runtime, machine, eeprom_state)?;
        machine.cartridge_ram = if machine.cartridge_eeprom.is_some() {
            // An earlier save may hold RAM that the header wrongly describes.
            None
        } else {
            restored_cartridge_ram(runtime, machine, ram_state)?
        };
    }
    if snapshot.model_id != runtime.model_id() {
        return Err(MachineError::InvalidSnapshot {
            reason: format!(
                "snapshot model {} does not match runtime model {}",
                snapshot.model_id,
                runtime.model_id()
            ),
        });
    }
    let mut machine = snapshot
        .machine
        .map(|state| MegaDrive::from_state(state, runtime.model()))
        .transpose()
        .map_err(|reason| MachineError::InvalidSnapshot { reason })?;
    if let Some(machine) = &mut machine {
        machine.finish_restore();
    }
    runtime.set_time(MachineTime::new(snapshot.time));
    runtime.set_machine(machine);
    runtime.set_input_devices(devices);
    Ok(())
}

/// The RAM for the cartridge in a restored `machine`, which the runtime does
/// not hold yet. An older save says nothing of it, so if the same cartridge
/// is already in, its battery RAM is left as it is.
fn restored_cartridge_ram(
    runtime: &MegaDriveRuntime,
    machine: &MegaDriveState,
    saved: Option<CartridgeRamState>,
) -> Result<Option<CartridgeRam>, MachineError> {
    let mut ram = runtime
        .machine()
        .filter(|current| current.rom() == machine.rom())
        .and_then(MegaDrive::cartridge_ram)
        .cloned()
        .or_else(|| {
            (!machine.master_system_mode())
                .then(|| CartridgeRam::from_header(machine.rom()))
                .flatten()
        });
    let fits = match (&mut ram, saved) {
        (Some(ram), Some(saved)) => ram.restore(saved),
        (Some(ram), None) => {
            ram.reset();
            true
        }
        (None, saved) => saved.is_none(),
    };
    fits.then_some(ram)
        .ok_or_else(|| MachineError::InvalidSnapshot {
            reason: "saved RAM does not match the cartridge".to_owned(),
        })
}

/// The EEPROM for the cartridge in a restored `machine`, as
/// [`restored_cartridge_ram`] finds its RAM. An older save leaves the chip's
/// contents as they are, and the chip waiting for a command.
fn restored_cartridge_eeprom(
    runtime: &MegaDriveRuntime,
    machine: &MegaDriveState,
    saved: Option<CartridgeEepromState>,
) -> Result<Option<CartridgeEeprom>, MachineError> {
    let mut eeprom = runtime
        .machine()
        .filter(|current| current.rom() == machine.rom())
        .and_then(MegaDrive::cartridge_eeprom)
        .cloned()
        .or_else(|| {
            (!machine.master_system_mode())
                .then(|| CartridgeEeprom::identify(machine.rom()))
                .flatten()
        });
    let fits = match (&mut eeprom, saved) {
        (Some(eeprom), Some(saved)) => eeprom.restore(saved),
        (Some(eeprom), None) => {
            eeprom.power_cycle();
            true
        }
        (None, saved) => saved.is_none(),
    };
    fits.then_some(eeprom)
        .ok_or_else(|| MachineError::InvalidSnapshot {
            reason: "saved EEPROM does not match the cartridge".to_owned(),
        })
}

#[cfg(test)]
mod tests {
    use super::{TMSS_VERSION, decode};
    use crate::{Model, blank};
    use emu198x_shell::{MachineCore, MachineError};

    #[test]
    fn decode_rejects_future_version_before_payload_decode() {
        let mut runtime = blank(Model::Genesis);
        let future_version = TMSS_VERSION + 1;
        let bytes = postcard::to_allocvec(&future_version).expect("future version should encode");

        let err = decode(&mut runtime, &bytes).expect_err("future version should reject");
        match err {
            MachineError::InvalidSnapshot { reason } => {
                assert!(
                    reason.contains(&format!("unsupported snapshot version {future_version}")),
                    "unexpected reason: {reason}"
                );
            }
            other => panic!("expected InvalidSnapshot, got {other:?}"),
        }
    }

    #[test]
    fn decode_rejects_another_models_snapshot() {
        let snapshot = blank(Model::Genesis).snapshot().expect("encode");
        let mut runtime = blank(Model::MegaDriveEurope);
        let err = runtime.restore(&snapshot).expect_err("model mismatch");
        assert!(
            matches!(err, MachineError::InvalidSnapshot { ref reason } if reason.contains("does not match")),
            "{err:?}"
        );
    }
}
