// Included in snapshot.rs's test module to reuse the native envelope helpers.
// Synthetic sector images and input levels; no firmware or save-state artifacts.
fn read_id_native_fixture(kind: &str) -> (SpectrumPlus3Runtime, Vec<u8>, Vec<u8>) {
    use emu198x_shell::{MediaImage, MediaKind, MediaSet};
    let (_, template) = writable_sector_runtime(false);
    let mut image = emu198x_nec_upd765a::dsk::parse(&template).expect("source template");
    let sector = image.tracks[0][0].sectors[0].clone();
    image.tracks[0][0].sectors = if kind == "missing-id" {
        vec![]
    } else {
        let second = if kind == "later-read" { 8 } else { 9 };
        [7, second]
            .into_iter()
            .map(|id| {
                let mut next = sector.clone();
                next.c = 7;
                next.h = 3;
                next.id = id;
                next.n = 1;
                next.st1 = if matches!(kind, "id-crc" | "data-crc") {
                    0x20
                } else {
                    0
                };
                next.st2 = if kind == "data-crc" { 0x20 } else { 0 };
                next.data = vec![id; 256];
                next
            })
            .collect()
    };
    image.sides = 2;
    image.tracks.push(image.tracks[0].clone());
    let source = emu198x_nec_upd765a::dsk::encode_extended(&image).expect("authored EDSK");
    let mut runtime = SpectrumPlus3Runtime::blank();
    let mut media = MediaSet::new();
    media.push(MediaImage::new("disk-a", MediaKind::Disk, &source));
    runtime.load_media(&media).expect("mount authored fixture");
    runtime.machine_mut().fdc.set_ready(0, kind != "not-ready");
    let live = postcard::to_allocvec(
        runtime
            .machine()
            .fdc
            .disk_for_export(0)
            .expect("live image"),
    )
    .expect("live identity");
    (runtime, source, live)
}

fn read_id_native_expected(kind: &str, selected: u8, id: u8) -> [u8; 7] {
    match kind {
        "missing-id" => [selected | 0x40, 5, 0, 0, selected >> 2, 1, 2],
        "not-ready" => [selected | 0x48, 0, 0, 0, selected >> 2, 1, 2],
        _ => [
            selected | if kind == "id-crc" { 0x40 } else { 0 },
            if kind == "id-crc" { 0x24 } else { 0 },
            0,
            7,
            3,
            id,
            1,
        ],
    }
}

fn read_id_native_drain(runtime: &mut SpectrumPlus3Runtime, expected: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(expected.len());
    for &byte in expected {
        assert_eq!(
            runtime.machine().fdc.read_status(),
            0xd0,
            "Read ID result available"
        );
        let observed = runtime.machine_mut().fdc.read_data();
        assert_eq!(observed, byte, "Read ID expected result");
        assert!(
            !runtime.machine().fdc.interrupt,
            "Read ID result read acknowledges IRQ"
        );
        result.push(observed);
    }
    assert_eq!(
        runtime.machine().fdc.read_status(),
        0x80,
        "Read ID result drained"
    );
    assert_eq!(
        runtime.machine_mut().fdc.read_data(),
        0xff,
        "no duplicate result"
    );
    result
}

