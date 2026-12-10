// Included in snapshot.rs to reuse the native writable fixture.
#[test]
fn plus3_snapshot_resumes_initial_write_search_at_the_same_tick() {
    for (sector, checkpoint, next_status) in [(1, 30_000, 0xb0), (2, 780_000, 0xd0)] {
        let (mut original, source) = writable_sector_runtime(true);
        original.machine_mut().port_write(0x1ffd, 8);
        send_fdc_command(&mut original, &[3, 0xdf, 3, 0x45, 0, 0, 0, sector, 2, sector, 0x2a, 0xff]);
        original.machine_mut().advance_tstates(checkpoint);
        assert_eq!(original.machine().fdc.read_status(), 0x30);
        let saved = original.snapshot().expect("save pending write search");
        assert_eq!(saved[0], 25);
        let mut restored = SpectrumPlus3Runtime::blank();
        restored.restore(&saved).expect("restore pending write search");
        assert_eq!(restored.snapshot().expect("exact round trip"), saved);

        // Abort a restored branch before the ID is found and inspect its media.
        let mut aborted = SpectrumPlus3Runtime::blank();
        aborted.restore(&saved).expect("restore before READY loss");
        aborted.machine_mut().fdc.set_ready(0, false);
        aborted.machine_mut().fdc.tick();
        read_id_native_drain(&mut aborted, &[0x48, 0, 0, 0, 0, sector, 2]);
        let disk = aborted.machine().fdc.disk_for_export(0).expect("unchanged image");
        assert_eq!(
            emu198x_nec_upd765a::dsk::encode_extended(disk).expect("encode live"),
            emu198x_nec_upd765a::dsk::encode_extended(
                &emu198x_nec_upd765a::dsk::parse(&source).expect("source image")
            ).expect("encode source")
        );

        let finish = |runtime: &mut SpectrumPlus3Runtime| {
            let elapsed = wait_for_clocked_read_status(runtime, next_status);
            let result = if sector == 1 {
                send_fdc_bytes(runtime, &[0x6a; 512]);
                [0x40, 0x80, 0, 1, 0, 1, 2]
            } else {
                [0x40, 4, 0, 0, 0, sector, 2]
            };
            read_id_native_drain(runtime, &result);
            elapsed
        };
        let wait = finish(&mut original);
        assert!(wait > 0);
        assert_eq!(finish(&mut restored), wait);
        assert_eq!(restored.snapshot().expect("restored final"), original.snapshot().expect("original final"));
        let live = restored.machine().fdc.disk_for_export(0).expect("completed image");
        let expected = if sector == 1 { 0x6a } else { 0xe5 };
        assert!(live.sector(0, 0, 1).expect("sector 1").data.iter().all(|&byte| byte == expected));
    }
}
