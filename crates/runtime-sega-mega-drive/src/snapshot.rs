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
    Adapter, CartridgeEeprom, CartridgeRam, InputDevices, MegaDriveState,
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
const SNAPSHOT_VERSION: u16 = 7;
/// Version 8 is version 7 followed by the adapter in the controller ports.
/// It is written only while one is plugged in.
const ADAPTER_VERSION: u16 = 8;
/// Version 9 is version 7 followed by the adapter, if any, and the
/// cartridge's own RAM. It is written only for a cartridge that has RAM.
const CARTRIDGE_RAM_VERSION: u16 = 9;
/// Version 10 is version 7 followed by the adapter, if any, and the
/// cartridge's serial EEPROM. It is written only for a cartridge that has
/// one. Earlier versions of such a cartridge's state say nothing of it.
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
    let snapshot = MegaDriveSnapshotRefV1 {
        version: if cartridge_eeprom.is_some() {
            CARTRIDGE_EEPROM_VERSION
        } else if cartridge_ram.is_some() {
            CARTRIDGE_RAM_VERSION
        } else if adapter.is_some() {
            ADAPTER_VERSION
        } else {
            SNAPSHOT_VERSION
        },
        time: runtime.time().get(),
        model_id: runtime.model_id(),
        machine: runtime.machine(),
    };
    let mut bytes = postcard::to_allocvec(&snapshot).map_err(encode_failed)?;
    if let Some(eeprom) = cartridge_eeprom {
        bytes = postcard::to_extend(&(adapter, eeprom.state()), bytes).map_err(encode_failed)?;
    } else if let Some(ram) = cartridge_ram {
        bytes = postcard::to_extend(&(adapter, ram.state()), bytes).map_err(encode_failed)?;
    } else if let Some(adapter) = adapter {
        bytes = postcard::to_extend(adapter, bytes).map_err(encode_failed)?;
    }
    Ok(bytes)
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
    if !(BEFORE_PREFETCH_LATCH..=CARTRIDGE_EEPROM_VERSION).contains(&version) {
        return Err(MachineError::InvalidSnapshot {
            reason: format!(
                "unsupported snapshot version {version}; expected {BEFORE_PREFETCH_LATCH} to {CARTRIDGE_EEPROM_VERSION}"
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
    let (adapter, ram_state, eeprom_state) = match version {
        ADAPTER_VERSION | ADAPTER_BEFORE_NOISE_CLOCK => {
            postcard::from_bytes::<Adapter>(rest).map(|a| (Some(a), None, None))
        }
        CARTRIDGE_RAM_VERSION | CARTRIDGE_RAM_BEFORE_NOISE_CLOCK => {
            postcard::from_bytes::<(Option<Adapter>, CartridgeRamState)>(rest)
                .map(|(adapter, ram)| (adapter, Some(ram), None))
        }
        CARTRIDGE_EEPROM_VERSION => {
            postcard::from_bytes::<(Option<Adapter>, CartridgeEepromState)>(rest)
                .map(|(adapter, eeprom)| (adapter, None, Some(eeprom)))
        }
        _ => Ok((None, None, None)),
    }
    .map_err(|reason| MachineError::InvalidSnapshot {
        reason: format!("decode failed: {reason}"),
    })?;
    let devices = adapter
        .as_ref()
        .map_or(InputDevices::Controllers, Adapter::devices);
    if let Some(machine) = &mut snapshot.machine {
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
    use super::{CARTRIDGE_EEPROM_VERSION, decode};
    use crate::{Model, blank};
    use emu198x_shell::{MachineCore, MachineError};

    #[test]
    fn decode_rejects_future_version_before_payload_decode() {
        let mut runtime = blank(Model::Genesis);
        let future_version = CARTRIDGE_EEPROM_VERSION + 1;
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
