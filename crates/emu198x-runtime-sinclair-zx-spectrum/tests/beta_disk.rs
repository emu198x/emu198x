use emu198x_common_sinclair_zx_spectrum::Peripheral;
use emu198x_runtime_sinclair_zx_spectrum::{Pentagon128Runtime, ScorpionZS256Runtime};
use emu198x_shell::{MachineCore, MachineError, MediaImage, MediaKind, MediaSet, ResetKind};

const DISK_A: &str = "disk-a";

fn trd() -> Vec<u8> {
    let mut image = vec![0; 655_360];
    image[0x8e3] = 0x16;
    image[0x8e7] = 0x10;
    for (index, byte) in image[..256].iter_mut().enumerate() {
        *byte = u8::try_from(index).expect("one sector");
    }
    image
}

fn scl() -> Vec<u8> {
    let mut archive = b"SINCLAIR\x01EXAMPLE C\x00\x80\x00\x01\x01".to_vec();
    archive.extend(0..=255);
    let checksum: u32 = archive.iter().map(|&byte| u32::from(byte)).sum();
    archive.extend_from_slice(&checksum.to_le_bytes());
    archive
}

fn mount(runtime: &mut impl MachineCore, bytes: &[u8], writable: bool) -> Result<(), MachineError> {
    let mut media = MediaSet::new();
    media.push(MediaImage::new(DISK_A, MediaKind::Disk, bytes).writable(writable));
    runtime.load_media(&media)
}

#[test]
fn beta_disk_mount_checks_geometry_and_protects_an_existing_disk() {
    let mut scorpion = ScorpionZS256Runtime::blank();
    let valid = trd();
    mount(&mut scorpion, &valid, false).expect("mount read-only disk");

    assert!(mount(&mut scorpion, &valid, true).is_err());
    assert!(mount(&mut scorpion, &valid[..2048], false).is_err());
    let mut single_sided = valid;
    single_sided.truncate(327_680);
    single_sided[0x8e3] = 0x18;
    assert!(mount(&mut scorpion, &single_sided, false).is_err());
    assert!(scorpion.machine().beta.has_disk(0));
    let beta = &mut scorpion.machine_mut().beta;
    beta.write(0xff, 0x1c);
    beta.write(0x5f, 1);
    beta.write(0x1f, 0x80);
    assert_eq!(beta.read(0x7f), 0);
    assert_eq!(beta.read(0x7f), 1);

    scorpion.reset(ResetKind::Hard);
    assert!(scorpion.machine().beta.has_disk(0));
    scorpion.eject_media(DISK_A).expect("eject disk");
    assert!(!scorpion.machine().beta.has_disk(0));
}

#[test]
fn trd_with_a_sinclair_filename_remains_a_trd() {
    let mut runtime = ScorpionZS256Runtime::blank();
    let mut image = trd();
    image[..9].copy_from_slice(b"SINCLAIRC");
    mount(&mut runtime, &image, false).expect("mount a valid TRD");
    assert!(runtime.machine().beta.has_disk(0));
}

#[test]
fn malformed_scl_cannot_replace_a_mounted_archive() {
    let mut runtime = ScorpionZS256Runtime::blank();
    let valid = scl();
    mount(&mut runtime, &valid, false).expect("mount the original archive");

    let mut invalid = valid.clone();
    invalid[23] = 0xff;
    let error = mount(&mut runtime, &invalid, false).expect_err("reject a changed payload");
    assert!(error.to_string().contains("bad SCL checksum"));
    assert!(mount(&mut runtime, &valid, true).is_err());

    let beta = &mut runtime.machine_mut().beta;
    beta.write(0xff, 0x0c);
    beta.write(0x5f, 1);
    beta.write(0x1f, 0x80);
    assert_eq!(beta.read(0x7f), 0);
    assert_eq!(beta.read(0x7f), 1);
}

#[test]
fn pentagon_disk_requires_firmware_before_mounting() {
    let mut runtime = Pentagon128Runtime::blank();
    let image = trd();
    let error = mount(&mut runtime, &image, false).expect_err("missing Beta firmware");
    assert!(error.to_string().contains("pentagon-trdos-rom"));
    assert!(!runtime.machine().beta.has_disk(0));

    runtime.machine_mut().memory.set_trdos_rom(&[0xc9; 16_384]);
    mount(&mut runtime, &image, false).expect("mount with Beta firmware");
    assert!(runtime.machine().beta.has_disk(0));
}

#[test]
fn beta_disk_snapshot_preserves_index_and_the_bytes_remaining_in_a_read() {
    check_snapshot_during_read(&trd(), 0x1c);
}

#[test]
fn scl_survives_snapshot_restore_during_a_read() {
    check_snapshot_during_read(&scl(), 0x0c);
}

fn check_snapshot_during_read(media: &[u8], system_register: u8) {
    let mut runtime = ScorpionZS256Runtime::blank();
    mount(&mut runtime, media, false).expect("mount read-only disk");
    let beta = &mut runtime.machine_mut().beta;
    beta.write(0xff, system_register);
    beta.write(0x5f, 1);
    beta.write(0x1f, 0x80);
    for byte in 0..53 {
        assert_eq!(beta.read(0x7f), byte);
    }
    assert!(beta.restore_index_phase(699_993));
    let snapshot = runtime.snapshot().expect("save during the transfer");

    let mut restored = ScorpionZS256Runtime::blank();
    restored.restore(&snapshot).expect("restore the transfer");
    for machine in [&mut runtime, &mut restored] {
        let beta = &mut machine.machine_mut().beta;
        assert_eq!(beta.index_phase(), 699_993);
        assert_eq!(beta.read(0x1f) & 0x03, 0x03);
        for byte in 53..=255 {
            assert_eq!(beta.read(0x7f), byte);
        }
        assert_eq!(beta.read(0xff) & 0xc0, 0x80);
        assert_eq!(beta.read(0x1f) & 0x03, 0x00);

        beta.write(0x1f, 0x00);
        for _ in 0..7 {
            assert_eq!(beta.read(0x1f) & 0x02, 0x02);
            beta.tick_tstate();
        }
        assert_eq!(beta.read(0x1f) & 0x02, 0);

        beta.write(0x1f, 0x80);
        assert_eq!(beta.read(0x7f), 0);
        assert_eq!(beta.read(0x7f), 1);
    }
}
