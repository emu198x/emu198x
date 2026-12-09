//! Postcard-encoded snapshot envelope for the ZX81 runtime.
//!
//! Serialises the **live machine** (Z80, ULA, ROM/RAM, keyboard) so a restore
//! resumes exactly, rather than the old bootstrap envelope that cold-booted
//! from the ROM. Mirrors the SG-1000 / Jupiter Ace shape: a borrowing envelope
//! for encode (no clone), an owning envelope for decode.

use crate::machine::Zx81Machine as Zx81;
use emu198x_shell::{MachineCore, MachineError, MachineTime};
use serde::{Deserialize, Serialize};

use crate::runtime::Zx81Runtime;

/// Bumped to 4 when the live framebuffer widened to the full 384-pixel line.
/// Bumped to 5 when the machine gained its hi-res board (#1140).
const SNAPSHOT_VERSION: u16 = 5;

/// Borrowing envelope used during encode — avoids cloning the live machine.
#[derive(Serialize)]
struct Zx81RuntimeSnapshotRefV4<'a> {
    version: u16,
    time: u64,
    model_id: &'a str,
    machine: Option<&'a Zx81>,
}

/// Owning envelope used during decode.
#[derive(Deserialize)]
struct Zx81RuntimeSnapshotV4 {
    version: u16,
    time: u64,
    model_id: String,
    machine: Option<emu198x_common_sinclair_zx81::Zx81State>,
}

pub(crate) fn encode(runtime: &Zx81Runtime) -> Result<Vec<u8>, MachineError> {
    let snapshot = Zx81RuntimeSnapshotRefV4 {
        version: SNAPSHOT_VERSION,
        time: runtime.time().get(),
        model_id: runtime.model().model_id(),
        machine: runtime.machine(),
    };
    postcard::to_allocvec(&snapshot).map_err(|reason| MachineError::InvalidSnapshot {
        reason: format!("encode failed: {reason}"),
    })
}

pub(crate) fn decode(runtime: &mut Zx81Runtime, bytes: &[u8]) -> Result<(), MachineError> {
    let (version, _) = postcard::take_from_bytes::<u16>(bytes).map_err(|reason| {
        MachineError::InvalidSnapshot {
            reason: format!("decode failed: {reason}"),
        }
    })?;
    if version != SNAPSHOT_VERSION {
        return Err(MachineError::InvalidSnapshot {
            reason: format!("unsupported snapshot version {version}; expected {SNAPSHOT_VERSION}"),
        });
    }
    let snapshot: Zx81RuntimeSnapshotV4 =
        postcard::from_bytes(bytes).map_err(|reason| MachineError::InvalidSnapshot {
            reason: format!("decode failed: {reason}"),
        })?;
    debug_assert_eq!(snapshot.version, SNAPSHOT_VERSION);
    if snapshot.model_id != runtime.model().model_id() {
        return Err(MachineError::InvalidSnapshot {
            reason: format!(
                "snapshot model {} does not match runtime model {}",
                snapshot.model_id,
                runtime.model().model_id()
            ),
        });
    }
    if let Some(machine) = &snapshot.machine
        && (machine.television_standard() != runtime.model().television_standard()
            || machine.ram_bytes() != runtime.ram_bytes())
    {
        return Err(MachineError::InvalidSnapshot {
            reason: format!(
                "snapshot hardware (TV {:?}, {} bytes RAM) does not match selected profile {} (TV {:?}, {} bytes RAM); select the matching profile and RAM configuration before loading",
                machine.television_standard(),
                machine.ram_bytes(),
                runtime.model().profile_id(),
                runtime.model().television_standard(),
                runtime.ram_bytes()
            ),
        });
    }
    let mut machine = snapshot
        .machine
        .map(|state| Zx81::from_state(runtime.model(), state))
        .transpose()
        .map_err(|reason| MachineError::InvalidSnapshot { reason })?;
    runtime.set_time(MachineTime::new(snapshot.time));
    if let Some(machine) = &mut machine {
        machine.cpu_mut().rehydrate_walker_sequence();
    }
    runtime.set_machine(machine);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{SNAPSHOT_VERSION, decode};
    use crate::profiles::Model;
    use crate::runtime::Zx81Runtime;
    use emu198x_shell::MachineError;

    #[test]
    fn decode_rejects_future_version_before_payload_decode() {
        let mut runtime = Zx81Runtime::blank(Model::Zx81);
        let future_version = SNAPSHOT_VERSION + 1;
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
        let mut runtime = Zx81Runtime::blank(Model::Zx81);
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
}
