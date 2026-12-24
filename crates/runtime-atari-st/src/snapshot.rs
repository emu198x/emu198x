//! Postcard-encoded snapshot envelope for the Atari ST.
//!
//! Serialises the **live machine** (68000, GLUE/MMU, Shifter, MFP, ACIAs,
//! YM2149, floppy controller and disks, DMA chip, IKBD and RAM) so a restore
//! resumes exactly. TOS is firmware and stays out: the restoring runtime
//! supplies its own, which must be the image the snapshot was taken with
//! for the restore to mean anything.

use crate::machine::AtariSt;
use common_atari_st::{RasterState, Stick};
use emu198x_shell::{MachineCore, MachineError, MachineTime};
use serde::{Deserialize, Serialize};

use crate::runtime::AtariStRuntime;

/// Version 2 adds the 68000's prefetch interrupt latch. Version 1 is read
/// through the CPU's earlier layout and restores with no latched level. The
/// machine serialises positionally, so any change to its layout needs a
/// bump here.
///
/// Version 3 adds the 68000's interrupt level history. Version 2 is read
/// through the layout before it and restores with an empty history.
///
/// Version 4 appends the printer port joysticks. We write it only when the
/// four-player adapter is fitted.
///
/// Version 5 appends the GLUE's raster state, then the joysticks if fitted. We
/// write it only when a program has just changed the video timing: the rest of
/// the GLUE implies its raster state at any other time.
const SNAPSHOT_VERSION: u16 = 5;
/// The version saved with the adapter fitted and steady video timing.
const WITH_PRINTER_JOYSTICKS: u16 = 4;
/// The version saved with no adapter in the printer port.
const WITHOUT_PRINTER_JOYSTICKS: u16 = 3;
/// The last version saved before the 68000's prefetch interrupt latch.
const BEFORE_PREFETCH_LATCH: u16 = 1;
/// The last version saved before the 68000's interrupt level history.
const BEFORE_INTERRUPT_HISTORY: u16 = 2;

/// What follows the machine in a version 5 snapshot.
type Tail = (RasterState, Option<[Stick; 2]>);

/// Borrowing envelope used during encode — avoids cloning the live machine.
#[derive(Serialize)]
struct AtariStSnapshotRefV1<'a> {
    version: u16,
    time: u64,
    model_id: &'a str,
    machine: Option<&'a AtariSt>,
}

/// Owning envelope used during decode.
#[derive(Deserialize)]
struct AtariStSnapshotV1 {
    version: u16,
    time: u64,
    model_id: String,
    machine: Option<common_atari_st::AtariSt>,
}

pub(crate) fn encode(runtime: &AtariStRuntime) -> Result<Vec<u8>, MachineError> {
    let sticks = runtime.machine().and_then(AtariSt::printer_joysticks);
    let raster = runtime
        .machine()
        .and_then(|machine| machine.glue().raster_state());
    let snapshot = AtariStSnapshotRefV1 {
        version: match (raster, sticks) {
            (Some(_), _) => SNAPSHOT_VERSION,
            (None, Some(_)) => WITH_PRINTER_JOYSTICKS,
            (None, None) => WITHOUT_PRINTER_JOYSTICKS,
        },
        time: runtime.time().get(),
        model_id: runtime.model_id(),
        machine: runtime.machine(),
    };
    postcard::to_allocvec(&snapshot)
        .and_then(|bytes| match (raster, sticks) {
            (Some(raster), sticks) => postcard::to_extend(&(raster, sticks), bytes),
            (None, Some(sticks)) => postcard::to_extend(&sticks, bytes),
            (None, None) => Ok(bytes),
        })
        .map_err(|reason| MachineError::InvalidSnapshot {
            reason: format!("encode failed: {reason}"),
        })
}

