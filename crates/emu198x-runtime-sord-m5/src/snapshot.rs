//! Postcard-encoded snapshot envelope for the Sord M5 runtime.
//!
//! Serialises the **live machine** (Z80, TMS9918 VDP, SN76489 PSG, Z80 CTC,
//! cart ROM/RAM, and RAM) so a restore resumes exactly, rather than the old
//! bootstrap envelope that cold-booted from the ROM. Mirrors the SG-1000 /
//! Game Boy shape: a borrowing envelope for encode (no clone), an owning
//! envelope for decode.

use crate::machine::M5Machine as SordM5;
use emu198x_shell::{MachineCore, MachineError, MachineTime};
use serde::{Deserialize, Serialize};

use crate::runtime::M5Runtime;

/// Bumped to 5 when the TMS9918 began holding a CPU access until its VRAM
/// access window. The live chip now carries that pending access, so an older
/// payload decodes the fields after it at the wrong offsets.
///
/// Bumped to 4 when the VDP framebuffer became region-sized. A snapshot
/// carries the live chip, framebuffer included, so a version-3 PAL snapshot
/// holds a 240-line buffer that a version-4 PAL machine would never allocate.
/// Restoring it would resume into a geometry the machine disagrees with, and
/// silently — so the version check rejects it instead.
/// Version 6 also preserves a cartridge staged before firmware is installed.
/// Version 5 live machines remain readable; empty v5 saves contain no media.
const SNAPSHOT_VERSION: u16 = 6;

/// Borrowing envelope used during encode — avoids cloning the live machine.
#[derive(Serialize)]
struct M5RuntimeSnapshotRefV6<'a> {
    version: u16,
    time: u64,
    model_id: &'a str,
    machine: Option<&'a SordM5>,
    staged_cartridge: Option<&'a [u8]>,
}

/// Owning envelope used during decode.
#[derive(Deserialize)]
struct M5RuntimeSnapshotV5 {
    version: u16,
    time: u64,
    model_id: String,
    machine: Option<SordM5>,
}

/// Current envelope; a live machine owns its cartridge, so the extra image is
/// present only before firmware loading. Keep the legacy layout explicit.
#[derive(Deserialize)]
struct M5RuntimeSnapshotV6 {
    version: u16,
    time: u64,
    model_id: String,
    machine: Option<SordM5>,
    staged_cartridge: Option<Vec<u8>>,
}

pub(crate) fn encode(runtime: &M5Runtime) -> Result<Vec<u8>, MachineError> {
    let snapshot = M5RuntimeSnapshotRefV6 {
        version: SNAPSHOT_VERSION,
        time: runtime.time().get(),
        model_id: runtime.model().model_id(),
        machine: runtime.machine(),
        staged_cartridge: if runtime.machine().is_none() {
            runtime.cart_bytes()
        } else {
            None
        },
    };
    postcard::to_allocvec(&snapshot).map_err(|reason| MachineError::InvalidSnapshot {
        reason: format!("encode failed: {reason}"),
    })
}

pub(crate) fn decode(runtime: &mut M5Runtime, bytes: &[u8]) -> Result<(), MachineError> {
    let (version, _) = postcard::take_from_bytes::<u16>(bytes).map_err(|reason| {
        MachineError::InvalidSnapshot {
            reason: format!("decode failed: {reason}"),
        }
    })?;
    let snapshot: M5RuntimeSnapshotV6 = match version {
        5 => {
            let legacy: M5RuntimeSnapshotV5 =
                postcard::from_bytes(bytes).map_err(|reason| MachineError::InvalidSnapshot {
                    reason: format!("decode failed: {reason}"),
                })?;
            debug_assert_eq!(legacy.version, 5);
            M5RuntimeSnapshotV6 {
                version: SNAPSHOT_VERSION,
                time: legacy.time,
                model_id: legacy.model_id,
                machine: legacy.machine,
                staged_cartridge: None,
            }
        }
        SNAPSHOT_VERSION => {
            postcard::from_bytes(bytes).map_err(|reason| MachineError::InvalidSnapshot {
                reason: format!("decode failed: {reason}"),
            })?
        }
        _ => {
            return Err(MachineError::InvalidSnapshot {
                reason: format!(
                    "unsupported snapshot version {version}; expected 5 or {SNAPSHOT_VERSION}"
                ),
            });
        }
    };
    debug_assert_eq!(snapshot.version, SNAPSHOT_VERSION);
    if snapshot.machine.is_some() && snapshot.staged_cartridge.is_some() {
        return Err(MachineError::InvalidSnapshot {
            reason: "snapshot has both a live machine and a staged cartridge".to_owned(),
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
    if snapshot.machine.as_ref().is_some_and(|machine| {
        let expected = match runtime.model() {
            crate::profiles::Model::M5Ntsc => emu198x_common_sord_m5::M5Region::Ntsc,
            crate::profiles::Model::M5Pal => emu198x_common_sord_m5::M5Region::Pal,
        };
        machine.region() != expected
    }) {
        return Err(MachineError::InvalidSnapshot {
            reason: "snapshot board does not match its runtime profile".to_owned(),
        });
    }
    runtime.set_time(MachineTime::new(snapshot.time));
    let mut machine = snapshot.machine;
    if let Some(machine) = &mut machine {
        machine.cpu_mut().rehydrate_walker_sequence();
    }
    runtime.set_machine(machine);
    if let Some(cartridge) = snapshot.staged_cartridge {
        // No BIOS/live machine exists here. Preserve even an explicitly empty
        // low-level image; new-media admission rules do not apply to saves.
        runtime.insert_cartridge(cartridge);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{SNAPSHOT_VERSION, decode};
    use crate::profiles::Model;
    use crate::runtime::M5Runtime;
    use emu198x_shell::MachineError;

    #[test]
    fn decode_rejects_future_version_before_payload_decode() {
        let mut runtime = M5Runtime::blank(Model::M5Ntsc);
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
        let mut runtime = M5Runtime::blank(Model::M5Ntsc);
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
