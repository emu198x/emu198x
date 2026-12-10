//! Famicom Disk System disks through the runtime, with a synthetic BIOS
//! and disk built here. No Nintendo BIOS or commercial disk is needed.

use emu198x_runtime_nintendo_nes::{
    FDS_BIOS_FIRMWARE_ID, FDS_DISK_SLOT, FDS_MAPPER_NUMBER, Model, NesRuntime,
};
use emu198x_shell::{
    FirmwareImage, FirmwareSet, HostIo, MachineCore, MachineError, MachineTime, MediaImage,
    MediaKind, MediaSet, NullAudioSink, NullFrameSink, NullTraceSink, ResetKind,
};

const SIDE_LEN: usize = 65_500;
const FRAME_TICKS: u64 = 341 * 262;

fn null_host() -> HostIo<'static> {
    HostIo {
        input_events: &[],
        frame_sink: Box::leak(Box::new(NullFrameSink)),
        audio_sink: Box::leak(Box::new(NullAudioSink)),
        trace_sink: Box::leak(Box::new(NullTraceSink)),
    }
}

/// A two-sided `.fds` file with the fwNES header; each side holds only a
/// disk info block whose filler byte names the side.
fn disk() -> Vec<u8> {
    let mut file = b"FDS\x1A\x02".to_vec();
    file.resize(16, 0);
    for side in 0..2u8 {
        let mut bytes = vec![0x01];
        bytes.extend_from_slice(b"*NINTENDO-HVC*");
        bytes.resize(56, 0xA0 + side);
        bytes.resize(SIDE_LEN, 0);
        file.extend(bytes);
    }
    file
}

/// A BIOS that reads the inserted side into `$0300` through the disk IRQ.
fn bios() -> Vec<u8> {
    let mut bios = vec![0xEA; 8192];
    let program = [
        0xA9, 0x40, 0x8D, 0x17, 0x40, // no APU frame IRQ
        0xA9, 0xC5, 0x8D, 0x25, 0x40, // drive: read, ready, IRQ, motor
        0xA2, 0x00, 0x58, // LDX #0, CLI
        0x4C, 0x0D, 0xE0, // idle
        0xAD, 0x31, 0x40, // IRQ: LDA $4031
        0xE0, 0x10, 0xB0, 0x04, // CPX #16, BCS +4
        0x9D, 0x00, 0x03, 0xE8, // STA $0300,X; INX
        0x40, // RTI
    ];
    bios[..program.len()].copy_from_slice(&program);
    bios[0x1FFA..].copy_from_slice(&[0x1B, 0xE0, 0x00, 0xE0, 0x10, 0xE0]);
    bios
}

fn runtime_with_bios() -> NesRuntime {
    let bios = bios();
    let mut firmware = FirmwareSet::new();
    firmware.push(FirmwareImage::new(FDS_BIOS_FIRMWARE_ID, &bios));
    NesRuntime::from_firmware(Model::NesNtsc, &firmware).expect("runtime")
}

fn load_disk(runtime: &mut NesRuntime, file: &[u8]) -> Result<(), MachineError> {
    let mut media = MediaSet::new();
    media.push(MediaImage::new(FDS_DISK_SLOT, MediaKind::Disk, file));
    runtime.load_media(&media)
}

fn run_frames(runtime: &mut NesRuntime, frames: u64) {
    let target = runtime.time().get() + frames * FRAME_TICKS;
    runtime
        .run_until(MachineTime::new(target), &mut null_host())
        .expect("run");
}

fn ram(runtime: &NesRuntime, addr: u16) -> u8 {
    runtime.machine().expect("machine").peek(addr)
}

#[test]
fn a_disk_boots_from_side_a() {
    let mut runtime = runtime_with_bios();
    load_disk(&mut runtime, &disk()).expect("disk loads");
    assert!(runtime.has_disk());
    assert_eq!(runtime.cartridge_mapper(), Some(FDS_MAPPER_NUMBER));
    assert_eq!(runtime.disk_side_count(), 2);
    assert_eq!(runtime.inserted_disk_side(), Some(0));
    run_frames(&mut runtime, 25);
    assert_eq!(ram(&runtime, 0x0300), 0x01);
    assert_eq!(ram(&runtime, 0x030F), 0xA0, "side A's filler");
}

#[test]
fn flipping_the_disk_reads_side_b_after_a_reset() {
    let mut runtime = runtime_with_bios();
    load_disk(&mut runtime, &disk()).expect("disk loads");
    runtime.insert_disk_side(None);
    assert_eq!(runtime.inserted_disk_side(), None);
    runtime.insert_disk_side(Some(1));
    run_frames(&mut runtime, 25);
    assert_eq!(ram(&runtime, 0x030F), 0xA1, "side B's filler");
    // A reset rebuilds the adapter from the disk as it now stands, with
    // side A back in the drive.
    runtime.reset(ResetKind::Hard);
    assert_eq!(runtime.inserted_disk_side(), Some(0));
    assert_eq!(runtime.disk_image().expect("encode disk"), Some(disk()));
}