fn read_id_native_case(
    kind: &str,
    selected: u8,
    boundary: i8,
    control: Option<&str>,
) -> serde_json::Value {
    let (mut original, source, live) = read_id_native_fixture(kind);
    let idle = original.snapshot().expect("idle fixture snapshot");
    let expected = read_id_native_expected(kind, selected, 7);
    if boundary >= -1 {
        send_fdc_command(&mut original, &[0x4a]);
    }
    if boundary >= 0 {
        send_fdc_command(&mut original, &[selected]);
    }
    let prefix = usize::try_from(boundary.max(0)).expect("nonnegative prefix");
    let mut before = Vec::with_capacity(prefix);
    for &byte in &expected[..prefix] {
        before.push(original.machine_mut().fdc.read_data());
        assert_eq!(before.last(), Some(&byte), "Read ID precheckpoint result");
    }
    let msr = match boundary {
        -2 | 7 => 0x80,
        -1 => 0x90,
        _ => 0xd0,
    };
    assert_eq!(original.machine().fdc.read_status(), msr);
    assert_eq!(
        original.machine().fdc.interrupt,
        boundary == 0,
        "Read ID checkpoint IRQ"
    );
    let saved = original.snapshot().expect("Read ID checkpoint");
    let applied = if control == Some("idle-checkpoint") {
        &idle
    } else {
        &saved
    };
    let mut restored = SpectrumPlus3Runtime::blank();
    restored.restore(applied).expect("restore Read ID boundary");
    assert!(
        restored.snapshot().expect("roundtrip") == *applied,
        "Read ID byte-identical roundtrip"
    );
    assert_eq!(
        restored.machine().fdc.read_status(),
        msr,
        "Read ID checkpoint MSR"
    );
    assert_eq!(
        restored.machine().fdc.interrupt,
        boundary == 0,
        "restored Read ID IRQ"
    );
    let continue_case = |runtime: &mut SpectrumPlus3Runtime| {
        if boundary == -2 {
            send_fdc_command(runtime, &[0x4a]);
        }
        if boundary < 0 {
            send_fdc_command(runtime, &[selected]);
        }
        let mut wanted = expected;
        if control == Some("wrong-result") {
            wanted[0] ^= 0x10;
        }
        let result = if boundary < 7 {
            read_id_native_drain(runtime, &wanted[prefix..])
        } else {
            vec![]
        };
        send_fdc_command(runtime, &[0x4a, selected]);
        let next_id = if matches!(kind, "missing-id" | "not-ready") {
            7
        } else {
            9
        };
        let next = read_id_native_drain(runtime, &read_id_native_expected(kind, selected, next_id));
        (result, next)
    };
    let baseline = continue_case(&mut original);
    let observed = continue_case(&mut restored);
    assert_eq!(
        observed, baseline,
        "Read ID restored continuation matches baseline"
    );
    for runtime in [&original, &restored] {
        assert_eq!(
            runtime.disk_images()[0].bytes,
            source,
            "Read ID immutable source"
        );
        assert_eq!(
            postcard::to_allocvec(runtime.machine().fdc.disk_for_export(0).expect("live disk"))
                .expect("live identity"),
            live,
            "Read ID immutable live image"
        );
    }
    assert!(
        original.snapshot().expect("baseline state") == restored.snapshot().expect("final state"),
        "Read ID final state equality"
    );
    serde_json::json!({"kind":kind,"selected":selected,"boundary":boundary,
        "checkpoint_msr":msr,"checkpoint_irq":boundary==0,"checkpoint_bytes":saved.len(),
        "precheckpoint_result":before,"expected":expected,"continuation_original":baseline,
        "continuation_restored":observed,"roundtrip_equal":true,"final_state_equal":true,
        "source_unchanged":true,"live_unchanged":true})
}

#[test]
fn read_id_native_boundaries_preserve_results_irq_and_next_id() {
    let control = std::env::var("READ_ID_NATIVE_CONTROL").ok();
    assert!(
        matches!(
            control.as_deref(),
            None | Some("idle-checkpoint" | "wrong-result")
        ),
        "known Read ID control"
    );
    if let Some(control) = control.as_deref() {
        let _ = read_id_native_case("good", 0, -1, Some(control));
        panic!("deliberate Read ID control was not rejected");
    }
    let mut cases = Vec::with_capacity(200);
    for kind in ["good", "id-crc", "data-crc", "missing-id", "not-ready"] {
        for selected in [0, 2, 4, 6] {
            for boundary in -2..=7 {
                cases.push(read_id_native_case(kind, selected, boundary, None));
            }
        }
        let (_, source, live) = read_id_native_fixture(kind);
        native_field_artifact(&format!("read-id-native-{kind}.edsk"), &source);
        native_field_artifact(&format!("read-id-native-{kind}-live.postcard"), &live);
    }
    assert_eq!(cases.len(), 200, "all Read ID native cases executed");
    native_field_artifact("read-id-native-boundaries.json", &serde_json::to_vec_pretty(&serde_json::json!({
        "schema_version":1,"qualified":false,"snapshot_version":SNAPSHOT_VERSION,
        "scope":"synthetic digital Read ID native state continuation, not ROM loading or physical timing",
        "case_count":cases.len(),"cases":cases
    })).expect("Read ID native evidence"));
}

fn clocked_read_id_fixture(kind: &str) -> SpectrumPlus3Runtime {
    use emu198x_common_sinclair_zx_spectrum::memory::MemoryBus;

    let (mut runtime, _, _) = read_id_native_fixture(kind);
    let machine = runtime.machine_mut();
    // DI; LD BC,$1FFD; LD A,8; OUT (C),A; HALT
    for (address, byte) in (0x8000..).zip([0xf3, 0x01, 0xfd, 0x1f, 0x3e, 0x08, 0xed, 0x79, 0x76]) {
        machine.memory.write(address, byte);
    }
    machine.z80.regs.pc = 0x8000;
    machine.advance_tstates(64);
    assert!(machine.z80.halt);
    runtime
}