pub(crate) fn decode(runtime: &mut AtariStRuntime, bytes: &[u8]) -> Result<(), MachineError> {
    let (version, _) = postcard::take_from_bytes::<u16>(bytes).map_err(|reason| {
        MachineError::InvalidSnapshot {
            reason: format!("decode failed: {reason}"),
        }
    })?;
    if !matches!(
        version,
        BEFORE_PREFETCH_LATCH
            | BEFORE_INTERRUPT_HISTORY
            | WITHOUT_PRINTER_JOYSTICKS
            | WITH_PRINTER_JOYSTICKS
            | SNAPSHOT_VERSION
    ) {
        return Err(MachineError::InvalidSnapshot {
            reason: format!(
                "unsupported snapshot version {version}; expected {BEFORE_PREFETCH_LATCH} to {SNAPSHOT_VERSION}"
            ),
        });
    }
    let decode = || postcard::take_from_bytes::<AtariStSnapshotV1>(bytes);
    let (snapshot, tail) = match version {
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
    let (raster, sticks) = match version {
        SNAPSHOT_VERSION => {
            postcard::from_bytes::<Tail>(tail).map(|(raster, sticks)| (Some(raster), sticks))
        }
        WITH_PRINTER_JOYSTICKS => {
            postcard::from_bytes::<[Stick; 2]>(tail).map(|sticks| (None, Some(sticks)))
        }
        _ => Ok((None, None)),
    }
    .map_err(|reason| MachineError::InvalidSnapshot {
        reason: format!("decode failed: {reason}"),
    })?;
    if snapshot.model_id != runtime.model_id() {
        return Err(MachineError::InvalidSnapshot {
            reason: format!(
                "snapshot model {} does not match runtime model {}",
                snapshot.model_id,
                runtime.model_id()
            ),
        });
    }
    let Some(mut machine) = snapshot.machine else {
        return Err(MachineError::InvalidSnapshot {
            reason: "the snapshot holds no machine".to_owned(),
        });
    };
    machine.glue.set_raster_state(raster);
    runtime.set_restored_machine(machine)?;
    runtime.restore_printer_joysticks(sticks);
    runtime.set_time(MachineTime::new(snapshot.time));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{SNAPSHOT_VERSION, WITH_PRINTER_JOYSTICKS, WITHOUT_PRINTER_JOYSTICKS, decode};
    use crate::{Model, blank};
    use emu198x_shell::{MachineCore, MachineError};

    #[test]
    fn decode_rejects_future_version_before_payload_decode() {
        let mut runtime = blank(Model::St520Pal);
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

    #[test]
    fn printer_joysticks_survive_a_save_and_the_adapter_survives_a_reset() {
        use crate::AtariStRuntime;
        use emu198x_shell::{InputEvent, ResetKind};

        let st = || AtariStRuntime::new(Model::St520Pal, vec![0; 0x30000]).expect("TOS");
        let press = |runtime: &mut AtariStRuntime, port, name: &'static str, pressed| {
            let event = InputEvent::Button {
                port,
                name: name.into(),
                pressed,
            };
            crate::input::apply_input_event(runtime.machine_mut().expect("machine"), &event);
        };
        let mut source = st();
        press(&mut source, 3, "up", true);
        let plain = source.snapshot().expect("save");
        assert_eq!(
            plain,
            st().snapshot().expect("save"),
            "port 3 needs the adapter"
        );
        assert_eq!(plain[0], WITHOUT_PRINTER_JOYSTICKS as u8);

        source.set_parallel_joysticks(true);
        press(&mut source, 3, "up", true);
        press(&mut source, 4, "fire", true);
        let saved = source.snapshot().expect("save");
        assert_eq!(saved[0], WITH_PRINTER_JOYSTICKS as u8);
        let mut restored = st();
        restored.restore(&saved).expect("restore");
        assert_eq!(restored.snapshot().expect("save again"), saved);
        for runtime in [&mut source, &mut restored] {
            press(runtime, 3, "left", true);
            press(runtime, 4, "fire", false);
        }
        assert_eq!(
            restored.snapshot().expect("save"),
            source.snapshot().expect("save")
        );
        assert!(st().restore(&saved[..saved.len() - 1]).is_err());

        for kind in [ResetKind::Soft, ResetKind::Hard] {
            source.reset(kind);
            let fitted = source.machine().expect("machine").printer_joysticks();
            assert!(fitted.is_some(), "{kind:?} reset keeps the adapter");
        }
        source.restore(&plain).expect("restore");
        assert!(!source.parallel_joysticks());
    }

    /// A program that opens the right border of every line, saved in the middle
    /// of doing so, carries on exactly.
    #[test]
    fn a_save_between_video_timing_changes_resumes_exactly() {
        use crate::AtariStRuntime;

        // move.w #$2700,sr; lea $ffff820a.w,a0; loop: move.b #0,(a0);
        // move.b #2,(a0); 116 nops; bra.s loop, which is one 512-cycle line.
        let mut rom = vec![0; 0x3_0000];
        let mut program = vec![0x00, 0x00, 0x80, 0x00, 0x00, 0xFC, 0x00, 0x08];
        program.extend([0x46, 0xFC, 0x27, 0x00, 0x41, 0xF8, 0x82, 0x0A]);
        program.extend([0x10, 0xBC, 0x00, 0x00, 0x10, 0xBC, 0x00, 0x02]);
        for _ in 0..115 {
            program.extend([0x4E, 0x71]);
        }
        program.extend([0x60, 0x00, 0xFF, 0x10]);
        rom[..program.len()].copy_from_slice(&program);
        let st = || AtariStRuntime::new(Model::St520Pal, rom.clone()).expect("TOS");

        for parallel in [false, true] {
            let mut source = st();
            source.set_parallel_joysticks(parallel);
            let mut saved_mid_change = 0;
            for _ in 0..600 {
                // Seven cycles apart covers every phase of the line.
                for _ in 0..7 {
                    source.machine_mut().expect("machine").tick();
                }
                let saved = source.snapshot().expect("save");
                saved_mid_change += usize::from(saved[0] == SNAPSHOT_VERSION as u8);
                let mut restored = st();
                restored.restore(&saved).expect("restore");
                assert_eq!(restored.snapshot().expect("save again"), saved);
                for _ in 0..40 {
                    source.machine_mut().expect("machine").tick();
                    restored.machine_mut().expect("machine").tick();
                }
                assert_eq!(
                    restored.snapshot().expect("save"),
                    source.snapshot().expect("save")
                );
            }
            assert!(saved_mid_change > 0, "some saves fall between the writes");
        }
    }

    #[test]
    fn decode_rejects_another_models_snapshot_and_an_empty_one() {
        let snapshot = blank(Model::St520Pal).snapshot().expect("encode");
        let mut runtime = blank(Model::St1040Pal);
        let err = runtime.restore(&snapshot).expect_err("model mismatch");
        assert!(
            matches!(err, MachineError::InvalidSnapshot { ref reason } if reason.contains("does not match")),
            "{err:?}"
        );
        let mut runtime = blank(Model::St520Pal);
        let err = runtime.restore(&snapshot).expect_err("no machine");
        assert!(
            matches!(err, MachineError::InvalidSnapshot { ref reason } if reason.contains("no machine")),
            "{err:?}"
        );
    }
}

#[cfg(test)]
mod board_payload_tests {
    use super::*;
    use crate::Model;
    #[test]
    fn foreign_hardware_under_matching_header_is_rejected_without_mutation() {
        for selected in Model::ALL {
            let mut runtime = AtariStRuntime::new(selected, vec![0; 0x30000]).expect("TOS");
            let before = runtime.snapshot().expect("before");
            for foreign in Model::ALL {
                if selected == foreign {
                    continue;
                }
                let machine = AtariSt::new(
                    foreign.machine_model(),
                    foreign.standard(),
                    common_atari_st::Monitor::Colour,
                    vec![0; 0x30000],
                )
                .expect("foreign board");
                let data = postcard::to_allocvec(&AtariStSnapshotRefV1 {
                    version: WITHOUT_PRINTER_JOYSTICKS,
                    time: 1234,
                    model_id: selected.model_id(),
                    machine: Some(&machine),
                })
                .expect("forged snapshot");
                assert!(runtime.restore(&data).is_err());
                assert!(runtime.snapshot().expect("after") == before);
            }
        }
    }
}