#[test]
fn a_snapshot_keeps_the_disk_and_drive() {
    let mut runtime = runtime_with_bios();
    load_disk(&mut runtime, &disk()).expect("disk loads");
    run_frames(&mut runtime, 20);
    let snapshot = runtime.snapshot().expect("snapshot");
    run_frames(&mut runtime, 5);
    let expected: Vec<u8> = (0..16).map(|i| ram(&runtime, 0x0300 + i)).collect();

    let mut restored = runtime_with_bios();
    restored.restore(&snapshot).expect("restore");
    assert!(restored.has_disk());
    run_frames(&mut restored, 5);
    let actual: Vec<u8> = (0..16).map(|i| ram(&restored, 0x0300 + i)).collect();
    assert_eq!(actual, expected);
}

#[test]
fn written_disk_bytes_survive_export_restore_and_reset() {
    for header_len in [0, 16] {
        let mut runtime = runtime_with_bios();
        let file = disk();
        let original = if header_len == 0 { &file[16..] } else { &file };
        load_disk(&mut runtime, original).expect("disk loads");
        let mapper = runtime.machine_mut().expect("live machine").mapper_mut();

        // Consume the start mark and the 15 bytes preceding the first filler.
        mapper.cpu_write(0x4025, 0x45); // read, ready, motor on
        for _ in 0..16 {
            let ready = (0..750_000).any(|_| {
                mapper.cpu_tick();
                mapper.cpu_read(0x4030) & 0x02 != 0
            });
            assert!(ready, "disk byte arrived");
            mapper.cpu_read_expansion(0x4031).expect("disk register");
        }
        // The next byte on the track differs from the initially loaded file.
        mapper.cpu_write(0x4025, 0x41); // write, ready, motor on
        mapper.cpu_write(0x4024, 0x67);
        assert!((0..1000).any(|_| {
            mapper.cpu_tick();
            mapper.cpu_read(0x4030) & 0x02 != 0
        }));
        mapper.cpu_write(0x4025, 0); // stop without touching later bytes

        let mut expected = original.to_vec();
        expected[header_len + 15] = 0x67;
        assert_ne!(expected, original);
        let exported = runtime.disk_image().expect("encode disk");
        assert!(
            exported.as_deref() == Some(expected.as_slice()),
            "write is exported"
        );

        let saved = runtime.snapshot().expect("live disk snapshot");
        let mut restored = NesRuntime::blank(Model::NesNtsc);
        restored.restore(&saved).expect("restore written disk");
        let exported = restored.disk_image().expect("encode restored disk");
        assert!(
            exported.as_deref() == Some(expected.as_slice()),
            "restore retains the write"
        );
        restored.reset(ResetKind::Hard);
        let exported = restored.disk_image().expect("encode after reset");
        assert!(
            exported.as_deref() == Some(expected.as_slice()),
            "reset retains the write"
        );
    }
}

#[test]
fn a_disk_needs_the_bios() {
    let mut runtime = NesRuntime::blank(Model::NesNtsc);
    let error = load_disk(&mut runtime, &disk()).expect_err("no BIOS");
    assert!(
        matches!(error, MachineError::MissingFirmware { ref id } if id == FDS_BIOS_FIRMWARE_ID)
    );
    assert!(runtime.set_fds_bios(vec![0; 100]).is_err(), "8 KiB only");
}

#[test]
fn only_the_famicom_model_has_a_disk_slot() {
    let mut runtime = NesRuntime::blank(Model::NesPal);
    let error = load_disk(&mut runtime, &disk()).expect_err("no disk slot");
    assert!(matches!(error, MachineError::UnknownMediaSlot { .. }));
    let mut runtime = runtime_with_bios();
    let mut media = MediaSet::new();
    media.push(MediaImage::new(FDS_DISK_SLOT, MediaKind::Cartridge, &[]));
    assert!(matches!(
        runtime.load_media(&media),
        Err(MachineError::UnsupportedMediaKind { .. })
    ));
    assert!(matches!(
        load_disk(&mut runtime, &[0; 10]),
        Err(MachineError::InvalidMedia { .. })
    ));
}

#[test]
fn a_restored_disk_keeps_its_own_bios_when_reset_without_host_firmware() {
    let mut original = runtime_with_bios();
    load_disk(&mut original, &disk()).expect("disk");
    run_frames(&mut original, 3);
    let saved = original.snapshot().expect("save contains adapter BIOS");
    let mut restored = NesRuntime::blank(Model::NesNtsc);
    restored.restore(&saved).expect("self-contained live disk");
    assert!(restored.has_disk());
    restored.reset(ResetKind::Hard);
    assert!(
        restored.has_disk(),
        "reset must retain the BIOS carried by the restored adapter"
    );
    run_frames(&mut restored, 25);
    assert_eq!(ram(&restored, 0x030F), 0xA0);
}
