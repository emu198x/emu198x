//! Postcard-encoded snapshot envelope for the MSX1 runtime.
//!
//! Serialises the **live machine** (Z80, TMS9918 VDP, AY-3-8910 PSG, 8255 PPI,
//! ROM, RAM, and slot/bank state) so a restore resumes exactly, rather than the
//! old bootstrap envelope that cold-booted from the BIOS/cart. Mirrors the
//! SVI-328 / SG-1000 / Game Boy shape: a borrowing envelope for encode (no
//! clone), an owning envelope for decode.

use crate::machine::MsxMachine as Msx;
use emu198x_shell::{MachineCore, MachineError, MachineTime};
use serde::{Deserialize, Serialize};

use crate::runtime::MsxRuntime;

/// Bumped to 10 when cartridges gained their sound hardware (the SCC, the
/// FM-PAC, the Sound Cartridge), the machine optional MSX-MUSIC, and the
/// mixer that averages them to the PSG's cadence.
///
/// Bumped to 9 when the machine gained the MSX2: the video chip became a
/// TMS9918-or-V9938 enum, the layout gained the SUB-ROM and mapper slots,
/// and the machine an optional block of MSX2 parts (SUB-ROM, mapped RAM,
/// mapper registers, RP5C01).
///
/// Bumped to 7 when the 8255 began modelling its port directions and input lines, which changes its serialised fields.
///
/// Bumped to 6 when the TMS9918 began holding a CPU access until its VRAM
/// access window. The live chip now carries that pending access, so an older
/// payload decodes the fields after it at the wrong offsets.
///
/// Bumped to 5 when the machine gained the live M1 wait-state latch. Restoring
/// an older snapshot without that latch could insert the wait twice or omit it
/// when resuming in the middle of an opcode fetch.
const SNAPSHOT_VERSION: u16 = 10;
const SONY_HB10P_SNAPSHOT_VERSION: u16 = 11;
fn version_for_model(model: crate::Model) -> u16 {
    if model == crate::Model::SonyHb10p {
        SONY_HB10P_SNAPSHOT_VERSION
    } else {
        SNAPSHOT_VERSION
    }
}

/// Borrowing envelope used during encode — avoids cloning the live machine.
#[derive(Serialize)]
struct MsxRuntimeSnapshotRefV5<'a> {
    version: u16,
    time: u64,
    model_id: &'a str,
    machine: Option<&'a Msx>,
}

/// Owning envelope used during decode.
#[derive(Deserialize)]
struct MsxRuntimeSnapshotV5 {
    version: u16,
    time: u64,
    model_id: String,
    machine: Option<emu198x_common_msx::MsxState>,
}

pub(crate) fn encode(runtime: &MsxRuntime) -> Result<Vec<u8>, MachineError> {
    let snapshot = MsxRuntimeSnapshotRefV5 {
        version: version_for_model(runtime.model()),
        time: runtime.time().get(),
        model_id: runtime.model().model_id(),
        machine: runtime.machine(),
    };
    postcard::to_allocvec(&snapshot).map_err(|reason| MachineError::InvalidSnapshot {
        reason: format!("encode failed: {reason}"),
    })
}

pub(crate) fn decode(runtime: &mut MsxRuntime, bytes: &[u8]) -> Result<(), MachineError> {
    let (version, _) = postcard::take_from_bytes::<u16>(bytes).map_err(|reason| {
        MachineError::InvalidSnapshot {
            reason: format!("decode failed: {reason}"),
        }
    })?;
    let expected = version_for_model(runtime.model());
    if version != expected {
        return Err(MachineError::InvalidSnapshot {
            reason: format!("unsupported snapshot version {version}; expected {expected}"),
        });
    }
    let snapshot: MsxRuntimeSnapshotV5 =
        postcard::from_bytes(bytes).map_err(|reason| MachineError::InvalidSnapshot {
            reason: format!("decode failed: {reason}"),
        })?;
    debug_assert_eq!(snapshot.version, expected);
    if crate::Model::is_retired_id(&snapshot.model_id) {
        return Err(MachineError::InvalidSnapshot {
            reason: format!(
                "generic MSX preset {} was retired; no physical board is inferred from its save",
                snapshot.model_id
            ),
        });
    }
    if snapshot.model_id != runtime.model().model_id() {
        return Err(MachineError::InvalidSnapshot {
            reason: format!(
                "snapshot model {} does not match runtime model {}",
                snapshot.model_id,
                runtime.model().model_id()
            ),
        });
    }
    let mut machine = snapshot
        .machine
        .map(|state| Msx::from_state(runtime.model(), state))
        .transpose()
        .map_err(|reason| MachineError::InvalidSnapshot { reason })?;
    if let Some(machine) = &mut machine {
        machine.cpu_mut().rehydrate_walker_sequence();
    }
    runtime.set_time(MachineTime::new(snapshot.time));
    runtime.set_machine(machine);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{decode, encode, version_for_model};
    use crate::profiles::Model;
    use crate::runtime::MsxRuntime;
    use emu198x_shell::MachineError;

    #[test]
    fn decode_rejects_future_version_before_payload_decode() {
        let mut runtime = MsxRuntime::blank(Model::SonyHb10p);
        let future_version = version_for_model(runtime.model()) + 1;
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

    /// Version 2 cannot preserve the accepted Z80 interrupt sequence identity.
    #[test]
    fn decode_rejects_version_2_before_payload_decode() {
        let mut runtime = MsxRuntime::blank(Model::SonyHb10p);
        let bytes = postcard::to_allocvec(&2_u16).expect("legacy version should encode");

        let err = decode(&mut runtime, &bytes).expect_err("version 2 should reject");
        match err {
            MachineError::InvalidSnapshot { reason } => {
                assert!(
                    reason.contains("unsupported snapshot version 2"),
                    "unexpected reason: {reason}"
                );
            }
            other => panic!("expected InvalidSnapshot, got {other:?}"),
        }
    }

    /// The retained named profile in the envelope is independent of its
    /// physical machine ID, so changing ownership needs no version bump.
    #[test]
    fn msx2_snapshots_are_keyed_by_model_not_machine() {
        let saved = MsxRuntime::blank(Model::PhilipsVg8235);
        let bytes = encode(&saved).expect("snapshot should encode");

        let mut same_model = MsxRuntime::blank(Model::PhilipsVg8235);
        decode(&mut same_model, &bytes).expect("same model should restore");

        let mut other_model = MsxRuntime::blank(Model::SonyHbF1);
        let err = decode(&mut other_model, &bytes).expect_err("another model should reject");
        assert!(
            matches!(err, MachineError::InvalidSnapshot { ref reason } if reason.contains("philips-vg-8235")),
            "unexpected error: {err:?}"
        );
    }
}