fn finish_clocked_read_id(runtime: &mut SpectrumPlus3Runtime) -> (u32, [u8; 7]) {
    let machine = runtime.machine_mut();
    let mut ticks = 0;
    while machine.fdc.read_status() == 0x10 {
        assert!(ticks < 2_000_000, "bounded search");
        assert!(!machine.fdc.interrupt);
        machine.advance_tstates(1);
        ticks += 1;
    }
    assert_eq!(machine.fdc.read_status(), 0xd0);
    assert!(machine.fdc.interrupt);
    let bytes = std::array::from_fn(|_| machine.fdc.read_data());
    assert!(!machine.fdc.interrupt);
    (ticks, bytes)
}

#[test]
fn plus3_snapshot_resumes_head_load_and_search_on_the_same_tick() {
    // Sample during programmed head load, during a search for a recorded ID,
    // and after the first index in a search on an empty track.
    for (kind, checkpoint) in [("clean", 4_000), ("clean", 85_000), ("missing-id", 780_000)] {
        let mut live = clocked_read_id_fixture(kind);
        send_fdc_command(&mut live, &[3, 0xdf, 8, 0x4a, 0]);
        live.machine_mut().advance_tstates(checkpoint);
        assert_eq!(live.machine().fdc.read_status(), 0x10);
        let bytes = live.snapshot().expect("save active search");
        assert_eq!(bytes[0], 25);
        let mut restored = SpectrumPlus3Runtime::blank();
        restored.restore(&bytes).expect("restore active search");
        assert_eq!(restored.snapshot().expect("re-encode"), bytes);
        let baseline = finish_clocked_read_id(&mut live);
        assert_eq!(finish_clocked_read_id(&mut restored), baseline);
        let expected = read_id_native_expected(kind, 0, 7);
        assert_eq!(baseline.1, expected);
    }
}

#[test]
fn plus3_legacy_motor_on_snapshot_starts_at_index_and_keeps_pending_result() {
    let mut legacy = clocked_read_id_fixture("clean");
    send_fdc_command(&mut legacy, &[0x4a, 0]);
    while legacy.machine().fdc.read_status() == 0x10 {
        legacy.machine_mut().advance_tstates(1);
    }
    assert_eq!(legacy.machine_mut().fdc.read_data(), 0);
    let expected = read_id_native_expected("clean", 0, 7);
    let old = postcard::to_allocvec(&SpectrumRuntimeSnapshotRefV7 {
        version: AMSTRAD_SNAPSHOT_VERSION,
        profile_id: legacy.profile().profile_id.as_str(),
        time: legacy.time_value(),
        keyboard_rows: *legacy.keyboard_rows(),
        machine: legacy.machine(),
        disk_images: legacy.disk_images(),
    })
    .expect("legacy controller prefix");

    let mut restored = SpectrumPlus3Runtime::blank();
    restored.restore(&old).expect("read v20");
    read_id_native_drain(&mut restored, &expected[1..]);
    send_fdc_command(&mut restored, &[0x4a, 0]);
    // With two IDs, the first event is one quarter of a revolution after index.
    let first_id_tick = restored.machine().fdc.host_tick_hz().div_ceil(20) as u32;
    assert_eq!(finish_clocked_read_id(&mut restored), (first_id_tick, expected));
    assert_eq!(crate::SpectrumPlus2ARuntime::blank().snapshot().expect("+2A")[0], 20);
    assert_eq!(crate::SpectrumPlus2BRuntime::blank().snapshot().expect("+2B")[0], 20);
}

#[test]
fn plus3_legacy_v22_snapshot_restores_clocked_read_id() {
    let mut live = clocked_read_id_fixture("clean");
    send_fdc_command(&mut live, &[3, 0xdf, 8, 0x4a, 0]);
    live.machine_mut().advance_tstates(85_000);
    assert_eq!(live.machine().fdc.read_status(), 0x10);
    // The timing extension has the same representation for a Read ID search.
    let mut old = live.snapshot().expect("save with in-flight Read ID");
    old[0] = 22;
    let mut restored = SpectrumPlus3Runtime::blank();
    restored.restore(&old).expect("read v22");
    assert_eq!(finish_clocked_read_id(&mut restored), finish_clocked_read_id(&mut live));
    assert_eq!(restored.snapshot().expect("write v25")[0], 25);
}

