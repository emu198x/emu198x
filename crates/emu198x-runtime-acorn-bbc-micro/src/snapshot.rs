//! Postcard-encoded snapshot envelope for the BBC Micro runtime.
//!
//! Serialises the **live machine** (6502, 6845 CRTC, Video ULA, both 6522 VIAs,
//! SN76489 PSG, 32 KB RAM, ADC, ACIA, latch, ROMs) so a restore resumes
//! exactly, rather than the old bootstrap envelope that cold-booted from the
//! MOS + sideways ROMs. A borrowing envelope for encode (no clone), an owning
//! envelope for decode.

use crate::machine::BbcMachine as BbcMicro;
use emu198x_common_acorn_bbc_micro::{MonitorScan, SerialOutput};
use emu198x_shell::{MachineCore, MachineError, MachineTime};
use serde::{Deserialize, Serialize};

use crate::runtime::BbcMicroRuntime;

// Bumped to 7: the framebuffers hold both interlaced fields, 640×512, and the
// machine carries the SAA5050's line, row and flash state (#383).
// At 6 the machine carried the Video ULA's cursor-sequence stage
// (#384). At 5 the display was drawn a character at a time from the 6845, so
// the machine carried the frame being scanned out, the beam's line and the
// SAA5050's line state, and the 6845 its interlace field (#163, #164).
// postcard is not self-describing, so added fields shift every byte after
// them.
// Version 8 preserves the VIA timer 2 load phase (#1677).
// Version 9 carries the model and the B+'s paged RAM, shadow screen, WD1770
// and drive latch.
// Version 10 carries the Master's ACCCON, sideways RAM banks and CMOS clock.
// Version 11 carries the monitor's scan beside the machine
// (emu198x/emu198x#2229), so a restore resumes mid-scan as the live machine
// would. A version 10 save still loads; its monitor re-locks at the next
// vertical sync.
// Version 12 appends the serial transmitter and cassette recording.
const SNAPSHOT_VERSION: u16 = 12;
const SNAPSHOT_VERSION_WITH_MONITOR: u16 = 11;
/// The version before the monitor's scan joined the envelope.
const SNAPSHOT_VERSION_WITHOUT_MONITOR: u16 = 10;

/// Borrowing envelope used during encode — avoids cloning the live machine.
#[derive(Serialize)]
struct BbcMicroRuntimeSnapshotRefV3<'a> {
    version: u16,
    time: u64,
    model_id: &'a str,
    machine: Option<&'a BbcMicro>,
    monitor: Option<MonitorScan>,
}

/// Owning envelope used during decode.
#[derive(Deserialize)]
struct BbcMicroRuntimeSnapshotV3 {
    version: u16,
    time: u64,
    model_id: String,
    machine: Option<BbcMicro>,
    monitor: Option<MonitorScan>,
}

/// A version 10 save, from before the monitor's scan joined the envelope.
#[derive(Deserialize)]
struct BbcMicroRuntimeSnapshotV2 {
    version: u16,
    time: u64,
    model_id: String,
    machine: Option<BbcMicro>,
}

pub(crate) fn encode(runtime: &BbcMicroRuntime) -> Result<Vec<u8>, MachineError> {
    let snapshot = BbcMicroRuntimeSnapshotRefV3 {
        version: SNAPSHOT_VERSION,
        time: runtime.time().get(),
        model_id: runtime.model().model_id(),
        machine: runtime.machine(),
        monitor: runtime.machine().map(BbcMicro::monitor_scan),
    };
    postcard::to_allocvec(&(snapshot, runtime.machine().map(BbcMicro::serial_output))).map_err(
        |reason| MachineError::InvalidSnapshot {
            reason: format!("encode failed: {reason}"),
        },
    )
}

pub(crate) fn decode(runtime: &mut BbcMicroRuntime, bytes: &[u8]) -> Result<(), MachineError> {
    // Reject an incompatible layout before postcard reads its chip state.
    let (version, _) = postcard::take_from_bytes::<u16>(bytes).map_err(undecodable)?;
    match version {
        SNAPSHOT_VERSION | SNAPSHOT_VERSION_WITH_MONITOR => decode_with_monitor(runtime, bytes),
        SNAPSHOT_VERSION_WITHOUT_MONITOR => decode_without_monitor(runtime, bytes),
        _ => Err(MachineError::InvalidSnapshot {
            reason: format!("unsupported snapshot version {version}; expected {SNAPSHOT_VERSION}"),
        }),
    }
}

fn undecodable(reason: postcard::Error) -> MachineError {
    MachineError::InvalidSnapshot {
        reason: format!("decode failed: {reason}"),
    }
}

