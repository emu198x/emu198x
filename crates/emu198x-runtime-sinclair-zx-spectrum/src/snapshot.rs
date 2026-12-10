//! Postcard-encoded snapshot envelope for the generic Spectrum runtime.
//!
//! Splits the snapshot/restore plumbing out of `runtime.rs` so the
//! versioned envelope and the encode/decode machinery have one home.
//! `MachineCore::snapshot` and `MachineCore::restore` are thin
//! delegators that call into [`encode`] and [`decode`].
//!
//! The envelope is generic over the wrapped machine `M`: `M: Serialize`
//! threads through the borrowed reference encoder, and a separate
//! owned form (with `M: Deserialize<'de>`) drives the decoder.

use emu198x_shell::{MachineCore, MachineError, MachineTime};
use serde::{Deserialize, Serialize};

use crate::runtime::{DiskCacheEntry, SpectrumMachine, SpectrumRuntime};

/// Snapshot envelope version. Bumped when the envelope schema
/// changes in a breaking way. Decoding rejects unknown versions
/// with a loud `InvalidSnapshot` rather than risking a field-shape
/// mismatch downstream.
///
/// **Version 1** (legacy): version + profile_id + time + keyboard_rows
/// + machine.
///
/// **Version 2** (Seam 3, 2026-05-20): added `disk_images`
/// so a +3 snapshot taken with a disk mounted comes back with the
/// disk still inserted. The FDC's `disks` field stays
/// `#[serde(skip)]` (large, not all reconstructible from disk
/// state alone); the runtime caches the raw bytes alongside and
/// replays the insertion through `load_disk_image` after restore.
///
/// **Version 3**: preserves the explicit identity of an accepted Z80
/// NMI or maskable-interrupt response. Version 2 could serialise a
/// response in progress, but could not distinguish its skipped static
/// walker sequence after decode, so it is rejected.
///
/// **Version 4**: every Spectrum-family machine carries the
/// tape's `StopRelease` state (#1633), so a snapshot taken in the frame
/// after the tape stops still releases the input on time. Postcard is
/// positional, so version 3 machines no longer decode and are rejected.
/// **Version 5**: the FDC carries live mounted disks, protection and write
/// transfer state. Version 4 is rejected before decode; its raw image cache
/// cannot represent writes. Approved for the first +3 ROM SAVE qualification.
/// **Version 6**: the FDC preserves per-sector read progress and
/// encountered status separately from future sectors. Version 5 lacks that
/// positional controller state and is rejected before payload decode.
/// **Version 7** (approved2026-10-20): preserves external FDC READY levels,
/// sampled levels and polling phase. Version6 is rejected before positional
/// decode; reconstructing inputs would lose pending attention or invent events.
/// **Version 8** (approved2026-10-20): preserves independent FDC TS inputs.
/// Version7 is rejected before decode; image geometry cannot reconstruct
/// the machine's drive-interface wiring or an explicitly supplied level.
/// **Version 9** (approved2026-10-20): preserves independent SDS Track Zero,
/// Write Protect and Fault samples. Version8 is rejected before positional
/// decode; empty and absent mechanisms cannot reconstruct supplied samples.
/// **Version 10** (approved2026-10-21): preserves the FDC's programmed
/// non-DMA mode. Version9 is rejected before positional decode; reconstructing
/// it from the current command would lose persistent Specify configuration.
/// **Version 11** (approved2026-10-22): preserves programmed FDC SRT and
/// independent paced Seek/Recalibrate motion, including fractional phase.
/// Version10 lacks that positional state and is rejected before decoding.
/// **Version 12** (2026-10-24): the µPD765A no longer carries the +3's
/// wiring. Its `enabled` flag is gone (the core decodes the FDC's ports
/// and ticks it only on a +3), and it stores the rate its host ticks it
/// at. Version 11 has the flag where version 12 does not, so it is
/// rejected before positional decode.
/// **Version 13**: the 48K- and 128K-class machines carry a Kempston mouse.
/// Version 12 lacks that positional state and is rejected before decoding.
/// **Version 14**: the 48K-, 128K- and Amstrad-class machines carry a
/// Multiface, its ROM, RAM and paging state. Version 13 lacks it and is
/// rejected before decoding.
/// **Version 15**: the 48K- and 128K-class machines carry an Interface 1,
/// its ROM, paging state and Microdrive cartridges. Version 14 lacks it and is
/// rejected before decoding.
/// **Version 16**: the 48K-, 128K- and Amstrad-class machines carry a
/// DivMMC: its EEPROM, RAM, paging and SPI state. The SD card's contents
/// are host media and stay out of the snapshot; a restore keeps the card
/// that is inserted. Version 15 lacks it and is rejected before decoding.
/// **Version 17** (approved 2026-10-30): preserves the ULA's pending
/// fetches, border output latch, VidEN and falling-edge phase/address.
/// Version 16 omits these causal states and cannot resume exact output;
/// reject it before positional payload decoding.
/// **Version 19** (approved 2026-11-03): the 48K- and 128K-class ULAs carry
/// snow state (the row a snowed fetch pair reads, and whether a refresh is
/// under way), from the shared ULA engine 0.3. Version 17 lacks it and is
/// rejected before decoding. 18 is skipped because it is the Timex's.
const SNAPSHOT_VERSION: u32 = 19;
// Approved 2026-11-03 after the snow fix: physical owners add an independent
// board tag at v20. Amstrad also uses v20 for its physical WAIT state;
// Timex keeps v18 and other profiles keep v19.
const PHYSICAL_BOARD_SNAPSHOT_VERSION: u32 = 20;
// Approved physical WAIT output changes the Amstrad chip payload.
const AMSTRAD_SNAPSHOT_VERSION: u32 = 20;
const TIMEX_SNAPSHOT_VERSION: u32 = 18;
// Beta Disk snapshots append the spindle phase. The machine prefix is the
// same as version 19, which decodes with an index phase of zero.
const BETA_DISK_SNAPSHOT_VERSION: u32 = 21;
// +3 v25 permits a pending initial Write Data search. v24 added searches
// after a completed Read Data sector.
// v23 first stored initial MFM Read Data searches, and v22 stored Read ID.
// v20 has the same controller prefix and starts at index from the saved latch.
const PLUS3_READ_ID_SNAPSHOT_VERSION: u32 = 22;
const PLUS3_INITIAL_READ_DATA_SNAPSHOT_VERSION: u32 = 23;
const PLUS3_READ_DATA_CONTINUATION_SNAPSHOT_VERSION: u32 = 24;
const PLUS3_SNAPSHOT_VERSION: u32 = 25;

fn version_for_profile(profile: &str) -> u32 {
    match crate::Model::ALL
        .into_iter()
        .find(|model| model.profile_id() == profile)
    {
        Some(model) if model.physical_board().is_some() => PHYSICAL_BOARD_SNAPSHOT_VERSION,
        Some(crate::Model::TimexTC2048 | crate::Model::TimexTC2068 | crate::Model::TimexTS2068) => {
            TIMEX_SNAPSHOT_VERSION
        }
        Some(crate::Model::SpectrumPlus2A | crate::Model::SpectrumPlus2B) => {
            AMSTRAD_SNAPSHOT_VERSION
        }
        Some(crate::Model::SpectrumPlus3) => PLUS3_SNAPSHOT_VERSION,
        Some(crate::Model::Pentagon128 | crate::Model::ScorpionZS256) => BETA_DISK_SNAPSHOT_VERSION,
        _ => SNAPSHOT_VERSION,
    }
}

/// Borrowed snapshot envelope used by [`encode`]. Generic over any
/// `M: Serialize`; the `SpectrumMachine` bound is enforced at the
/// `encode`/`decode` entry points so the envelope stays usable from
/// pure-serde contexts.
#[derive(Serialize)]
struct SpectrumRuntimeSnapshotRefV7<'a, M: Serialize> {
    version: u32,
    profile_id: &'a str,
    time: MachineTime,
    keyboard_rows: [u8; 8],
    machine: &'a M,
    disk_images: &'a [DiskCacheEntry],
}

/// Owned snapshot envelope used by [`decode`]. Generic over any
/// `M: Deserialize<'de>`.
#[derive(Deserialize)]
struct SpectrumRuntimeSnapshotV7<M> {
    version: u32,
    profile_id: String,
    time: MachineTime,
    keyboard_rows: [u8; 8],
    machine: M,
    /// Original input images retained for source identity. Mounted live
    /// media in the machine is authoritative; restore must not replay these.
    /// Tape-only variants encode an empty vec.
    #[serde(default)]
    disk_images: Vec<DiskCacheEntry>,
}

/// Encode a runtime as postcard bytes. Caller-side error type is
/// [`MachineError::InvalidSnapshot`] with the postcard reason.
pub(crate) fn encode<M: SpectrumMachine>(
    runtime: &SpectrumRuntime<M>,
) -> Result<Vec<u8>, MachineError> {
    let version = version_for_profile(runtime.profile().profile_id.as_str());
    let mut encoded = postcard::to_allocvec(&SpectrumRuntimeSnapshotRefV7 {
        version,
        profile_id: runtime.profile().profile_id.as_str(),
        time: runtime.time_value(),
        keyboard_rows: *runtime.keyboard_rows(),
        machine: runtime.machine(),
        disk_images: runtime.disk_images(),
    })
    .map_err(|reason| MachineError::InvalidSnapshot {
        reason: format!("encode failed: {reason}"),
    })?;
    if version == BETA_DISK_SNAPSHOT_VERSION {
        let phase = runtime.machine().beta_disk_index_phase().ok_or_else(|| {
            MachineError::InvalidSnapshot {
                reason: "Beta Disk phase unavailable".to_owned(),
            }
        })?;
        encoded = postcard::to_extend(&phase, encoded).map_err(|reason| {
            MachineError::InvalidSnapshot {
                reason: format!("encode failed: {reason}"),
            }
        })?;
    }
    if version == PLUS3_SNAPSHOT_VERSION {
        let timing = runtime.machine().plus3_read_id_timing().ok_or_else(|| {
            MachineError::InvalidSnapshot {
                reason: "floppy search timing unavailable".to_owned(),
            }
        })?;
        encoded = postcard::to_extend(&timing, encoded).map_err(|reason| {
            MachineError::InvalidSnapshot {
                reason: format!("encode floppy search timing failed: {reason}"),
            }
        })?;
    }
    Ok(encoded)
}

