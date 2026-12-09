//! Postcard-encoded snapshot envelope for the Atari 800XL runtime.
//!
//! Serialises the **live machine** (6502C, ANTIC, GTIA, POKEY, PIA, 64 KB RAM,
//! and the OS / BASIC / cartridge ROM images baked into it) so a restore
//! resumes exactly, rather than the old bootstrap envelope that cold-booted
//! from ROM. Mirrors the SG-1000 / Game Boy shape: a borrowing envelope for
//! encode (no clone), an owning envelope for decode.

use crate::machine::Atari800xlMachine as Atari800xl;
use emu198x_shell::{MachineCore, MachineError, MachineTime};
use serde::{Deserialize, Serialize};

use crate::runtime::Atari800xlRuntime;

/// Bumped to 3 when the framebuffer became region-sized. A snapshot carries
/// the live chip, framebuffer included, so a version-2 NTSC snapshot holds a
/// 288-line buffer that a version-3 NTSC machine would never allocate.
/// Restoring it would resume into a geometry the machine disagrees with, and
/// silently — so the version check rejects it instead.
///
/// Bumped to 4 when GTIA gained its PAL register. Postcard is not
/// self-describing, so a version-3 payload decodes by misreading the
/// chip state that follows.
///
/// Bumped to 5 when mounted XEX bytes and their pending-autoload state joined
/// the runtime envelope.
/// Version 6 adds GTIA sprite shift registers and divider phases.
/// Version 7 adds active sprite registers and pending propagation.
/// Version 8 adds display-list bus bytes and phantom DMA capture state.
/// Version 9 adds GTIA hires admission and its delayed PRIOR latch.
/// Version 10 adds the pending WSYNC assertion pipeline.
/// Version 11 adds ANTIC interrupt-source and enable-sampling state.
/// Version 12 adds POKEY RANDOM initialisation and restart phase.
/// Version 13 retains the ANTIC display instruction across disabled DMA.
/// Version 14 adds ANTIC live scroll-stop and deferred row advancement.
/// Version 15 includes the remaining ANTIC NMI pulse width.
/// Version 16 separates GTIA hardware blanking from framebuffer coverage.
/// Version 17 preserves the live DMA clock and shared playfield line RAM.
/// Version 18 carries ANTIC's two-cycle CHBASE delay.
/// Version 19 retains POKEY partial audio integration and DC-filter history.
/// Version 20 stores a mounted disk as the drive's own sectors, not an ATR.
/// Version 21 records the board's RAM fit, for the 130XE's extended banks.
/// Version 22 preserves the physical POKEY keyboard scan stage.
const SNAPSHOT_VERSION: u16 = 22;

/// Borrowing envelope used during encode — avoids cloning the live machine.
#[derive(Serialize)]
struct Atari800xlRuntimeSnapshotRefV2<'a> {
    version: u16,
    time: u64,
    model_id: &'a str,
    machine: Option<&'a Atari800xl>,
    xex_bytes: Option<&'a [u8]>,
    xex_pending: bool,
}

/// Owning envelope used during decode.
#[derive(Deserialize)]
struct Atari800xlRuntimeSnapshotV2 {
    version: u16,
    time: u64,
    model_id: String,
    machine: Option<emu198x_common_atari_800xl::Atari800xlState>,
    xex_bytes: Option<Vec<u8>>,
    xex_pending: bool,
}

pub(crate) fn encode(runtime: &Atari800xlRuntime) -> Result<Vec<u8>, MachineError> {
    let snapshot = Atari800xlRuntimeSnapshotRefV2 {
        version: SNAPSHOT_VERSION,
        time: runtime.time().get(),
        model_id: runtime.model().model_id(),
        machine: runtime.machine(),
        xex_bytes: runtime.xex_bytes(),
        xex_pending: runtime.xex_pending(),
    };
    postcard::to_allocvec(&snapshot).map_err(|reason| MachineError::InvalidSnapshot {
        reason: format!("encode failed: {reason}"),
    })
}