// Each version decodes in a function of its own, so only one machine is on the
// stack at a time: a whole BBC is large enough that two overflow a test
// thread's stack in a debug build.
#[inline(never)]
fn decode_with_monitor(runtime: &mut BbcMicroRuntime, bytes: &[u8]) -> Result<(), MachineError> {
    let (mut snapshot, rest) =
        postcard::take_from_bytes::<BbcMicroRuntimeSnapshotV3>(bytes).map_err(undecodable)?;
    let serial = if snapshot.version == SNAPSHOT_VERSION {
        let (output, trailing) =
            postcard::take_from_bytes::<Option<SerialOutput>>(rest).map_err(undecodable)?;
        if !trailing.is_empty() || output.is_some() != snapshot.machine.is_some() {
            return Err(MachineError::InvalidSnapshot {
                reason: "invalid serial transmitter state".to_owned(),
            });
        }
        output
    } else {
        None
    };
    check_board(runtime, &snapshot.model_id, snapshot.machine.as_ref())?;
    if let (Some(machine), Some(scan)) = (snapshot.machine.as_mut(), snapshot.monitor) {
        machine.set_monitor_scan(scan);
    }
    if let (Some(machine), Some(output)) = (snapshot.machine.as_mut(), serial) {
        machine.set_serial_output(output);
    }
    runtime.set_time(MachineTime::new(snapshot.time));
    runtime.set_machine(snapshot.machine);
    Ok(())
}

/// A version 10 save: the monitor's phase is unknown, and it re-locks at the
/// next vertical sync.
#[inline(never)]
fn decode_without_monitor(runtime: &mut BbcMicroRuntime, bytes: &[u8]) -> Result<(), MachineError> {
    let snapshot = postcard::from_bytes::<BbcMicroRuntimeSnapshotV2>(bytes).map_err(undecodable)?;
    debug_assert_eq!(snapshot.version, SNAPSHOT_VERSION_WITHOUT_MONITOR);
    check_board(runtime, &snapshot.model_id, snapshot.machine.as_ref())?;
    runtime.set_time(MachineTime::new(snapshot.time));
    runtime.set_machine(snapshot.machine);
    Ok(())
}

fn check_board(
    runtime: &BbcMicroRuntime,
    model_id: &str,
    machine: Option<&BbcMicro>,
) -> Result<(), MachineError> {
    if model_id != runtime.model().model_id() {
        return Err(MachineError::InvalidSnapshot {
            reason: format!(
                "snapshot model {} does not match runtime model {}",
                model_id,
                runtime.model().model_id()
            ),
        });
    }
    let expected = match runtime.model() {
        crate::Model::BbcModelB => emu198x_common_acorn_bbc_micro::BbcModel::ModelB,
        crate::Model::BbcBPlus => emu198x_common_acorn_bbc_micro::BbcModel::ModelBPlus,
        crate::Model::Master128 => emu198x_common_acorn_bbc_micro::BbcModel::Master128,
    };
    if machine.is_some_and(|m| m.model() != expected) {
        return Err(MachineError::InvalidSnapshot {
            reason: "snapshot board does not match runtime profile".to_owned(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{BbcMicroRuntimeSnapshotRefV3, decode};
    use crate::profiles::Model;
    use crate::runtime::BbcMicroRuntime;
    use emu198x_shell::MachineError;

    /// A future-version envelope is rejected before any state is touched.
    #[test]
    fn decode_rejects_unsupported_version() {
        let mut runtime = BbcMicroRuntime::blank(Model::BbcModelB);
        let bytes = postcard::to_allocvec(&BbcMicroRuntimeSnapshotRefV3 {
            version: 999,
            time: 0,
            model_id: runtime.model().model_id(),
            machine: None,
            monitor: None,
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
    fn legacy_monitor_snapshot_restores_with_an_idle_transmitter() {
        let runtime = BbcMicroRuntime::new(Model::BbcModelB, vec![0; 16384]).expect("BBC");
        let bytes = postcard::to_allocvec(&BbcMicroRuntimeSnapshotRefV3 {
            version: super::SNAPSHOT_VERSION_WITH_MONITOR,
            time: 123,
            model_id: runtime.model().model_id(),
            machine: runtime.machine(),
            monitor: runtime.machine().map(super::BbcMicro::monitor_scan),
        })
        .expect("legacy envelope");

        let mut restored = BbcMicroRuntime::blank(Model::BbcModelB);
        decode(&mut restored, &bytes).expect("restore version 11");
        assert_eq!(super::MachineCore::time(&restored).get(), 123);
        let board = restored.machine().expect("restored board");
        assert!(board.serial_output().completed().is_none());
        assert_eq!(
            board.monitor_scan(),
            runtime.machine().expect("board").monitor_scan()
        );
    }

    #[test]
    fn decode_rejects_old_schema_before_reading_payload() {
        let mut runtime = BbcMicroRuntime::blank(Model::BbcModelB);
        let before = super::encode(&runtime).expect("snapshot");
        // Deliberately no payload: full deserialisation would fail first. The
        // version before the monitor's scan still loads, so the oldest
        // rejected one is the version before that.
        let old = super::SNAPSHOT_VERSION_WITHOUT_MONITOR - 1;
        let bytes = postcard::to_allocvec(&old).expect("version");
        let err = decode(&mut runtime, &bytes).expect_err("old schema must reject");
        assert!(matches!(err, MachineError::InvalidSnapshot { reason }
            if reason == format!("unsupported snapshot version {}; expected {}",
                old, super::SNAPSHOT_VERSION)));
        assert_eq!(super::encode(&runtime).expect("unchanged snapshot"), before);
    }
}
