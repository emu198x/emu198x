//! Every Spectrum with a drive takes a disk, writable or not.
#![cfg(feature = "sinclair-zx-spectrum")]

use emu198x_fleet_web::Fleet;

/// 80 tracks, two sides, 16 sectors of 256 bytes, with TR-DOS's marks.
fn blank_trd() -> Vec<u8> {
    let mut disk = vec![0; 80 * 2 * 16 * 256];
    disk[0x8E3] = 0x16;
    disk[0x8E7] = 0x10;
    disk
}

#[test]
fn the_clones_take_a_trdos_disk_though_they_cannot_write_it() {
    for (variant, roms) in [
        (
            "pentagon_128",
            &["pentagon-rom-0", "pentagon-rom-1", "pentagon-trdos-rom"][..],
        ),
        (
            "scorpion_zs256",
            &[
                "scorpion-rom-0",
                "scorpion-rom-1",
                "scorpion-rom-2",
                "scorpion-rom-3",
            ][..],
        ),
    ] {
        let mut fleet = Fleet::new("sinclair-zx-spectrum", variant).expect("compiled variant");
        for id in roms {
            fleet.firmware(id, &[0xFF; 16_384]).expect("firmware");
        }
        fleet.boot().expect("boot");
        fleet.load("disk-a", &blank_trd()).expect("disk");
        assert!(
            fleet.load("disk-a", &[1, 2, 3]).is_err(),
            "{variant}: not a disk"
        );
    }
}