pub(crate) fn decode(runtime: &mut Atari800xlRuntime, bytes: &[u8]) -> Result<(), MachineError> {
    // Check the envelope before decoding positional machine fields. An older
    // payload must not be interpreted using the new GTIA layout.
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
    let snapshot: Atari800xlRuntimeSnapshotV2 =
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
    let machine = snapshot
        .machine
        .map(|state| Atari800xl::from_state(runtime.model(), state))
        .transpose()
        .map_err(|reason| MachineError::InvalidSnapshot { reason })?;
    runtime.set_time(MachineTime::new(snapshot.time));
    runtime.set_xex(snapshot.xex_bytes, snapshot.xex_pending);
    runtime.set_machine(machine);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Atari800xlRuntimeSnapshotRefV2, decode};
    use crate::profiles::Model;
    use crate::runtime::Atari800xlRuntime;
    use emu198x_shell::MachineError;

    #[test]
    fn version_21_is_rejected_without_mutating_live_state() {
        let mut runtime = Atari800xlRuntime::blank(Model::A800xlNtsc);
        runtime.set_time(emu198x_shell::MachineTime::new(12345));
        let before = super::encode(&runtime).expect("current snapshot");
        // Even a truncated old payload must fail at the version gate.
        let old = postcard::to_allocvec(&21u16).expect("old version prefix");
        let error = decode(&mut runtime, &old).expect_err("old layout must reject");
        assert!(matches!(error, MachineError::InvalidSnapshot { reason }
            if reason == "unsupported snapshot version 21; expected 22"));
        assert_eq!(super::encode(&runtime).expect("unchanged snapshot"), before);
    }

    #[test]
    fn old_layout_is_rejected_before_decoding_its_body() {
        let mut runtime = Atari800xlRuntime::blank(Model::A800xlNtsc);
        let bytes = postcard::to_allocvec(&10u16).expect("old version prefix");
        let error = decode(&mut runtime, &bytes).expect_err("old format must reject");
        assert!(
            matches!(error, MachineError::InvalidSnapshot { reason } if reason.contains("unsupported snapshot version 10"))
        );
    }

    /// A future-version envelope is rejected before any state is touched.
    #[test]
    fn decode_rejects_unsupported_version() {
        let mut runtime = Atari800xlRuntime::blank(Model::A800xlNtsc);
        let bytes = postcard::to_allocvec(&Atari800xlRuntimeSnapshotRefV2 {
            version: 999,
            time: 0,
            model_id: runtime.model().model_id(),
            machine: None,
            xex_bytes: None,
            xex_pending: false,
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
}

#[cfg(test)]
mod board_binding_tests {
    use super::*;
    use crate::Model;

    #[test]
    fn foreign_hardware_under_a_matching_header_is_rejected_atomically() {
        let rom = include_bytes!("../../../test-data/atari/gtia-modes/atari-800xl-gtia-modes.bin")
            .to_vec();
        for selected in Model::ALL {
            for foreign in Model::ALL.into_iter().filter(|m| *m != selected) {
                let donor = Atari800xlRuntime::new(foreign, None, None, Some(rom.clone()), false)
                    .expect("donor");
                let mut receiver =
                    Atari800xlRuntime::new(selected, None, None, Some(rom.clone()), false)
                        .expect("receiver");
                let before = receiver.snapshot().expect("before");
                let forged = postcard::to_allocvec(&Atari800xlRuntimeSnapshotRefV2 {
                    version: SNAPSHOT_VERSION,
                    time: 12345,
                    model_id: selected.model_id(),
                    machine: donor.machine(),
                    xex_bytes: Some(&[0xFA, 0xCE]),
                    xex_pending: true,
                })
                .expect("forged envelope");
                assert!(
                    matches!(
                        receiver.restore(&forged),
                        Err(MachineError::InvalidSnapshot { .. })
                    ),
                    "selected {selected:?}, foreign {foreign:?}"
                );
                assert_eq!(receiver.snapshot().expect("unchanged"), before);
                assert_eq!(receiver.model(), selected);
            }
        }
    }
}
