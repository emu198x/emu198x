//! Postcard-encoded snapshot envelope for the Acorn Electron runtime.
//!
//! Serialises the **live machine** (6502, ULA, 32 KB RAM, ROMs, framebuffer)
//! so a restore resumes exactly, rather than the old bootstrap envelope that
//! cold-booted from the ROMs. Mirrors the SG-1000 / Game Boy shape: a borrowing
//! envelope for encode (no clone), an owning envelope for decode.

use emu198x_machine_acorn_electron::{AcornElectron, CassetteOutput};
use emu198x_shell::{MachineCore, MachineError, MachineTime};
use serde::{Deserialize, Serialize};

use crate::runtime::ElectronRuntime;

// Version 5 includes the optional Plus 3. Version 6 appends the cassette
// output state after that unchanged payload.
const SNAPSHOT_VERSION: u16 = 6;
const LEGACY_VERSION: u16 = 5;

/// The shared prefix of versions 5 and 6. For encode, borrow the machine and
/// model ID. For decode, take ownership of both.
#[derive(Serialize, Deserialize)]
struct ElectronSnapshot<M, I> {
    version: u16,
    time: u64,
    model_id: I,
    machine: Option<M>,
}

pub(crate) fn encode(runtime: &ElectronRuntime) -> Result<Vec<u8>, MachineError> {
    let snapshot = ElectronSnapshot {
        version: SNAPSHOT_VERSION,
        time: runtime.time().get(),
        model_id: runtime.model().model_id(),
        machine: runtime.machine(),
    };
    let output = runtime.machine().map(AcornElectron::cassette_output);
    postcard::to_allocvec(&(snapshot, output)).map_err(|reason| MachineError::InvalidSnapshot {
        reason: format!("encode failed: {reason}"),
    })
}

pub(crate) fn decode(runtime: &mut ElectronRuntime, bytes: &[u8]) -> Result<(), MachineError> {
    let invalid = |reason: postcard::Error| MachineError::InvalidSnapshot {
        reason: format!("decode failed: {reason}"),
    };
    let (version, _) = postcard::take_from_bytes::<u16>(bytes).map_err(invalid)?;
    if !matches!(version, LEGACY_VERSION | SNAPSHOT_VERSION) {
        return Err(MachineError::InvalidSnapshot {
            reason: format!("unsupported snapshot version {version}"),
        });
    }
    let (mut snapshot, rest) =
        postcard::take_from_bytes::<ElectronSnapshot<AcornElectron, String>>(bytes)
            .map_err(invalid)?;
    if version == SNAPSHOT_VERSION {
        let (output, leftover) =
            postcard::take_from_bytes::<Option<CassetteOutput>>(rest).map_err(invalid)?;
        match (snapshot.machine.as_mut(), output) {
            (Some(machine), Some(output)) if leftover.is_empty() && output.valid() => {
                machine.set_cassette_output(output);
            }
            (None, None) if leftover.is_empty() => {}
            _ => {
                return Err(MachineError::InvalidSnapshot {
                    reason: "invalid cassette output state".to_owned(),
                });
            }
        }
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
    runtime.set_time(MachineTime::new(snapshot.time));
    runtime.set_machine(snapshot.machine);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{ElectronSnapshot, decode};
    use crate::profiles::Model;
    use crate::runtime::ElectronRuntime;
    use emu198x_machine_acorn_electron::AcornElectron;
    use emu198x_shell::{MachineCore, MachineError};

    /// A future-version envelope is rejected before any state is touched.
    #[test]
    fn decode_rejects_unsupported_version() {
        let mut runtime = ElectronRuntime::blank(Model::Electron);
        let bytes = postcard::to_allocvec(&ElectronSnapshot::<&AcornElectron, _> {
            version: 999,
            time: 0,
            model_id: runtime.model().model_id(),
            machine: None,
        })
        .expect("synthetic envelope should encode");

        let err = decode(&mut runtime, &bytes).expect_err("future version should reject");
        match err {
            MachineError::InvalidSnapshot { reason } => {
                assert!(
                    reason.contains("unsupported snapshot version"),
                    "unexpected reason: {reason}"
                );
            }
            other => panic!("expected InvalidSnapshot, got {other:?}"),
        }
    }

    #[test]
    fn version_five_restores_a_live_machine_with_an_empty_recording() {
        let mut machine = AcornElectron::new(vec![0; 16_384], vec![0; 16_384]);
        machine.poke(0x1900, 0xA6);
        let mut runtime = ElectronRuntime::blank(Model::Electron);
        let bytes = postcard::to_allocvec(&ElectronSnapshot {
            version: 5,
            time: 42,
            model_id: runtime.model().model_id(),
            machine: Some(machine),
        })
        .expect("version-5 machine payload");

        decode(&mut runtime, &bytes).expect("restore version 5");
        let machine = runtime.machine().expect("restored machine");
        assert_eq!(runtime.time().get(), 42);
        assert_eq!(machine.peek(0x1900), 0xA6);
        assert_eq!(machine.cassette_output().recorded_bits(), Some(&[][..]));
    }

    /// A version-4 snapshot predates the Plus 3 field. Its bytes would decode
    /// out of step, so it is refused by version rather than misread.
    #[test]
    fn decode_rejects_the_pre_plus3_version_4() {
        let mut runtime = ElectronRuntime::blank(Model::Electron);
        let bytes = postcard::to_allocvec(&ElectronSnapshot::<&AcornElectron, _> {
            version: 4,
            time: 0,
            model_id: runtime.model().model_id(),
            machine: None,
        })
        .expect("synthetic envelope should encode");
        let err = decode(&mut runtime, &bytes).expect_err("version 4 should reject");
        assert!(
            matches!(&err, MachineError::InvalidSnapshot { reason } if reason.contains("unsupported snapshot version 4")),
            "unexpected error: {err:?}"
        );
    }
}