/// Decode postcard bytes into a runtime. Validates the version and
/// the profile identifier; restores the machine state, the keyboard
/// matrix, and the time stamp atomically. After restoring the matrix
/// the cached rows are pushed back into the machine so its scan
/// register matches the runtime cache.
pub(crate) fn decode<M: SpectrumMachine>(
    runtime: &mut SpectrumRuntime<M>,
    bytes: &[u8],
) -> Result<(), MachineError> {
    let (version, _) = postcard::take_from_bytes::<u32>(bytes).map_err(|reason| {
        MachineError::InvalidSnapshot {
            reason: format!("decode failed: {reason}"),
        }
    })?;

    let expected_version = version_for_profile(runtime.profile().profile_id.as_str());
    let legacy_beta = expected_version == BETA_DISK_SNAPSHOT_VERSION && version == SNAPSHOT_VERSION;
    let legacy_plus3_without_timing =
        expected_version == PLUS3_SNAPSHOT_VERSION && version == AMSTRAD_SNAPSHOT_VERSION;
    let legacy_plus3_with_timing = expected_version == PLUS3_SNAPSHOT_VERSION
        && matches!(
            version,
            PLUS3_READ_ID_SNAPSHOT_VERSION
                | PLUS3_INITIAL_READ_DATA_SNAPSHOT_VERSION
                | PLUS3_READ_DATA_CONTINUATION_SNAPSHOT_VERSION
        );
    if version != expected_version
        && !legacy_beta
        && !legacy_plus3_without_timing
        && !legacy_plus3_with_timing
    {
        return Err(MachineError::InvalidSnapshot {
            reason: format!("unsupported snapshot version {version}; expected {expected_version}"),
        });
    }

    let (mut snapshot, remaining): (SpectrumRuntimeSnapshotV7<M>, _) =
        postcard::take_from_bytes(bytes).map_err(|reason| MachineError::InvalidSnapshot {
            reason: format!("decode failed: {reason}"),
        })?;
    debug_assert_eq!(snapshot.version, version);

    if snapshot.profile_id != runtime.profile().profile_id.as_str() {
        return Err(MachineError::InvalidSnapshot {
            reason: format!(
                "snapshot profile {} does not match runtime profile {}",
                snapshot.profile_id,
                runtime.profile().profile_id.as_str()
            ),
        });
    }

    if !runtime.machine().accepts_restored(&snapshot.machine) {
        return Err(MachineError::InvalidSnapshot {
            reason: format!(
                "snapshot holds another board's state for profile {}",
                runtime.profile().profile_id.as_str()
            ),
        });
    }

    if legacy_beta {
        snapshot
            .machine
            .restore_legacy_beta_firmware(runtime.machine());
    }
    if version == BETA_DISK_SNAPSHOT_VERSION {
        let (phase, trailing) = postcard::take_from_bytes(remaining).map_err(|reason| {
            MachineError::InvalidSnapshot {
                reason: format!("decode Beta Disk phase failed: {reason}"),
            }
        })?;
        if !trailing.is_empty()
            || !snapshot.disk_images.is_empty()
            || !snapshot.machine.restore_beta_disk_index_phase(phase)
        {
            return Err(MachineError::InvalidSnapshot {
                reason: "invalid Beta Disk snapshot state".to_owned(),
            });
        }
    }

    if expected_version == PLUS3_SNAPSHOT_VERSION {
        let (timing, trailing) = if legacy_plus3_without_timing {
            (None, remaining)
        } else {
            let (timing, trailing) = postcard::take_from_bytes(remaining).map_err(|reason| {
                MachineError::InvalidSnapshot {
                    reason: format!("decode floppy search timing failed: {reason}"),
                }
            })?;
            (Some(timing), trailing)
        };
        if !trailing.is_empty() || !snapshot.machine.restore_plus3_read_id_timing(timing) {
            return Err(MachineError::InvalidSnapshot {
                reason: "invalid floppy search snapshot state".to_owned(),
            });
        }
    }

    let card = runtime
        .machine_mut()
        .divmmc_mut()
        .and_then(|divmmc| divmmc.card.eject());
    runtime.set_machine(snapshot.machine);
    if let (Some(card), Some(divmmc)) = (card, runtime.machine_mut().divmmc_mut()) {
        divmmc.card.restore_contents(card);
    }
    runtime.set_time(snapshot.time);
    runtime.set_keyboard_rows(snapshot.keyboard_rows);
    let rows = *runtime.keyboard_rows();
    runtime.machine_mut().set_keyboard_rows(&rows);
    runtime.machine_mut().after_restore();
    // Validate cached source slots against the serialized live controller.
    // Original source bytes must never replace modified mounted media.
    runtime.restore_disk_images(snapshot.disk_images)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Model;
    use crate::SpectrumIssue3Ram48kRuntime;
    use crate::variants::{Spectrum128kRuntime, SpectrumPlus3Runtime};
    use emu198x_machine_sinclair_zx_spectrum_128k::Spectrum128K;
    use emu198x_machine_sinclair_zx_spectrum_plus3::SpectrumPlus3;
    use emu198x_shell::MachineCore;

    #[test]
    fn legacy_pentagon_snapshot_starts_at_a_fresh_index_with_host_firmware() {
        use crate::Pentagon128Runtime;

        let old = Pentagon128Runtime::blank();
        let bytes = postcard::to_allocvec(&SpectrumRuntimeSnapshotRefV7 {
            version: SNAPSHOT_VERSION,
            profile_id: Model::Pentagon128.profile_id(),
            time: MachineTime::default(),
            keyboard_rows: *old.keyboard_rows(),
            machine: old.machine(),
            disk_images: &[],
        })
        .expect("encode the legacy save");

        let mut live = Pentagon128Runtime::blank();
        live.machine_mut().memory.set_trdos_rom(&[0xc9; 16_384]);
        assert!(live.machine_mut().beta.restore_index_phase(699_999));
        live.restore(&bytes).expect("load the legacy save");

        assert_eq!(live.machine().beta.index_phase(), 0);
        assert_eq!(live.machine().memory.read_trdos_rom(0), 0xc9);
    }

    fn synthetic_envelope(profile_id: &str, version: u32) -> Vec<u8> {
        // Hand-rolled envelope around a default-constructed 128K so we
        // can flip individual fields (version, profile_id) and exercise
        // the corresponding decode error paths without needing to touch
        // the real envelope schema.
        let machine = Spectrum128K::new();
        postcard::to_allocvec(&SpectrumRuntimeSnapshotRefV7 {
            version,
            profile_id,
            time: MachineTime::default(),
            keyboard_rows: [0xFF; 8],
            machine: &machine,
            disk_images: &[],
        })
        .expect("synthetic envelope should encode")
    }

    #[test]
    fn decode_rejects_completely_corrupt_bytes() {
        let mut runtime = SpectrumIssue3Ram48kRuntime::blank();
        let err = runtime
            .restore(&[0xFFu8; 8])
            .expect_err("corrupt postcard bytes must not decode");
        assert!(matches!(err, MachineError::InvalidSnapshot { .. }));
    }

    #[test]
    fn decode_rejects_unsupported_snapshot_version() {
        let bytes = synthetic_envelope(Model::Spectrum128KPal.profile_id(), SNAPSHOT_VERSION + 1);
        let mut runtime = Spectrum128kRuntime::new(Model::Spectrum128KPal, Spectrum128K::new());
        let err = runtime
            .restore(&bytes)
            .expect_err("future snapshot versions must be rejected");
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
    fn decode_rejects_version_2_before_payload_decode() {
        let bytes = postcard::to_allocvec(&2_u32).expect("legacy version should encode");
        let mut runtime = SpectrumIssue3Ram48kRuntime::blank();
        let err = runtime
            .restore(&bytes)
            .expect_err("version 2 snapshots must be rejected");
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

    #[test]
    fn decode_rejects_version_4_before_payload_decode() {
        let mut runtime = crate::SpectrumIssue3Ram48kRuntime::blank();
        let bytes = postcard::to_allocvec(&4_u32).expect("version encodes");
        let error = decode(&mut runtime, &bytes).expect_err("old version must be rejected");
        assert!(
            error
                .to_string()
                .contains("unsupported snapshot version 4; expected 20")
        );
    }

    #[test]
    fn decode_rejects_version_5_before_payload_decode_without_changing_runtime() {
        let mut runtime = SpectrumPlus3Runtime::blank();
        let before = runtime
            .snapshot()
            .expect("snapshot before rejected restore");
        let bytes = postcard::to_allocvec(&5_u32).expect("version encodes");
        let error = runtime
            .restore(&bytes)
            .expect_err("version 5 lacks current read progress");
        assert!(
            error
                .to_string()
                .contains("unsupported snapshot version 5; expected 25")
        );
        assert_eq!(runtime.snapshot().expect("runtime unchanged"), before);
    }

    #[test]
    fn decode_rejects_profile_mismatch_within_generic_envelope() {
        // Profile-id mismatch covers the generic decode arm without
        // needing two physically-distinct machine types.
        let bytes = synthetic_envelope("not-a-real-profile", SNAPSHOT_VERSION);
        let mut runtime = Spectrum128kRuntime::new(Model::Spectrum128KPal, Spectrum128K::new());
        let err = runtime
            .restore(&bytes)
            .expect_err("profile-id mismatch must be rejected");
        match err {
            MachineError::InvalidSnapshot { reason } => {
                assert!(
                    reason.contains("snapshot profile") && reason.contains("does not match"),
                    "unexpected reason: {reason}"
                );
            }
            other => panic!("expected InvalidSnapshot, got {other:?}"),
        }
    }

    /// Constructs a minimal valid DSK image — 1 side, 1 track, 0
    /// sectors — so `emu198x_nec_upd765a::dsk::parse` accepts it without
    /// pulling in a real fixture file. The track has no sectors, so
    /// the parser produces a default `DiskTrack`. Enough to exercise
    /// the load-cache-snapshot-restore path; not enough to actually
    /// boot anything.
    fn synthetic_minimal_dsk() -> Vec<u8> {
        const HEADER_LEN: usize = 256;
        const TRACK_LEN: usize = 256;
        let mut data = vec![0u8; HEADER_LEN + TRACK_LEN];
        // Standard DSK signature (first 8 bytes of the 0x22-byte sig
        // are enough — the parser only checks `starts_with(b"MV - CPC")`).
        data[..8].copy_from_slice(b"MV - CPC");
        data[0x30] = 1; // tracks per side
        data[0x31] = 1; // sides
        data[0x32..0x34].copy_from_slice(&(TRACK_LEN as u16).to_le_bytes());
        // Track-Info header at offset 256
        data[HEADER_LEN..HEADER_LEN + 12].copy_from_slice(b"Track-Info\r\n");
        // sector_count = 0 → parse_track returns DiskTrack::default()
        data
    }

    /// A +3 runtime snapshot retains its mounted media. The serialized
    /// controller is authoritative even when original source bytes are cached.
    #[test]
    fn snapshot_restore_preserves_mounted_disk_on_plus3() {
        use emu198x_shell::{MachineCore, MediaImage, MediaKind, MediaSet};

        let mut original = SpectrumPlus3Runtime::new(Model::SpectrumPlus3, SpectrumPlus3::new());
        let dsk = synthetic_minimal_dsk();
        let mut media = MediaSet::new();
        media.push(MediaImage::new("disk-a", MediaKind::Disk, &dsk));
        original.load_media(&media).expect("disk should load");
        assert!(
            original.machine().fdc.has_disk(0),
            "disk must be mounted after load_media"
        );

        let bytes = original
            .snapshot()
            .expect("Plus3 snapshot with disk should encode");

        let mut restored = SpectrumPlus3Runtime::new(Model::SpectrumPlus3, SpectrumPlus3::new());
        assert!(
            !restored.machine().fdc.has_disk(0),
            "fresh runtime must not have a disk yet"
        );

        restored.restore(&bytes).expect("snapshot should decode");
        assert!(
            restored.machine().fdc.has_disk(0),
            "disk must survive snapshot restore — Seam 3 of \
             decisions/spectrum-architecture-review.md"
        );
    }

    #[test]
    fn encode_and_decode_round_trip_on_plus_runtime() {
        // Round-trips through the generic envelope on a non-128K, non-48K
        // variant so the whole serde-generic path stays exercised even
        // when the Plus3-specific runtime is constructed.
        let runtime = SpectrumPlus3Runtime::new(Model::SpectrumPlus3, SpectrumPlus3::new());
        let bytes = runtime.snapshot().expect("Plus3 snapshot should encode");

        let mut restored = SpectrumPlus3Runtime::new(Model::SpectrumPlus3, SpectrumPlus3::new());
        restored
            .restore(&bytes)
            .expect("Plus3 snapshot should round-trip through the generic envelope");
    }
    fn writable_sector_runtime(writable: bool) -> (SpectrumPlus3Runtime, Vec<u8>) {
        use emu198x_shell::{MediaImage, MediaKind, MediaSet};
        let mut dsk = synthetic_minimal_dsk();
        dsk.resize(1024, 0xe5);
        dsk[0x32..0x34].copy_from_slice(&768_u16.to_le_bytes());
        dsk[0x114] = 2;
        dsk[0x115] = 1;
        dsk[0x118..0x120].copy_from_slice(&[0, 0, 1, 2, 0, 0, 0, 2]);
        let mut runtime = SpectrumPlus3Runtime::new(Model::SpectrumPlus3, SpectrumPlus3::new());
        let mut media = MediaSet::new();
        media.push(MediaImage::new("disk-a", MediaKind::Disk, &dsk).writable(writable));
        runtime.load_media(&media).expect("mount sector");
        (runtime, dsk)
    }

    fn send_fdc_command(runtime: &mut SpectrumPlus3Runtime, command: &[u8]) {
        for &byte in command {
            runtime.machine_mut().fdc.write_data(byte);
        }
    }

    fn send_fdc_bytes(runtime: &mut SpectrumPlus3Runtime, bytes: &[u8]) {
        for &byte in bytes {
            for _ in 0..5000 {
                if runtime.machine().fdc.read_status() & 0x80 != 0 {
                    break;
                }
                runtime.machine_mut().fdc.tick();
            }
            assert_eq!(runtime.machine().fdc.read_status() & 0xf0, 0xb0);
            runtime.machine_mut().fdc.write_data(byte);
            for _ in 0..114 {
                runtime.machine_mut().fdc.tick();
            }
        }
    }

    fn drain_fdc_result(runtime: &mut SpectrumPlus3Runtime) -> Vec<u8> {
        assert_eq!(runtime.machine().fdc.read_status() & 0xf0, 0xd0);
        (0..7)
            .map(|_| runtime.machine_mut().fdc.read_data())
            .collect()
    }

    fn read_fdc_byte(runtime: &mut SpectrumPlus3Runtime) -> u8 {
        for _ in 0..10_000 {
            if runtime.machine().fdc.read_status() & 0x80 != 0 {
                return runtime.machine_mut().fdc.read_data();
            }
            assert_eq!(runtime.machine().fdc.read_status(), 0x70);
            runtime.machine_mut().fdc.tick();
        }
        panic!("read byte deadline");
    }

    fn assert_saved_bytes(runtime: &mut SpectrumPlus3Runtime, expected: &[u8]) {
        send_fdc_command(runtime, &[0x46, 0, 0, 0, 1, 2, 1, 0x2a, 0xff]);
        let observed: Vec<_> = (0..512).map(|_| read_fdc_byte(runtime)).collect();
        assert_eq!(observed, expected);
        let _ = drain_fdc_result(runtime);
    }

    fn two_sector_read_runtime(opcode: u8, first_crc: bool) -> (SpectrumPlus3Runtime, Vec<u8>) {
        use emu198x_shell::{MediaImage, MediaKind, MediaSet};
        let mut dsk = synthetic_minimal_dsk();
        dsk.resize(1536, 0);
        dsk[0x32..0x34].copy_from_slice(&1280_u16.to_le_bytes());
        dsk[0x114] = 2;
        dsk[0x115] = 2;
        let deleted = if opcode == 0x4c { 0x40 } else { 0 };
        let crc = if first_crc { 0x20 } else { 0 };
        dsk[0x118..0x120].copy_from_slice(&[0, 0, 1, 2, crc, deleted | crc, 0, 2]);
        dsk[0x120..0x128].copy_from_slice(&[0, 0, 2, 2, 0, deleted, 0, 2]);
        dsk[512..1024].fill(0x21);
        dsk[1024..1536].fill(0x22);
        let mut runtime = SpectrumPlus3Runtime::blank();
        let mut media = MediaSet::new();
        media.push(MediaImage::new("disk-a", MediaKind::Disk, &dsk));
        runtime.load_media(&media).expect("mount two sectors");
        (runtime, dsk)
    }

    fn await_fdc_read_request(runtime: &mut SpectrumPlus3Runtime) {
        for _ in 0..10_000 {
            if runtime.machine().fdc.read_status() & 0x80 != 0 {
                assert_eq!(runtime.machine().fdc.read_status(), 0xf0);
                return;
            }
            assert_eq!(runtime.machine().fdc.read_status(), 0x70);
            runtime.machine_mut().fdc.tick();
        }
        panic!("read request deadline");
    }

    // #1880: native-state invariants for the observed field boundary cases.
    // Direct peripheral host with blank ROMs, not guest-loading qualification.
    #[derive(Clone)]
    struct NativeReadFieldCase {
        name: &'static str,
        command_n: u8,
        recorded_n: u8,
        dtl: u8,
        lengths: Vec<usize>,
        ids: Vec<u8>,
        eot: u8,
        missing: bool,
    }

    fn native_read_field_cases() -> Vec<NativeReadFieldCase> {
        let single = |name, command_n, recorded_n, dtl, length| NativeReadFieldCase {
            name,
            command_n,
            recorded_n,
            dtl,
            lengths: vec![length],
            ids: vec![1],
            eot: 1,
            missing: false,
        };
        let mut cases = vec![
            single("n0-dtl1", 0, 0, 1, 128),
            single("n0-dtl127", 0, 0, 127, 128),
            single("n5", 5, 5, 255, 4096),
            single("command0-recorded2", 0, 2, 255, 512),
            single("command2-recorded0", 2, 0, 255, 128),
            single("represented0", 2, 2, 255, 0),
            single("represented128", 2, 2, 255, 128),
            single("represented768", 2, 2, 255, 768),
        ];
        for (name, ids, eot) in [
            ("reversed-eot2", vec![2, 1], 2),
            ("duplicate-eot2", vec![1, 1], 2),
            ("forward-eot3", vec![1, 2], 3),
            ("reversed-eot3", vec![2, 1], 3),
        ] {
            cases.push(NativeReadFieldCase {
                name,
                command_n: 2,
                recorded_n: 2,
                dtl: 255,
                lengths: vec![512, 512],
                ids,
                eot,
                missing: false,
            });
        }
        let mut missing = single("missing-entry", 2, 2, 255, 512);
        missing.missing = true;
        cases.push(missing);
        cases
    }

    fn native_field_artifact(name: &str, bytes: &[u8]) {
        use std::io::Write;
        if let Some(directory) = std::env::var_os("READ_TRACK_NATIVE_ARTIFACTS") {
            let path = std::path::Path::new(&directory).join(name);
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .expect("new evidence artifact");
            file.write_all(bytes).expect("write evidence artifact");
        }
    }

    fn native_field_runtime(
        case: &NativeReadFieldCase,
    ) -> (SpectrumPlus3Runtime, Vec<u8>, Vec<u8>) {
        use emu198x_shell::{MediaImage, MediaKind, MediaSet};
        let (_, template) = two_sector_read_runtime(0x42, false);
        let mut image =
            emu198x_nec_upd765a::dsk::parse(&template).expect("existing fixture template");
        let sector = image.tracks[0][0].sectors[0].clone();
        image.tracks[0][0].sectors = case
            .ids
            .iter()
            .enumerate()
            .map(|(i, &id)| {
                let mut next = sector.clone();
                next.id = id;
                next.n = case.recorded_n;
                next.data = vec![0x21 + i as u8; case.lengths[i]];
                next
            })
            .collect();
        // An unvisited canary makes even an empty-field live image differ from
        // the cached source without changing the visited field's shape.
        if case.lengths == [0] {
            let mut canary = sector;
            canary.id = 254;
            canary.data = vec![0xb1; 128];
            image.tracks[0][0].sectors.push(canary);
        }
        let source =
            emu198x_nec_upd765a::dsk::encode_extended(&image).expect("authored EDSK source");
        let mut live = emu198x_nec_upd765a::dsk::parse(&source).expect("source codec round trip");
        assert_eq!(
            postcard::to_allocvec(&live).expect("decoded fixture"),
            postcard::to_allocvec(&image).expect("authored fixture")
        );
        if case.missing {
            live.tracks[0].clear();
        } else {
            let marked = live.tracks[0][0]
                .sectors
                .iter_mut()
                .find(|s| !s.data.is_empty())
                .expect("live canary");
            marked.data[0] ^= 0x80;
        }
        let live_bytes = postcard::to_allocvec(&live).expect("live image identity");
        assert_ne!(
            live_bytes,
            postcard::to_allocvec(&image).expect("source model"),
            "fixture must expose accidental source replay"
        );
        let mut runtime = SpectrumPlus3Runtime::blank();
        let mut media = MediaSet::new();
        media.push(MediaImage::new("disk-a", MediaKind::Disk, &source));
        runtime.load_media(&media).expect("mount authored source");
        runtime.machine_mut().fdc.insert_disk(0, live);
        send_fdc_command(
            &mut runtime,
            &[0x42, 0, 0, 0, 1, case.command_n, case.eot, 42, case.dtl],
        );
        (runtime, source, live_bytes)
    }

    fn native_field_drain(runtime: &mut SpectrumPlus3Runtime) -> (Vec<u8>, Vec<u8>) {
        let mut data = Vec::new();
        while runtime.machine().fdc.read_status() & 0x20 != 0 {
            assert!(data.len() < 16384, "bounded Read Track payload");
            data.push(read_fdc_byte(runtime));
        }
        (data, drain_fdc_result(runtime))
    }

    fn native_field_recover(runtime: &mut SpectrumPlus3Runtime, source: &[u8], live: &[u8]) -> u8 {
        assert_eq!(runtime.machine().fdc.read_status(), 0x80);
        assert_eq!(
            runtime.disk_images()[0].bytes,
            source,
            "original source bytes are immutable"
        );
        assert_eq!(
            postcard::to_allocvec(
                &runtime
                    .machine()
                    .fdc
                    .disk_for_export(0)
                    .expect("live mounted disk")
            )
            .expect("live disk bytes"),
            live,
            "restore must not replay cached source"
        );
        send_fdc_command(runtime, &[4, 0]);
        assert_eq!(runtime.machine().fdc.read_status(), 0xd0);
        let recovery = runtime.machine_mut().fdc.read_data();
        assert_eq!(runtime.machine().fdc.read_status(), 0x80);
        recovery
    }

    #[test]
    fn read_track_native_field_matrix() {
        let mut checkpoints = 0;
        let cases = native_read_field_cases();
        for case in &cases {
            let (mut baseline, source, live) = native_field_runtime(case);
            native_field_artifact(&format!("{}.edsk", case.name), &source);
            native_field_artifact(&format!("{}.live.postcard", case.name), &live);
            let (baseline_data, baseline_result) = native_field_drain(&mut baseline);
            let recovery = native_field_recover(&mut baseline, &source, &live);
            let baseline_final = baseline.snapshot().expect("baseline final state");
            assert_eq!(
                baseline_data.len(),
                if case.missing {
                    0
                } else {
                    usize::from(case.eot) * (128_usize << case.command_n)
                }
            );
            let mut expected_data = baseline_data.clone();
            if std::env::var_os("READ_TRACK_NATIVE_WRONG_EXPECTED").is_some()
                && !expected_data.is_empty()
            {
                let index = expected_data.len() / 2;
                expected_data[index] ^= 1;
            }
            let length = baseline_data.len();
            let size = 128_usize << case.command_n;
            let mut points = Vec::new();
            if length > 0 {
                let mut prefixes = vec![0, 1, length / 2, length - 1];
                prefixes.extend([
                    size - 1,
                    size,
                    size + 1,
                    2 * size - 1,
                    2 * size,
                    2 * size + 1,
                ]);
                prefixes.retain(|&p| p < length);
                prefixes.sort_unstable();
                prefixes.dedup();
                for prefix in prefixes {
                    for ready in [false, true] {
                        points.push((prefix, 0, Some(ready)));
                    }
                }
            }
            for result_prefix in [0, 1, 3, 6] {
                points.push((length, result_prefix, None));
            }
            for (payload_prefix, result_prefix, ready) in points {
                let (mut original, original_source, original_live) = native_field_runtime(case);
                assert_eq!(original_source, source);
                assert_eq!(original_live, live);
                for &byte in &baseline_data[..payload_prefix] {
                    assert_eq!(read_fdc_byte(&mut original), byte);
                }
                if ready == Some(true) {
                    await_fdc_read_request(&mut original);
                }
                if let Some(ready) = ready {
                    assert_eq!(
                        original.machine().fdc.read_status(),
                        if ready { 0xf0 } else { 0x70 }
                    );
                }
                for &byte in &baseline_result[..result_prefix] {
                    assert_eq!(original.machine_mut().fdc.read_data(), byte);
                }
                let saved = original.snapshot().expect("native field checkpoint");
                let phase = match ready {
                    Some(false) => "request-low",
                    Some(true) => "request-high",
                    None => "result",
                };
                let name = format!(
                    "{}-{payload_prefix}-{result_prefix}-{phase}.state",
                    case.name
                );
                native_field_artifact(&name, &saved);
                let mut restored = SpectrumPlus3Runtime::blank();
                assert!(!restored.machine().fdc.has_disk(0), "fresh restore target");
                restored
                    .restore(&saved)
                    .expect("restore native field checkpoint");
                assert_eq!(restored.snapshot().expect("exact checkpoint"), saved);
                let mut observed_data = Vec::new();
                let mut observed_result = Vec::new();
                for (is_restored, runtime) in [(true, &mut restored), (false, &mut original)] {
                    let mut data = Vec::new();
                    for _ in payload_prefix..length {
                        data.push(read_fdc_byte(runtime));
                    }
                    assert_eq!(
                        data,
                        expected_data[payload_prefix..],
                        "restored continuation differs from expected payload"
                    );
                    let mut result = Vec::new();
                    for _ in result_prefix..7 {
                        assert_eq!(runtime.machine().fdc.read_status(), 0xd0);
                        result.push(runtime.machine_mut().fdc.read_data());
                    }
                    assert_eq!(
                        result,
                        baseline_result[result_prefix..],
                        "remaining result bytes"
                    );
                    assert_eq!(native_field_recover(runtime, &source, &live), recovery);
                    assert_eq!(
                        runtime.snapshot().expect("continued final state"),
                        baseline_final,
                        "same final state as uninterrupted execution"
                    );
                    if is_restored {
                        observed_data = data;
                        observed_result = result;
                    }
                }
                assert_eq!(
                    restored.snapshot().expect("restored final"),
                    original.snapshot().expect("original final")
                );
                println!(
                    "READ_TRACK_NATIVE {}",
                    serde_json::json!({"schema_version":1,"qualified":false,"case":case.name,"command_n":case.command_n,"recorded_n":case.recorded_n,"dtl":case.dtl,"ids":case.ids,"lengths":case.lengths,"eot":case.eot,"missing":case.missing,"phase":phase,"payload_prefix":payload_prefix,"result_prefix":result_prefix,"payload_total":length,"expected_data":baseline_data[payload_prefix..],"observed_data":observed_data,"expected_result":baseline_result[result_prefix..],"observed_result":observed_result,"checkpoint":name,"source":format!("{}.edsk",case.name),"live":format!("{}.live.postcard",case.name),"idle_msr":128,"recovery":recovery,"recovery_msr":128,"exact_checkpoint":true,"final_state_equal":true,"source_unchanged":true,"live_unchanged":true})
                );
                checkpoints += 1;
            }
        }
        assert_eq!(cases.len(), 13);
        assert_eq!(checkpoints, 180, "frozen nonzero native checkpoint matrix");
        println!(
            "READ_TRACK_NATIVE_SUMMARY {}",
            serde_json::json!({"schema_version":1,"qualified":false,"cases":cases.len(),"checkpoints":checkpoints})
        );
    }

    #[test]
    fn reconstructed_bad_id_reads_normalize_in_version_eight() {
        let fixtures: &[&[u8]] = &[
            include_bytes!("../tests/fixtures/read-data-id-crc/46-0-0.postcard"),
            include_bytes!("../tests/fixtures/read-data-id-crc/46-0-1.postcard"),
            include_bytes!("../tests/fixtures/read-data-id-crc/46-179-0.postcard"),
            include_bytes!("../tests/fixtures/read-data-id-crc/46-179-1.postcard"),
            include_bytes!("../tests/fixtures/read-data-id-crc/4c-0-0.postcard"),
            include_bytes!("../tests/fixtures/read-data-id-crc/4c-0-1.postcard"),
            include_bytes!("../tests/fixtures/read-data-id-crc/4c-179-0.postcard"),
            include_bytes!("../tests/fixtures/read-data-id-crc/4c-179-1.postcard"),
        ];
        for bytes in fixtures {
            // Preserve the old captured read-progress prefix as a regression
            // input, then explicitly construct a synthetic current controller.
            // This does not add v6 runtime restore compatibility.
            // The v6 read fixtures contain no active seek. Decode the fixed
            // historical prefix, verify its two empty seek arrays, and replace
            // only those arrays with empty v11 motion/SRT state. This is an
            // explicit test-fixture reconstruction, not runtime migration.
            type LegacyReadPrefix = (
                u32,
                u32,
                (Vec<u8>, usize),
                (Vec<u8>, usize),
                (Vec<u8>, usize),
                [u8; 4],
                (u8, u8),
                [u8; 5],
                bool,
                [Option<u8>; 4],
            );
            let (_, remaining) =
                postcard::take_from_bytes::<LegacyReadPrefix>(bytes).expect("legacy read prefix");
            let ((timers, staged), tail) =
                postcard::take_from_bytes::<([u32; 4], [Option<u8>; 4])>(remaining)
                    .expect("legacy seek arrays");
            assert_eq!(timers, [0; 4]);
            assert_eq!(staged, [None; 4]);
            let mut current = bytes[..bytes.len() - remaining.len()].to_vec();
            current.extend(
                postcard::to_allocvec(&([None::<u8>; 4], 0_u8))
                    .expect("empty motion options and reset SRT"),
            );
            // Version 12 moved the +3's wiring out of the chip: its old
            // `enabled` flag, the first field of this tail, is gone.
            let (enabled, tail) =
                postcard::take_from_bytes::<bool>(tail).expect("legacy enabled flag");
            assert!(enabled, "the fixtures were captured on a +3");
            current.extend_from_slice(tail);
            current.extend(
                postcard::to_allocvec(&(
                    [None::<bool>; 4],
                    [false; 4],
                    0_u64,
                    false,
                    [0_u8; 4],
                    [None::<bool>; 4],
                    [None::<bool>; 4],
                    [None::<bool>; 4],
                    [None::<bool>; 4],
                    true,          // synthetic current controller's legacy ND fallback
                    3_546_895_u64, // the +3's host tick rate, added in version 12
                ))
                .expect("current external drive inputs and mode"),
            );
            let mut original = SpectrumPlus3Runtime::blank();
            original.machine_mut().fdc =
                postcard::from_bytes(&current).expect("synthetic v12 controller");
            assert_eq!(
                postcard::to_allocvec(&original.machine().fdc).expect("same layout"),
                current
            );
            let before = original
                .export_media("disk-a", "edsk")
                .expect("old live image");
            let saved = original.snapshot().expect("old active read envelope");
            let mut restored = SpectrumPlus3Runtime::blank();
            restored
                .restore(&saved)
                .expect("normalize synthetic current envelope");
            assert_eq!(
                restored.machine().fdc.read_status(),
                0xd0,
                "result before first host status"
            );
            assert_eq!(drain_fdc_result(&mut restored), [0x40, 0x20, 0, 0, 0, 1, 2]);
            assert_eq!(restored.machine().fdc.read_status(), 0x80);
            assert_eq!(
                restored
                    .export_media("disk-a", "edsk")
                    .expect("unchanged image"),
                before
            );
            send_fdc_command(&mut restored, &[0xff]);
            assert_eq!(
                restored.machine_mut().fdc.read_data(),
                0x80,
                "next command usable"
            );
        }
    }

    #[test]
    fn bad_id_results_and_valid_data_reads_keep_native_roundtrips() {
        use emu198x_shell::{MediaImage, MediaKind, MediaSet};
        for op in [0x46, 0x4c] {
            for (st1, st2) in [(0, 0), (0x20, 0), (0x20, 0x20)] {
                for prefix in [0, 3, 6] {
                    let (_, mut source) = writable_sector_runtime(false);
                    source[0x11c] = st1;
                    source[0x11d] = st2 | if op == 0x4c { 0x40 } else { 0 };
                    let mut original = SpectrumPlus3Runtime::blank();
                    let mut media = MediaSet::new();
                    media.push(MediaImage::new("disk-a", MediaKind::Disk, &source));
                    original.load_media(&media).expect("mount CRC source");
                    let before = original
                        .export_media("disk-a", "edsk")
                        .expect("source image");
                    send_fdc_command(&mut original, &[op, 0, 0, 0, 1, 2, 1, 0x2a, 0xff]);
                    let expected = [0x40, if st1 == 0 { 0x80 } else { 0x20 }, st2, 0, 0, 1, 2];
                    if st1 == 0 || st2 != 0 {
                        for _ in 0..179 {
                            assert_eq!(read_fdc_byte(&mut original), 0xe5);
                        }
                        let pending = original.snapshot().expect("valid active read");
                        let mut active = SpectrumPlus3Runtime::blank();
                        active.restore(&pending).expect("active restore");
                        assert_eq!(active.snapshot().expect("same valid state"), pending);
                        for runtime in [&mut original, &mut active] {
                            for _ in 179..512 {
                                assert_eq!(read_fdc_byte(runtime), 0xe5);
                            }
                        }
                        assert_eq!(
                            original.snapshot().expect("original completion"),
                            active.snapshot().expect("resumed completion")
                        );
                    }
                    for &byte in &expected[..prefix] {
                        assert_eq!(original.machine_mut().fdc.read_data(), byte);
                    }
                    let saved = original.snapshot().expect("result prefix");
                    let mut restored = SpectrumPlus3Runtime::blank();
                    restored.restore(&saved).expect("result restore");
                    assert_eq!(restored.snapshot().expect("unchanged result"), saved);
                    for runtime in [&mut original, &mut restored] {
                        for &byte in &expected[prefix..] {
                            assert_eq!(runtime.machine().fdc.read_status(), 0xd0);
                            assert_eq!(runtime.machine_mut().fdc.read_data(), byte);
                        }
                        assert_eq!(runtime.machine().fdc.read_status(), 0x80);
                        assert_eq!(runtime.disk_images()[0].bytes, source);
                        assert_eq!(
                            runtime
                                .export_media("disk-a", "edsk")
                                .expect("unchanged live media"),
                            before
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn read_track_id_crc_survives_native_checkpoints_and_interior_overrun() {
        use emu198x_shell::{MediaImage, MediaKind, MediaSet};
        for (st1, st2) in [(0, 0), (0x20, 0), (0x20, 0x20)] {
            for accepted in [0, 1, 179] {
                for at_request in [false, true] {
                    for interrupted in [false, true] {
                        let (_, mut source) = writable_sector_runtime(false);
                        source[0x11c] = st1;
                        source[0x11d] = st2;
                        let mut original = SpectrumPlus3Runtime::blank();
                        let mut media = MediaSet::new();
                        media.push(MediaImage::new("disk-a", MediaKind::Disk, &source));
                        original.load_media(&media).expect("mount CRC fixture");
                        let before = original.export_media("disk-a", "edsk").expect("live media");
                        send_fdc_command(&mut original, &[0x42, 0, 0, 0, 1, 2, 1, 0x2a, 0xff]);
                        for _ in 0..accepted {
                            assert_eq!(read_fdc_byte(&mut original), 0xe5);
                        }
                        if at_request {
                            await_fdc_read_request(&mut original);
                        }
                        let saved = original.snapshot().expect("CRC checkpoint");
                        let mut restored = SpectrumPlus3Runtime::blank();
                        restored.restore(&saved).expect("restore CRC checkpoint");
                        assert_eq!(restored.snapshot().expect("same checkpoint"), saved);
                        for runtime in [&mut original, &mut restored] {
                            let expected = if interrupted {
                                await_fdc_read_request(runtime);
                                for _ in 0..114 {
                                    runtime.machine_mut().fdc.tick();
                                }
                                [0x40, 0x10 | if st2 == 0 { st1 } else { 0 }, 0, 0, 0, 1, 2]
                            } else {
                                for _ in accepted..512 {
                                    assert_eq!(read_fdc_byte(runtime), 0xe5);
                                }
                                [0x40, 0x80 | st1, st2, 0, 0, 1, 2]
                            };
                            for &byte in &expected[..3] {
                                assert_eq!(runtime.machine_mut().fdc.read_data(), byte);
                            }
                            let partial = runtime.snapshot().expect("partial CRC result");
                            let mut result_restored = SpectrumPlus3Runtime::blank();
                            result_restored
                                .restore(&partial)
                                .expect("restore CRC result");
                            for &byte in &expected[3..] {
                                assert_eq!(runtime.machine().fdc.read_status(), 0xd0);
                                assert_eq!(runtime.machine_mut().fdc.read_data(), byte);
                                assert_eq!(result_restored.machine().fdc.read_status(), 0xd0);
                                assert_eq!(result_restored.machine_mut().fdc.read_data(), byte);
                            }
                            assert_eq!(
                                result_restored.snapshot().expect("drained restored result"),
                                runtime.snapshot().expect("drained result")
                            );
                            assert_eq!(runtime.machine().fdc.read_status(), 0x80);
                            assert_eq!(runtime.disk_images()[0].bytes, source);
                            assert_eq!(
                                runtime
                                    .export_media("disk-a", "edsk")
                                    .expect("immutable live media"),
                                before
                            );
                        }
                        assert_eq!(
                            restored.snapshot().expect("resumed"),
                            original.snapshot().expect("original")
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn requested_id_head_survives_pending_read_and_result_checkpoints() {
        use emu198x_shell::{MediaImage, MediaKind, MediaSet};
        for accepted in [0, 1, 179, 511, 512] {
            for at_request in [false, true] {
                let (_, mut source) = writable_sector_runtime(false);
                source[0x119] = 1; // ID H1, physically mounted on side zero.
                let mut original = SpectrumPlus3Runtime::blank();
                let mut media = MediaSet::new();
                media.push(MediaImage::new("disk-a", MediaKind::Disk, &source));
                original.load_media(&media).expect("mount independent ID H");
                let live_before = original.export_media("disk-a", "edsk").expect("live media");
                send_fdc_command(&mut original, &[0x46, 0, 0, 1, 1, 2, 1, 0x2a, 0xff]);
                for _ in 0..accepted {
                    assert_eq!(read_fdc_byte(&mut original), 0xe5);
                }
                let expected = [0x40, 0x80, 0, 0, 1, 1, 2];
                let drained = if accepted == 512 && at_request { 5 } else { 0 };
                if accepted < 512 && at_request {
                    await_fdc_read_request(&mut original);
                }
                for &byte in &expected[..drained] {
                    assert_eq!(original.machine().fdc.read_status(), 0xd0);
                    assert_eq!(original.machine_mut().fdc.read_data(), byte);
                }
                let saved = original.snapshot().expect("ID H checkpoint");
                let mut restored = SpectrumPlus3Runtime::blank();
                restored.restore(&saved).expect("restore requested ID H");
                assert_eq!(restored.snapshot().expect("unchanged checkpoint"), saved);
                for runtime in [&mut original, &mut restored] {
                    for _ in accepted..512 {
                        assert_eq!(read_fdc_byte(runtime), 0xe5);
                    }
                    for &byte in &expected[drained..] {
                        assert_eq!(runtime.machine().fdc.read_status(), 0xd0);
                        assert_eq!(runtime.machine_mut().fdc.read_data(), byte);
                    }
                    assert_eq!(runtime.machine().fdc.read_status(), 0x80);
                    assert_eq!(runtime.disk_images()[0].bytes, source);
                    assert_eq!(
                        runtime
                            .export_media("disk-a", "edsk")
                            .expect("unchanged live media"),
                        live_before
                    );
                }
                assert_eq!(
                    restored.snapshot().expect("resumed ID H"),
                    original.snapshot().expect("uninterrupted ID H")
                );
            }
        }
    }

    #[test]
    fn current_read_snapshot_resumes_before_within_and_between_sectors() {
        for opcode in [0x46, 0x4c, 0x42] {
            for accepted in [0, 1, 511, 512, 513, 1023] {
                for at_request in [false, true] {
                    let (mut original, source) = two_sector_read_runtime(opcode, false);
                    let live_before = original.export_media("disk-a", "edsk").expect("live media");
                    send_fdc_command(&mut original, &[opcode, 0, 0, 0, 1, 2, 2, 0x2a, 0xff]);
                    for i in 0..accepted {
                        assert_eq!(read_fdc_byte(&mut original), 0x21 + (i / 512) as u8);
                    }
                    if at_request {
                        await_fdc_read_request(&mut original);
                    }
                    let saved = original.snapshot().expect("two-sector read checkpoint");
                    let mut restored = SpectrumPlus3Runtime::blank();
                    restored.restore(&saved).expect("restore current sector");
                    assert_eq!(restored.snapshot().expect("unchanged checkpoint"), saved);
                    for runtime in [&mut original, &mut restored] {
                        for i in accepted..1024 {
                            assert_eq!(read_fdc_byte(runtime), 0x21 + (i / 512) as u8);
                        }
                        assert_eq!(
                            drain_fdc_result(runtime),
                            [
                                0x40,
                                if opcode == 0x42 { 0x84 } else { 0x80 },
                                0,
                                0,
                                0,
                                if opcode == 0x42 { 1 } else { 2 },
                                2,
                            ]
                        );
                        assert_eq!(runtime.machine().fdc.read_status(), 0x80);
                        assert_eq!(runtime.disk_images()[0].bytes, source);
                        assert_eq!(
                            runtime
                                .export_media("disk-a", "edsk")
                                .expect("unchanged live media"),
                            live_before
                        );
                    }
                    assert_eq!(
                        restored.snapshot().expect("resumed state"),
                        original.snapshot().expect("uninterrupted state")
                    );
                }
            }
        }
    }

    #[test]
    fn current_read_snapshot_retains_position_errors_and_remaining_overrun_deadline() {
        for (opcode, first_crc) in [(0x46, false), (0x4c, false), (0x42, false), (0x42, true)] {
            for accepted in [0, 1, 511, 512, 513, 1023] {
                for at_request in [false, true] {
                    let (mut original, source) = two_sector_read_runtime(opcode, first_crc);
                    let live_before = original.export_media("disk-a", "edsk").expect("live media");
                    send_fdc_command(&mut original, &[opcode, 0, 0, 0, 1, 2, 2, 0x2a, 0xff]);
                    for i in 0..accepted {
                        assert_eq!(read_fdc_byte(&mut original), 0x21 + (i / 512) as u8);
                    }
                    let boundary = |slot: u64| (slot * 32 * 3_546_895).div_ceil(1_000_000);
                    let slot = 39 + (accepted % 512) as u64;
                    let interval = boundary(slot + 1) - boundary(slot);
                    if at_request {
                        await_fdc_read_request(&mut original);
                        for _ in 0..interval - 1 {
                            original.machine_mut().fdc.tick();
                        }
                        assert_eq!(original.machine().fdc.read_status(), 0xf0);
                    }
                    let saved = original.snapshot().expect("read error checkpoint");
                    let mut restored = SpectrumPlus3Runtime::blank();
                    restored
                        .restore(&saved)
                        .expect("restore read error progress");
                    assert_eq!(restored.snapshot().expect("unchanged checkpoint"), saved);
                    let later_sector = accepted >= 512;
                    let completed_crc = first_crc && later_sector;
                    for runtime in [&mut original, &mut restored] {
                        await_fdc_read_request(runtime);
                        for _ in 0..if at_request { 1 } else { interval } {
                            runtime.machine_mut().fdc.tick();
                        }
                        assert_eq!(
                            drain_fdc_result(runtime),
                            [
                                0x40,
                                0x10 | if opcode == 0x42 && later_sector { 4 } else { 0 }
                                    | if completed_crc { 0x20 } else { 0 },
                                if completed_crc { 0x20 } else { 0 },
                                0,
                                0,
                                if opcode != 0x42 && later_sector { 2 } else { 1 },
                                2,
                            ]
                        );
                        assert_eq!(runtime.machine().fdc.read_status(), 0x80);
                        assert_eq!(runtime.disk_images()[0].bytes, source);
                        assert_eq!(
                            runtime
                                .export_media("disk-a", "edsk")
                                .expect("read-only live media"),
                            live_before
                        );
                    }
                    assert_eq!(
                        restored.snapshot().expect("resumed error state"),
                        original.snapshot().expect("uninterrupted error state")
                    );
                }
            }
        }
    }

    #[test]
    fn current_read_snapshot_resumes_partial_normal_and_overrun_results() {
        for opcode in [0x46, 0x4c, 0x42] {
            for overrun in [false, true] {
                for drained in [0, 1, 3, 6] {
                    let (mut original, source) = two_sector_read_runtime(opcode, false);
                    send_fdc_command(&mut original, &[opcode, 0, 0, 0, 1, 2, 2, 0x2a, 0xff]);
                    let accepted = if overrun { 513 } else { 1024 };
                    for i in 0..accepted {
                        assert_eq!(read_fdc_byte(&mut original), 0x21 + (i / 512) as u8);
                    }
                    if overrun {
                        await_fdc_read_request(&mut original);
                        for _ in 0..114 {
                            original.machine_mut().fdc.tick();
                        }
                    }
                    let expected = [
                        0x40,
                        (if overrun { 0x10 } else { 0x80 }) | if opcode == 0x42 { 4 } else { 0 },
                        0,
                        0,
                        0,
                        if opcode == 0x42 { 1 } else { 2 },
                        2,
                    ];
                    for &byte in &expected[..drained] {
                        assert_eq!(original.machine().fdc.read_status(), 0xd0);
                        assert_eq!(original.machine_mut().fdc.read_data(), byte);
                    }
                    let saved = original.snapshot().expect("partial read result");
                    let mut restored = SpectrumPlus3Runtime::blank();
                    restored.restore(&saved).expect("restore result cursor");
                    assert_eq!(restored.snapshot().expect("unchanged result"), saved);
                    for runtime in [&mut original, &mut restored] {
                        for &byte in &expected[drained..] {
                            assert_eq!(runtime.machine().fdc.read_status(), 0xd0);
                            assert_eq!(runtime.machine_mut().fdc.read_data(), byte);
                        }
                        assert_eq!(runtime.machine().fdc.read_status(), 0x80);
                        assert_eq!(runtime.machine_mut().fdc.read_data(), 0xff);
                        assert_eq!(runtime.disk_images()[0].bytes, source);
                    }
                    assert_eq!(
                        restored.snapshot().expect("resumed result complete"),
                        original.snapshot().expect("uninterrupted result complete")
                    );
                }
            }
        }
    }

    #[test]
    fn paced_read_snapshot_preserves_request_and_deadline() {
        for opcode in [0x46, 0x4c, 0x42] {
            for consumed in [false, true] {
                for elapsed in [0, 1, 113] {
                    let (mut original, _) = writable_sector_runtime(false);
                    send_fdc_command(&mut original, &[opcode, 0, 0, 0, 1, 2, 1, 0x2a, 0xff]);
                    for _ in 0..10_000 {
                        if original.machine().fdc.read_status() & 0x80 != 0 {
                            break;
                        }
                        original.machine_mut().fdc.tick();
                    }
                    assert_eq!(original.machine().fdc.read_status(), 0xf0);
                    if consumed {
                        assert_eq!(original.machine_mut().fdc.read_data(), 0xe5);
                    }
                    for _ in 0..elapsed {
                        original.machine_mut().fdc.tick();
                    }
                    let saved = original.snapshot().expect("paced read checkpoint");
                    let mut restored = SpectrumPlus3Runtime::blank();
                    restored.restore(&saved).expect("restore paced read");
                    assert_eq!(restored.snapshot().expect("identical state"), saved);
                    for _ in elapsed..114 {
                        original.machine_mut().fdc.tick();
                        restored.machine_mut().fdc.tick();
                    }
                    assert_eq!(
                        original.machine().fdc.read_status(),
                        if consumed { 0xf0 } else { 0xd0 }
                    );
                    assert_eq!(
                        original.machine_mut().fdc.read_data(),
                        if consumed { 0xe5 } else { 0x40 }
                    );
                    assert_eq!(
                        restored.machine_mut().fdc.read_data(),
                        if consumed { 0xe5 } else { 0x40 }
                    );
                    assert_eq!(
                        restored.snapshot().expect("continued"),
                        original.snapshot().expect("original")
                    );
                }
            }
        }
    }

    #[test]
    fn scan_and_track_read_resume_without_mutating_disk() {
        for accepted in [0, 1, 179, 511] {
            for opcode in [0x51, 0x59, 0x5d, 0x42] {
                let (mut original, source) = writable_sector_runtime(false);
                send_fdc_command(&mut original, &[opcode, 0, 0, 0, 1, 2, 1, 0x2a, 1]);
                if opcode == 0x42 {
                    for _ in 0..accepted {
                        assert_eq!(read_fdc_byte(&mut original), 0xe5);
                    }
                } else {
                    send_fdc_bytes(&mut original, &vec![0xe5; accepted]);
                }
                let saved = original.snapshot().expect("read/scan checkpoint");
                let mut restored = SpectrumPlus3Runtime::blank();
                restored.restore(&saved).expect("restore read/scan");
                assert_eq!(restored.snapshot().expect("identical state"), saved);
                // A comparison/read does not prohibit a read-only media export.
                assert_eq!(
                    restored
                        .export_media("disk-a", "edsk")
                        .expect("scan export"),
                    original
                        .export_media("disk-a", "edsk")
                        .expect("original export")
                );
                assert_eq!(restored.snapshot().expect("export unchanged"), saved);
                for runtime in [&mut original, &mut restored] {
                    if opcode == 0x42 {
                        for _ in accepted..512 {
                            assert_eq!(read_fdc_byte(runtime), 0xe5);
                        }
                        assert_eq!(drain_fdc_result(runtime), [0x40, 0x80, 0, 0, 0, 1, 2]);
                    } else {
                        send_fdc_bytes(runtime, &vec![0xe5; 512 - accepted]);
                        assert_eq!(drain_fdc_result(runtime), [0, 0, 8, 0, 0, 1, 2]);
                    }
                    assert_eq!(runtime.disk_images()[0].bytes, source);
                    assert_eq!(
                        runtime
                            .machine()
                            .fdc
                            .disk_for_export(0)
                            .expect("unchanged sector")
                            .tracks[0][0]
                            .sectors[0]
                            .data,
                        [0xe5; 512]
                    );
                }
                assert_eq!(
                    restored.snapshot().expect("continued"),
                    original.snapshot().expect("original")
                );
            }
        }
    }

    #[test]
    fn deleted_write_survives_active_state_export_and_fresh_reopen() {
        use emu198x_shell::{MediaImage, MediaKind, MediaSet};
        for accepted in [0, 1, 179, 511, 512] {
            let (mut original, source) = writable_sector_runtime(true);
            let payload: Vec<_> = (0..512).map(|i| (i as u8).wrapping_mul(17)).collect();
            send_fdc_command(&mut original, &[0x49, 0, 0, 0, 1, 2, 1, 0x2a, 0xff]);
            send_fdc_bytes(&mut original, &payload[..accepted]);
            let saved = original.snapshot().expect("deleted-write checkpoint");
            if accepted < 512 {
                assert!(original.export_media("disk-a", "edsk").is_err());
                assert_eq!(original.snapshot().expect("refusal is read-only"), saved);
            }
            let mut restored = SpectrumPlus3Runtime::blank();
            restored.restore(&saved).expect("restore deleted write");
            assert_eq!(restored.snapshot().expect("same state"), saved);
            send_fdc_bytes(&mut original, &payload[accepted..]);
            send_fdc_bytes(&mut restored, &payload[accepted..]);
            assert_eq!(drain_fdc_result(&mut original), [0x40, 0x80, 0, 1, 0, 1, 2]);
            assert_eq!(drain_fdc_result(&mut restored), [0x40, 0x80, 0, 1, 0, 1, 2]);
            assert_eq!(
                restored.snapshot().expect("continued"),
                original.snapshot().expect("original")
            );
            let exported = restored
                .export_media("disk-a", "edsk")
                .expect("export DDAM");
            let disk = emu198x_nec_upd765a::dsk::parse(&exported).expect("reparse EDSK");
            assert_eq!(disk.tracks[0][0].sectors[0].data, payload);
            assert_eq!(
                (
                    disk.tracks[0][0].sectors[0].st1,
                    disk.tracks[0][0].sectors[0].st2
                ),
                (0, 0x40)
            );
            assert_eq!(restored.disk_images()[0].bytes, source);
            assert_eq!(
                emu198x_nec_upd765a::dsk::parse(&source)
                    .expect("immutable source")
                    .tracks[0][0]
                    .sectors[0]
                    .st2,
                0
            );
            let mut fresh = SpectrumPlus3Runtime::blank();
            let mut media = MediaSet::new();
            media.push(MediaImage::new("disk-a", MediaKind::Disk, &exported));
            fresh.load_media(&media).expect("fresh EDSK mount");
            send_fdc_command(&mut fresh, &[0x4c, 0, 0, 0, 1, 2, 1, 0x2a, 0xff]);
            let observed: Vec<_> = (0..512).map(|_| read_fdc_byte(&mut fresh)).collect();
            assert_eq!(observed, payload);
            assert_eq!(drain_fdc_result(&mut fresh), [0x40, 0x80, 0, 0, 0, 1, 2]);
        }
    }

    #[test]
    fn ready_poll_and_partial_sis_result_survive_native_restore() {
        for ticks_before in [0, 7000, 8000] {
            for consumed in [0, 1] {
                let mut original = SpectrumPlus3Runtime::blank();
                for unit in 0..4 {
                    original.machine_mut().fdc.set_ready(unit, false);
                }
                original.machine_mut().fdc.set_ready(0, true);
                for _ in 0..ticks_before {
                    original.machine_mut().fdc.tick();
                }
                if ticks_before == 8000 {
                    send_fdc_command(&mut original, &[8]);
                    if consumed == 1 {
                        assert_eq!(original.machine_mut().fdc.read_data(), 0xc0);
                    }
                }
                let saved = original.snapshot().expect("snapshot READY phase");
                let mut restored = SpectrumPlus3Runtime::blank();
                restored.restore(&saved).expect("restore READY phase");
                assert_eq!(restored.snapshot().expect("fixed point"), saved);
                for runtime in [&mut original, &mut restored] {
                    if ticks_before != 8000 {
                        for _ in 0..8000 {
                            runtime.machine_mut().fdc.tick();
                        }
                        send_fdc_command(runtime, &[8]);
                        assert_eq!(runtime.machine_mut().fdc.read_data(), 0xc0);
                    } else if consumed == 0 {
                        assert_eq!(runtime.machine_mut().fdc.read_data(), 0xc0);
                    }
                    assert_eq!(runtime.machine_mut().fdc.read_data(), 0);
                    assert_eq!(runtime.machine().fdc.read_status(), 0x80);
                }
                assert_eq!(
                    original.snapshot().expect("baseline"),
                    restored.snapshot().expect("continued")
                );
            }
        }
    }

    #[test]
    fn pending_seek_and_each_sis_byte_preserve_busy_across_restore() {
        // Pending completion, SIS before ST0, and SIS after ST0 are distinct.
        for phase in 0..3 {
            let mut original = SpectrumPlus3Runtime::blank();
            original.machine_mut().fdc.set_ready(0, true);
            send_fdc_command(&mut original, &[3, 0xf0, 3]);
            send_fdc_command(&mut original, &[15, 0, 7]);
            for _ in 0..50_000 {
                original.machine_mut().fdc.tick();
            }
            assert_eq!(original.machine().fdc.read_status(), 0x81);
            if phase > 0 {
                send_fdc_command(&mut original, &[8]);
                assert_eq!(original.machine().fdc.read_status(), 0xd1);
            }
            if phase == 2 {
                assert_eq!(original.machine_mut().fdc.read_data(), 0x20);
                assert_eq!(original.machine().fdc.read_status(), 0xd0);
            }
            let saved = original.snapshot().expect("save SIS phase");
            let mut restored = SpectrumPlus3Runtime::blank();
            restored.restore(&saved).expect("restore SIS phase");
            assert_eq!(restored.snapshot().expect("fixed point"), saved);
            for runtime in [&mut original, &mut restored] {
                if phase == 0 {
                    assert!(runtime.machine().fdc.interrupt);
                    send_fdc_command(runtime, &[8]);
                }
                assert!(!runtime.machine().fdc.interrupt);
                if phase < 2 {
                    assert_eq!(runtime.machine().fdc.read_status(), 0xd1);
                    assert_eq!(runtime.machine_mut().fdc.read_data(), 0x20);
                }
                assert_eq!(runtime.machine().fdc.read_status(), 0xd0);
                assert_eq!(runtime.machine_mut().fdc.read_data(), 7);
                assert_eq!(runtime.machine().fdc.read_status(), 0x80);
            }
            assert_eq!(
                original.snapshot().expect("baseline"),
                restored.snapshot().expect("continued")
            );
        }
    }

    #[test]
    fn two_side_input_and_latched_sds_result_survive_native_restore() {
        for input in [false, true] {
            for pending in [false, true] {
                let mut original = SpectrumPlus3Runtime::blank();
                original.machine_mut().fdc.set_two_side(0, input);
                if pending {
                    send_fdc_command(&mut original, &[4, 0]);
                    // The input changes after the result was sampled. A
                    // restore must retain both the live level and old result.
                    original.machine_mut().fdc.set_two_side(0, !input);
                }
                let saved = original.snapshot().expect("save TS and SDS");
                let mut restored = SpectrumPlus3Runtime::blank();
                restored.restore(&saved).expect("restore TS and SDS");
                assert_eq!(restored.snapshot().expect("fixed point"), saved);
                for runtime in [&mut original, &mut restored] {
                    if pending {
                        assert_eq!(runtime.machine_mut().fdc.read_data() & 8 != 0, input);
                    }
                    send_fdc_command(runtime, &[4, 0]);
                    let st3 = runtime.machine_mut().fdc.read_data();
                    assert_eq!(st3 & 8 != 0, if pending { !input } else { input });
                    assert_eq!(st3 & 0x40, 0, "TS can be high with WP low");
                }
                assert_eq!(
                    original.snapshot().expect("baseline"),
                    restored.snapshot().expect("continued")
                );
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum SdsNativeBoundary {
        Idle,
        ParameterPending,
        ResultPending,
        Drained,
    }

    impl SdsNativeBoundary {
        fn name(self) -> &'static str {
            match self {
                Self::Idle => "idle",
                Self::ParameterPending => "parameter-pending",
                Self::ResultPending => "result-pending",
                Self::Drained => "drained",
            }
        }

        fn msr(self) -> u8 {
            match self {
                Self::Idle | Self::Drained => 0x80,
                Self::ParameterPending => 0x90,
                Self::ResultPending => 0xd0,
            }
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum SdsNativeControl {
        None,
        IdleCheckpoint,
        WrongResult,
    }

    fn sds_native_inputs(runtime: &mut SpectrumPlus3Runtime, signals: u8) {
        for unit in 0..4 {
            // A/B differ. Unwired inputs2/3 disagree with their +3 aliases,
            // so accidentally using a four-drive mask cannot pass this test.
            // These supplied levels are not the +3 board's physical wiring.
            let bits = if matches!(unit, 0 | 3) {
                signals
            } else {
                signals ^ 31
            };
            let fdc = &mut runtime.machine_mut().fdc;
            fdc.set_two_side(unit, bits & 1 != 0);
            fdc.set_track_zero(unit, bits & 2 != 0);
            fdc.set_ready(unit, bits & 4 != 0);
            fdc.set_write_protect(unit, bits & 8 != 0);
            fdc.set_fault(unit, bits & 16 != 0);
        }
    }

    fn sds_native_expected(signals: u8, selected: u8) -> u8 {
        let physical_signals = if selected & 1 == 0 {
            signals
        } else {
            signals ^ 31
        };
        selected | (physical_signals << 3)
    }

    fn sds_native_read(runtime: &mut SpectrumPlus3Runtime, expected: u8) -> u8 {
        assert_eq!(
            runtime.machine().fdc.read_status(),
            0xd0,
            "SDS one-byte result"
        );
        let observed = runtime.machine_mut().fdc.read_data();
        assert_eq!(observed, expected, "SDS sampled result");
        assert_eq!(
            runtime.machine().fdc.read_status(),
            0x80,
            "SDS fully drained"
        );
        assert_eq!(
            runtime.machine_mut().fdc.read_data(),
            0xff,
            "no duplicate SDS result"
        );
        observed
    }

    fn sds_native_continue(
        runtime: &mut SpectrumPlus3Runtime,
        boundary: SdsNativeBoundary,
        signals: u8,
        selected: u8,
        control: SdsNativeControl,
    ) -> (Vec<u8>, Vec<[u8; 2]>) {
        assert_eq!(
            runtime.machine().fdc.read_status(),
            boundary.msr(),
            "SDS checkpoint MSR"
        );
        if boundary == SdsNativeBoundary::Idle {
            send_fdc_command(runtime, &[4]);
        }
        if matches!(
            boundary,
            SdsNativeBoundary::Idle | SdsNativeBoundary::ParameterPending
        ) {
            // Sample after the parameter, not when the opcode was accepted.
            sds_native_inputs(runtime, signals);
            send_fdc_command(runtime, &[selected]);
            sds_native_inputs(runtime, signals ^ 31);
        }
        let mut results = Vec::with_capacity(2);
        if boundary != SdsNativeBoundary::Drained {
            let expected = sds_native_expected(signals, selected)
                ^ if control == SdsNativeControl::WrongResult {
                    16
                } else {
                    0
                };
            results.push(sds_native_read(runtime, expected));
        } else {
            assert_eq!(
                runtime.machine_mut().fdc.read_data(),
                0xff,
                "drained result stays drained"
            );
        }
        send_fdc_command(runtime, &[4, selected]);
        results.push(sds_native_read(
            runtime,
            sds_native_expected(signals ^ 31, selected),
        ));

        // Continue the chip's existing READY event engine. This is a bounded
        // preservation check, not evidence for an exact hardware poll latency.
        for _ in 0..8000 {
            runtime.machine_mut().fdc.tick();
        }
        assert!(runtime.machine().fdc.interrupt, "retained READY attention");
        let mut attention = Vec::with_capacity(3);
        for unit in 0_u8..4 {
            let initially_ready = if matches!(unit, 0 | 3) {
                signals & 4 == 0
            } else {
                signals & 4 != 0
            };
            if initially_ready {
                send_fdc_command(runtime, &[8]);
                assert_eq!(runtime.machine().fdc.read_status(), 0xd0);
                let st0 = runtime.machine_mut().fdc.read_data();
                assert_eq!(st0, 0xc0 | unit, "READY attention selects logical unit");
                assert_eq!(runtime.machine().fdc.read_status(), 0xd0);
                let pcn = runtime.machine_mut().fdc.read_data();
                assert_eq!(pcn, 0);
                assert_eq!(runtime.machine().fdc.read_status(), 0x80);
                attention.push([st0, pcn]);
            }
        }
        send_fdc_command(runtime, &[8]);
        assert_eq!(runtime.machine().fdc.read_status(), 0xd0);
        assert_eq!(
            runtime.machine_mut().fdc.read_data(),
            0x80,
            "terminal Invalid SIS"
        );
        assert_eq!(runtime.machine().fdc.read_status(), 0x80);
        assert!(!runtime.machine().fdc.interrupt);
        attention.push([0x80, 255]);
        (results, attention)
    }

    fn sds_native_case(
        signals: u8,
        selected: u8,
        boundary: SdsNativeBoundary,
        control: SdsNativeControl,
    ) -> serde_json::Value {
        let (mut original, source) = writable_sector_runtime(false);
        let live = postcard::to_allocvec(
            original
                .machine()
                .fdc
                .disk_for_export(0)
                .expect("live disk"),
        )
        .expect("live image identity");
        sds_native_inputs(&mut original, signals ^ 31);
        for _ in 0..8000 {
            original.machine_mut().fdc.tick();
        }
        assert!(
            original.machine().fdc.interrupt,
            "create READY attention before checkpoint"
        );
        let idle_checkpoint = (control == SdsNativeControl::IdleCheckpoint)
            .then(|| original.snapshot().expect("negative idle checkpoint"));
        if boundary != SdsNativeBoundary::Idle {
            send_fdc_command(&mut original, &[4]);
            assert_eq!(original.machine().fdc.read_status(), 0x90);
        }
        if matches!(
            boundary,
            SdsNativeBoundary::ResultPending | SdsNativeBoundary::Drained
        ) {
            sds_native_inputs(&mut original, signals);
            send_fdc_command(&mut original, &[selected]);
            sds_native_inputs(&mut original, signals ^ 31);
        }
        let precheckpoint_result = (boundary == SdsNativeBoundary::Drained)
            .then(|| sds_native_read(&mut original, sds_native_expected(signals, selected)));
        assert_eq!(original.machine().fdc.read_status(), boundary.msr());
        let saved = original.snapshot().expect("save SDS boundary");
        let applied = idle_checkpoint.as_ref().unwrap_or(&saved);
        let mut restored = SpectrumPlus3Runtime::blank();
        restored.restore(applied).expect("restore SDS boundary");
        assert!(
            restored.snapshot().expect("round trip") == *applied,
            "SDS byte-identical round trip"
        );
        // Check the restored phase before any recovery commands can mask loss
        // of the partially received command. The idle-checkpoint control fails here.
        assert_eq!(
            restored.machine().fdc.read_status(),
            boundary.msr(),
            "SDS checkpoint MSR"
        );
        let baseline = sds_native_continue(&mut original, boundary, signals, selected, control);
        let observed = sds_native_continue(&mut restored, boundary, signals, selected, control);
        assert_eq!(
            observed, baseline,
            "SDS uninterrupted/restored continuation"
        );
        for runtime in [&original, &restored] {
            assert_eq!(
                runtime.disk_images()[0].bytes,
                source,
                "immutable source disk"
            );
            assert!(
                postcard::to_allocvec(runtime.machine().fdc.disk_for_export(0).expect("live disk"))
                    .expect("live image")
                    == live,
                "immutable live disk"
            );
        }
        assert!(
            original.snapshot().expect("baseline state")
                == restored.snapshot().expect("continued state"),
            "SDS final machine states agree"
        );
        serde_json::json!({
            "signals": signals, "selected": selected, "boundary": boundary.name(),
            "checkpoint_msr": boundary.msr(), "checkpoint_bytes":saved.len(),
            "precheckpoint_result": precheckpoint_result,
            "expected_sample": sds_native_expected(signals, selected),
            "expected_next": sds_native_expected(signals ^ 31, selected),
            "continuation_original": baseline.0, "continuation_restored": observed.0,
            "ready_original": baseline.1, "ready_restored": observed.1,
            "roundtrip_equal": true, "final_state_equal": true,
            "source_unchanged": true, "live_unchanged": true
        })
    }

    #[test]
    fn sds_native_boundaries_preserve_sampling_and_continuation() {
        let mut cases = Vec::with_capacity(1024);
        for signals in 0..32 {
            for selected in 0..8 {
                for boundary in [
                    SdsNativeBoundary::Idle,
                    SdsNativeBoundary::ParameterPending,
                    SdsNativeBoundary::ResultPending,
                    SdsNativeBoundary::Drained,
                ] {
                    cases.push(sds_native_case(
                        signals,
                        selected,
                        boundary,
                        SdsNativeControl::None,
                    ));
                }
            }
        }
        assert_eq!(cases.len(), 1024, "complete nonzero SDS native matrix");
        let (fixture, source) = writable_sector_runtime(false);
        native_field_artifact("sds-native-source.dsk", &source);
        native_field_artifact(
            "sds-native-live-disk.postcard",
            &postcard::to_allocvec(
                fixture
                    .machine()
                    .fdc
                    .disk_for_export(0)
                    .expect("synthetic live image"),
            )
            .expect("synthetic live image identity"),
        );
        // Reuse the optional native-test sink. Only JSON and the synthetic
        // disk are emitted, never firmware or runtime native save states.
        // READ_TRACK_NATIVE_ARTIFACTS is the existing sink name.
        let fixture_snapshot = fixture.snapshot().expect("SDS native snapshot");
        let (fixture_version, _) = postcard::take_from_bytes::<u32>(&fixture_snapshot)
            .expect("SDS snapshot version prefix");
        native_field_artifact("sds-native-boundaries.json", &serde_json::to_vec_pretty(
            &serde_json::json!({"schema_version":1,"qualified":false,"snapshot_version":fixture_version,
                "physical_signal_vectors":"A=s,B=s^31,unwired2=s^31,unwired3=s",
                "scope":"source-built digital SDS native continuation, not ROM loading or physical timing",
                "case_count":cases.len(),"cases":cases})
        ).expect("SDS evidence JSON"));
    }

    #[test]
    fn sds_native_oracle_rejects_idle_checkpoint_and_wrong_result() {
        let mut controls = Vec::with_capacity(2);
        for (control, message) in [
            (SdsNativeControl::IdleCheckpoint, "SDS checkpoint MSR"),
            (SdsNativeControl::WrongResult, "SDS sampled result"),
        ] {
            let failure = std::panic::catch_unwind(|| {
                sds_native_case(0, 0, SdsNativeBoundary::ParameterPending, control)
            })
            .expect_err("deliberate SDS control must be rejected");
            let observed = failure
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| failure.downcast_ref::<&str>().copied())
                .expect("assertion message");
            assert!(
                observed.contains(message),
                "intended SDS control failed: {observed}"
            );
            controls.push(serde_json::json!({
                "control": if control == SdsNativeControl::IdleCheckpoint { "idle-checkpoint" } else { "wrong-result" },
                "status":"fail", "expected_failure":true, "diagnostic":observed
            }));
        }
        assert_eq!(controls.len(), 2);
        native_field_artifact("sds-native-controls.json", &serde_json::to_vec_pretty(
            &serde_json::json!({"schema_version":1,"status":"pass","qualified":false,"controls":controls})
        ).expect("SDS controls JSON"));
    }

    #[test]
    fn drive_status_inputs_and_pending_results_survive_native_restore() {
        for bits in [0_u8, 0x10, 0x40, 0x80, 0xd0] {
            for selected in 0..8 {
                let mut original = SpectrumPlus3Runtime::blank();
                let drive = usize::from(selected & 1);
                original
                    .machine_mut()
                    .fdc
                    .set_track_zero(drive, bits & 0x10 != 0);
                original
                    .machine_mut()
                    .fdc
                    .set_write_protect(drive, bits & 0x40 != 0);
                original
                    .machine_mut()
                    .fdc
                    .set_fault(drive, bits & 0x80 != 0);
                send_fdc_command(&mut original, &[4, selected]);
                original
                    .machine_mut()
                    .fdc
                    .set_track_zero(drive, bits & 0x10 == 0);
                original
                    .machine_mut()
                    .fdc
                    .set_write_protect(drive, bits & 0x40 == 0);
                original
                    .machine_mut()
                    .fdc
                    .set_fault(drive, bits & 0x80 == 0);
                let saved = original
                    .snapshot()
                    .expect("save live inputs and pending SDS");
                let mut restored = SpectrumPlus3Runtime::blank();
                restored.restore(&saved).expect("restore v9");
                assert_eq!(restored.snapshot().expect("fixed point"), saved);
                for runtime in [&mut original, &mut restored] {
                    assert_eq!(
                        runtime.machine_mut().fdc.read_data() & 0xd7,
                        bits | selected
                    );
                    send_fdc_command(runtime, &[4, selected]);
                    assert_eq!(
                        runtime.machine_mut().fdc.read_data() & 0xd7,
                        (bits ^ 0xd0) | selected
                    );
                }
                assert_eq!(
                    original.snapshot().expect("continued"),
                    restored.snapshot().expect("continued")
                );
            }
        }
    }

    #[test]
    fn version_twelve_is_rejected_atomically_before_payload_decode() {
        let mut runtime = SpectrumPlus3Runtime::blank();
        let before = runtime.snapshot().expect("current snapshot");
        let old = postcard::to_allocvec(&12_u32).expect("old version");
        let err = runtime
            .restore(&old)
            .expect_err("v12 lacks the Kempston mouse");
        assert!(matches!(err, MachineError::InvalidSnapshot { reason }
            if reason == "unsupported snapshot version 12; expected 25"));
        assert_eq!(runtime.snapshot().expect("unchanged"), before);
    }

    #[test]
    fn version_eleven_is_rejected_atomically_before_payload_decode() {
        let mut runtime = SpectrumPlus3Runtime::blank();
        let before = runtime.snapshot().expect("current snapshot");
        let old = postcard::to_allocvec(&11_u32).expect("old version");
        let err = runtime
            .restore(&old)
            .expect_err("v11 carries the FDC's removed enabled flag");
        assert!(matches!(err, MachineError::InvalidSnapshot { reason }
            if reason == "unsupported snapshot version 11; expected 25"));
        assert_eq!(runtime.snapshot().expect("unchanged"), before);
    }

    #[test]
    fn version_nine_is_rejected_atomically_before_payload_decode() {
        let mut runtime = SpectrumPlus3Runtime::blank();
        let before = runtime.snapshot().expect("current snapshot");
        let old = postcard::to_allocvec(&9_u32).expect("old version");
        let err = runtime
            .restore(&old)
            .expect_err("v9 lacks programmed ND state");
        assert!(matches!(err, MachineError::InvalidSnapshot { reason }
            if reason == "unsupported snapshot version 9; expected 25"));
        assert_eq!(runtime.snapshot().expect("unchanged"), before);
    }

    #[test]
    fn the_previous_version_is_rejected_atomically_before_payload_decode() {
        let mut runtime = SpectrumPlus3Runtime::blank();
        let before = runtime.snapshot().expect("current snapshot");
        let old = postcard::to_allocvec(&15_u32).expect("old version");
        let err = runtime.restore(&old).expect_err("v15 has no DivMMC");
        assert!(matches!(err, MachineError::InvalidSnapshot { reason }
            if reason == "unsupported snapshot version 15; expected 25"));
        assert_eq!(runtime.snapshot().expect("unchanged"), before);
    }

    #[test]
    fn version_eight_is_rejected_atomically_before_payload_decode() {
        let mut runtime = SpectrumPlus3Runtime::blank();
        let before = runtime.snapshot().expect("current snapshot");
        let old = postcard::to_allocvec(&8_u32).expect("old version");
        let err = runtime
            .restore(&old)
            .expect_err("v8 lacks independent SDS inputs");
        assert!(matches!(err, MachineError::InvalidSnapshot { reason }
            if reason == "unsupported snapshot version 8; expected 25"));
        assert_eq!(runtime.snapshot().expect("unchanged"), before);
    }

    #[test]
    fn version_seven_is_rejected_atomically_before_payload_decode() {
        let mut runtime = SpectrumPlus3Runtime::blank();
        let before = runtime.snapshot().expect("current snapshot");
        let old = postcard::to_allocvec(&7_u32).expect("old version");
        let err = runtime.restore(&old).expect_err("v7 has no TS inputs");
        assert!(matches!(err, MachineError::InvalidSnapshot { reason }
            if reason == "unsupported snapshot version 7; expected 25"));
        assert_eq!(runtime.snapshot().expect("unchanged"), before);
    }

    #[test]
    fn version_six_is_rejected_atomically_before_payload_decode() {
        let mut runtime = SpectrumPlus3Runtime::blank();
        let before = runtime.snapshot().expect("current snapshot");
        let old = postcard::to_allocvec(&6_u32).expect("old version");
        let err = runtime
            .restore(&old)
            .expect_err("reject old version without payload");
        assert!(
            matches!(err, MachineError::InvalidSnapshot { reason } if reason == "unsupported snapshot version 6; expected 25")
        );
        assert_eq!(runtime.snapshot().expect("unchanged"), before);
    }

    #[test]
    fn no_pending_sense_interrupt_snapshot_keeps_one_byte_result() {
        let mut original = SpectrumPlus3Runtime::blank();
        send_fdc_command(&mut original, &[0x08]);
        let saved = original.snapshot().expect("snapshot before ST0");
        let mut restored = SpectrumPlus3Runtime::blank();
        restored.restore(&saved).expect("restore before ST0");
        assert_eq!(restored.snapshot().expect("unchanged encoding"), saved);
        for runtime in [&mut original, &mut restored] {
            assert_eq!(runtime.machine().fdc.read_status(), 0xd0);
            assert_eq!(runtime.machine_mut().fdc.read_data(), 0x80);
            assert_eq!(runtime.machine().fdc.read_status(), 0x80);
            send_fdc_command(runtime, &[4, 0]);
            assert_eq!(runtime.machine().fdc.read_status(), 0xd0);
            runtime.machine_mut().fdc.read_data();
            assert_eq!(runtime.machine().fdc.read_status(), 0x80);
        }
        assert_eq!(
            original.snapshot().expect("uninterrupted"),
            restored.snapshot().expect("resumed")
        );
    }

    #[test]
    fn completed_write_survives_runtime_snapshot_without_replaying_source_bytes() {
        let (mut original, source) = writable_sector_runtime(true);
        let source_before = source.clone();
        let payload: Vec<_> = (0..512).map(|i| (i as u8).wrapping_mul(13)).collect();
        send_fdc_command(&mut original, &[0x45, 0, 0, 0, 1, 2, 1, 0x2a, 0xff]);
        send_fdc_bytes(&mut original, &payload);
        assert_eq!(drain_fdc_result(&mut original), [0x40, 0x80, 0, 1, 0, 1, 2]);
        let saved = original.snapshot().expect("snapshot after write");
        let mut restored = SpectrumPlus3Runtime::blank();
        restored.restore(&saved).expect("restore after write");
        assert_eq!(restored.snapshot().expect("snapshot again"), saved);
        assert_saved_bytes(&mut restored, &payload);
        assert_eq!(
            source, source_before,
            "the input byte buffer remains immutable"
        );
        assert_eq!(
            restored.disk_images()[0].bytes,
            source_before,
            "cached source is provenance, not mutated media"
        );
        send_fdc_command(&mut restored, &[4, 0]);
        assert_eq!(
            restored.machine_mut().fdc.read_data() & 0x60,
            0x20,
            "writable mount survives"
        );
    }

    #[test]
    fn live_export_after_write_and_restore_never_uses_cached_source_bytes() {
        let (mut runtime, source) = writable_sector_runtime(true);
        assert!(runtime.export_media("disk-b", "edsk").is_err());
        assert!(runtime.export_media("disk-a", "dsk").is_err());
        let payload: Vec<_> = (0..512).map(|i| (i as u8).wrapping_mul(17)).collect();
        send_fdc_command(&mut runtime, &[0x45, 0, 0, 0, 1, 2, 1, 0x2a, 0xff]);
        send_fdc_bytes(&mut runtime, &payload[..128]);
        let active = runtime.snapshot().expect("active state");
        assert!(runtime.export_media("disk-a", "edsk").is_err());
        assert_eq!(runtime.snapshot().expect("unchanged active state"), active);
        send_fdc_bytes(&mut runtime, &payload[128..]);
        drain_fdc_result(&mut runtime);
        let saved = runtime.snapshot().expect("completed state");
        let exported = runtime.export_media("disk-a", "edsk").expect("live export");
        assert_eq!(runtime.snapshot().expect("export is read-only"), saved);
        assert_eq!(
            emu198x_nec_upd765a::dsk::parse(&exported)
                .expect("exported image")
                .tracks[0][0]
                .sectors[0]
                .data,
            payload
        );
        assert_ne!(
            emu198x_nec_upd765a::dsk::parse(&source)
                .expect("source")
                .tracks[0][0]
                .sectors[0]
                .data,
            payload
        );
        let mut restored = SpectrumPlus3Runtime::blank();
        restored.restore(&saved).expect("restore");
        assert_eq!(
            restored
                .export_media("disk-a", "edsk")
                .expect("restored live disk"),
            exported
        );
        assert_eq!(restored.disk_images()[0].bytes, source);
        let empty = SpectrumPlus3Runtime::blank();
        assert!(empty.export_media("disk-a", "edsk").is_err());
    }

    #[test]
    fn mid_write_snapshot_resumes_identically_including_byte_deadline() {
        let (mut original, _) = writable_sector_runtime(true);
        let payload: Vec<_> = (0..512).map(|i| (i as u8).wrapping_add(71)).collect();
        send_fdc_command(&mut original, &[0x45, 0, 0, 0, 1, 2, 1, 0x2a, 0xff]);
        send_fdc_bytes(&mut original, &payload[..179]);
        original.machine_mut().fdc.write_data(payload[179]);
        for _ in 0..27 {
            original.machine_mut().fdc.tick();
        }
        let saved = original.snapshot().expect("mid-write snapshot");
        let mut restored = SpectrumPlus3Runtime::blank();
        restored.restore(&saved).expect("restore mid-write");
        assert_eq!(restored.snapshot().expect("restored snapshot"), saved);
        for _ in 27..114 {
            original.machine_mut().fdc.tick();
            restored.machine_mut().fdc.tick();
        }
        send_fdc_bytes(&mut original, &payload[180..]);
        send_fdc_bytes(&mut restored, &payload[180..]);
        assert_eq!(
            original.snapshot().expect("uninterrupted"),
            restored.snapshot().expect("resumed")
        );
        assert_eq!(
            drain_fdc_result(&mut original),
            drain_fdc_result(&mut restored)
        );
        assert_saved_bytes(&mut original, &payload);
        assert_saved_bytes(&mut restored, &payload);
    }

    #[test]
    fn released_v0330_controller_payload_is_rejected_before_old_version_decode() {
        // Original synthetic controller captured from 69f80d939; no ROM/CPU/RAM.
        // Prefix its unchanged bytes with the old envelope version. This is
        // deliberately not a complete old envelope: the version guard must
        // reject it before attempting to interpret any payload fields.
        let controller = include_bytes!("../tests/fixtures/upd765-v0330-write.postcard");
        assert_eq!(controller.len(), 1098, "released fixture identity");
        let mut bytes = postcard::to_allocvec(&5_u32).expect("old version encodes");
        bytes.extend_from_slice(controller);
        let (mut runtime, source) = writable_sector_runtime(true);
        let before = runtime.snapshot().expect("current mounted runtime");
        let error = runtime
            .restore(&bytes)
            .expect_err("version 5 cannot represent current read progress");
        match error {
            MachineError::InvalidSnapshot { reason } => {
                assert_eq!(reason, "unsupported snapshot version 5; expected 25");
            }
            other => panic!("expected InvalidSnapshot, got {other:?}"),
        }
        assert_eq!(runtime.snapshot().expect("runtime unchanged"), before);
        assert_eq!(runtime.disk_images()[0].bytes, source);
    }

    fn wait_format(runtime: &mut SpectrumPlus3Runtime, expected: u8) {
        for _ in 0..800_000 {
            let status = runtime.machine().fdc.read_status() & 0xf0;
            if status == expected {
                return;
            }
            assert_ne!(status, 0xd0, "unexpected format result");
            runtime.machine_mut().fdc.tick();
        }
        panic!("format request/result deadline exceeded");
    }

    fn finish_format(runtime: &mut SpectrumPlus3Runtime, rest: &[u8]) {
        for &byte in rest {
            wait_format(runtime, 0xb0);
            runtime.machine_mut().fdc.write_data(byte);
        }
        wait_format(runtime, 0xd0);
        assert_eq!(drain_fdc_result(runtime), [0, 0, 0, 0, 0, 2, 2]);
        assert_saved_bytes(runtime, &vec![0x6d; 512]);
    }

    #[test]
    fn format_snapshot_resumes_every_id_boundary_and_gap_without_source_replay() {
        // Before any ID, between each ID byte, and during the final fill/gap.
        for accepted in 0..=4 {
            let (mut original, source) = writable_sector_runtime(true);
            send_fdc_command(&mut original, &[0x4d, 0, 2, 1, 0x52, 0x6d]);
            let ids = [0, 0, 1, 2];
            for &byte in &ids[..accepted] {
                wait_format(&mut original, 0xb0);
                original.machine_mut().fdc.write_data(byte);
            }
            for _ in 0..27 {
                original.machine_mut().fdc.tick();
            }
            let saved = original.snapshot().expect("format checkpoint");
            let mut restored = SpectrumPlus3Runtime::blank();
            restored.restore(&saved).expect("restore format checkpoint");
            assert_eq!(restored.snapshot().expect("re-encode"), saved);
            finish_format(&mut original, &ids[accepted..]);
            finish_format(&mut restored, &ids[accepted..]);
            assert_eq!(
                original.snapshot().expect("uninterrupted"),
                restored.snapshot().expect("resumed")
            );
            assert_eq!(
                restored.disk_images()[0].bytes,
                source,
                "source cache is not the formatted media"
            );
            let completed = original.snapshot().expect("completed format");
            let mut reopened = SpectrumPlus3Runtime::blank();
            reopened
                .restore(&completed)
                .expect("restore completed format");
            assert_saved_bytes(&mut reopened, &vec![0x6d; 512]);
        }
    }

    #[test]
    fn protected_mount_stays_protected_after_restore() {
        let (original, _) = writable_sector_runtime(false);
        let saved = original.snapshot().expect("protected snapshot");
        let mut restored = SpectrumPlus3Runtime::blank();
        restored.restore(&saved).expect("restore protected mount");
        send_fdc_command(&mut restored, &[4, 0]);
        assert_eq!(restored.machine_mut().fdc.read_data() & 0x60, 0x60);
        send_fdc_command(&mut restored, &[0x45, 0, 0, 0, 1, 2, 1, 0x2a, 0xff]);
        assert_eq!(drain_fdc_result(&mut restored), [0x40, 2, 0, 0, 0, 1, 2]);
        assert_saved_bytes(&mut restored, &vec![0xe5; 512]);
    }
    include!("snapshot/read_id_tests.rs");
    include!("snapshot/transfer_signal_tests.rs");
    include!("snapshot/read_data_tests.rs");
    include!("snapshot/write_data_search_tests.rs");
    include!("snapshot/format_tests.rs");
    include!("snapshot/motion_tests.rs");
}