#[test]
fn plus3_snapshot_resumes_initial_read_data_search_and_preamble() {
    for checkpoint_in_search in [true, false] {
        let mut live = clocked_read_id_fixture("clean");
        send_fdc_command(&mut live, &[3, 0xdf, 1, 0x46, 0, 7, 3, 9, 1, 9, 0x2a, 0xff]);
        assert_eq!(live.machine().fdc.read_status(), 0x30);
        if checkpoint_in_search {
            live.machine_mut().advance_tstates(85_000);
        } else {
            let machine = live.machine_mut();
            // Stop as soon as the ID is found, before the preamble elapses.
            for _ in 0..710_000 {
                if machine.fdc.read_status() != 0x30 {
                    break;
                }
                machine.advance_tstates(1);
            }
        }
        assert_eq!(
            live.machine().fdc.read_status(),
            if checkpoint_in_search { 0x30 } else { 0x70 }
        );
        assert!(!live.machine().fdc.interrupt);
        let bytes = live.snapshot().expect("save before first payload byte");
        assert_eq!(bytes[0], 25);
        let mut restored = SpectrumPlus3Runtime::blank();
        restored.restore(&bytes).expect("restore pre-data state");
        assert_eq!(restored.snapshot().expect("re-encode"), bytes);
        let mut old = bytes.clone();
        old[0] = 23;
        let mut legacy = SpectrumPlus3Runtime::blank();
        legacy.restore(&old).expect("read v23 initial Read Data");
        let finish = |runtime: &mut SpectrumPlus3Runtime| {
            let machine = runtime.machine_mut();
            let mut elapsed = 0;
            while machine.fdc.read_status() & 0xf0 != 0xf0 {
                assert!(elapsed < 710_000, "first byte timed out");
                assert!(!machine.fdc.interrupt);
                machine.advance_tstates(1);
                elapsed += 1;
            }
            assert!(machine.fdc.interrupt);
            let byte = machine.fdc.read_data();
            assert!(!machine.fdc.interrupt);
            (elapsed, byte)
        };
        let (wait, byte) = finish(&mut live);
        assert!(wait > 0);
        assert_eq!(byte, 9);
        assert_eq!(finish(&mut restored), (wait, byte));
        assert_eq!(finish(&mut legacy), (wait, byte));
        assert_eq!(restored.snapshot().expect("restored state"), live.snapshot().expect("live state"));
    }
}

fn wait_for_clocked_read_status(runtime: &mut SpectrumPlus3Runtime, expected: u8) -> u32 {
    let machine = runtime.machine_mut();
    let mut elapsed = 0;
    while machine.fdc.read_status() != expected {
        assert!(elapsed < 1_500_000, "clocked Read Data timed out");
        assert!(!machine.fdc.interrupt);
        machine.advance_tstates(1);
        elapsed += 1;
    }
    assert!(machine.fdc.interrupt);
    elapsed
}

#[test]
fn plus3_snapshot_restores_later_read_data_search_and_index_count() {
    for (kind, checkpoint, status, result) in [
        ("later-read", 20_000, 0xf0, [0x40, 0x80, 0, 7, 3, 8, 1]),
        ("clean", 710_000, 0xd0, [0x40, 4, 0, 7, 3, 8, 1]),
    ] {
        let mut live = clocked_read_id_fixture(kind);
        send_fdc_command(&mut live, &[3, 0xdf, 3, 0x46, 0, 7, 3, 7, 1, 8, 0x2a, 0xff]);
        for _ in 0..256 {
            wait_for_clocked_read_status(&mut live, 0xf0);
            assert_eq!(live.machine_mut().fdc.read_data(), 7);
        }
        live.machine_mut().advance_tstates(checkpoint);
        assert_eq!(live.machine().fdc.read_status(), 0x30);
        assert!(!live.machine().fdc.interrupt);
        let saved = live.snapshot().expect("save during later ID search");
        assert_eq!(saved[0], 25);
        let mut restored = SpectrumPlus3Runtime::blank();
        restored.restore(&saved).expect("restore later ID search");
        assert_eq!(restored.snapshot().expect("round trip"), saved);
        let mut old = saved.clone();
        old[0] = 24;
        let mut legacy = SpectrumPlus3Runtime::blank();
        legacy.restore(&old).expect("restore v24 later ID search");

        let finish = |runtime: &mut SpectrumPlus3Runtime| {
            let elapsed = wait_for_clocked_read_status(runtime, status);
            if status == 0xf0 {
                for _ in 0..256 {
                    wait_for_clocked_read_status(runtime, 0xf0);
                    assert_eq!(runtime.machine_mut().fdc.read_data(), 8);
                }
            }
            read_id_native_drain(runtime, &result);
            elapsed
        };
        let expected_wait = finish(&mut live);
        assert!(expected_wait > 0);
        assert_eq!(finish(&mut restored), expected_wait);
        assert_eq!(finish(&mut legacy), expected_wait);
        assert_eq!(restored.snapshot().expect("restored state"), live.snapshot().expect("live state"));
    }
}
