//! Postcard-encoded snapshot envelope for the Neo Geo.
//!
//! Serialises the live machine (68000, Z80, LSPC2 with video and palette
//! RAM, YM2610, controllers, both RAMs and the memory card) so a restore
//! resumes exactly. The BIOS and cartridge are not in it: they are media,
//! and a restore takes them from the runtime it lands in.

use emu198x_shell::{MachineCore, MachineError, MachineTime};
use machine_snk_neo_geo::NeoGeo;
use serde::{Deserialize, Serialize};

use crate::runtime::NeoGeoRuntime;

/// Version 2 adds the 68000's prefetch interrupt latch. Version 1 is read
/// through the CPU's earlier layout and restores with no latched level. The
/// machine serialises positionally, so any change to its layout needs a
/// bump here.
///
/// Version 3 adds the 68000's interrupt level history. Version 2 is read
/// through the layout before it and restores with an empty history.
const SNAPSHOT_VERSION: u16 = 3;
/// The last version saved before the 68000's prefetch interrupt latch.
const BEFORE_PREFETCH_LATCH: u16 = 1;
/// The last version saved before the 68000's interrupt level history.
const BEFORE_INTERRUPT_HISTORY: u16 = 2;

/// Borrowing envelope used during encode — avoids cloning the live machine.
#[derive(Serialize)]
struct NeoGeoSnapshotRefV1<'a> {
    version: u16,
    time: u64,
    model_id: &'a str,
    machine: Option<&'a NeoGeo>,
}

/// Owning envelope used during decode.
#[derive(Deserialize)]
struct NeoGeoSnapshotV1 {
    version: u16,
    time: u64,
    model_id: String,
    machine: Option<NeoGeo>,
}

pub(crate) fn encode(runtime: &NeoGeoRuntime) -> Result<Vec<u8>, MachineError> {
    let snapshot = NeoGeoSnapshotRefV1 {
        version: SNAPSHOT_VERSION,
        time: runtime.time().get(),
        model_id: runtime.model_id(),
        machine: runtime.machine(),
    };
    postcard::to_allocvec(&snapshot).map_err(|reason| MachineError::InvalidSnapshot {
        reason: format!("encode failed: {reason}"),
    })
}

pub(crate) fn decode(runtime: &mut NeoGeoRuntime, bytes: &[u8]) -> Result<(), MachineError> {
    let (version, _) = postcard::take_from_bytes::<u16>(bytes).map_err(|reason| {
        MachineError::InvalidSnapshot {
            reason: format!("decode failed: {reason}"),
        }
    })?;
    if !matches!(
        version,
        BEFORE_PREFETCH_LATCH | BEFORE_INTERRUPT_HISTORY | SNAPSHOT_VERSION
    ) {
        return Err(MachineError::InvalidSnapshot {
            reason: format!(
                "unsupported snapshot version {version}; expected {BEFORE_PREFETCH_LATCH} to {SNAPSHOT_VERSION}"
            ),
        });
    }
    let decode = || postcard::from_bytes::<NeoGeoSnapshotV1>(bytes);
    let snapshot = match version {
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
    if snapshot.model_id != runtime.model_id() {
        return Err(MachineError::InvalidSnapshot {
            reason: format!(
                "snapshot model {} does not match runtime model {}",
                snapshot.model_id,
                runtime.model_id()
            ),
        });
    }
    runtime.set_machine(snapshot.machine)?;
    runtime.set_time(MachineTime::new(snapshot.time));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{SNAPSHOT_VERSION, decode};
    use crate::{Model, blank};
    use emu198x_shell::MachineError;

    #[test]
    fn decode_rejects_future_version_before_payload_decode() {
        let mut runtime = blank(Model::Aes);
        let future_version = SNAPSHOT_VERSION + 1;
        let bytes = postcard::to_allocvec(&future_version).expect("future version should encode");
        let err = decode(&mut runtime, &bytes).expect_err("future version should reject");
        assert!(
            matches!(err, MachineError::InvalidSnapshot { ref reason }
                if reason.contains(&format!("unsupported snapshot version {future_version}"))),
            "{err:?}"
        );
        assert!(decode(&mut runtime, &[]).is_err());
    }
}
