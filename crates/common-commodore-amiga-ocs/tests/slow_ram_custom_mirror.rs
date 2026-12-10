#[allow(dead_code)]
mod support;
#[allow(unused_imports)]
use support::*;

fn blank_kickstart() -> Vec<u8> {
    vec![0u8; 256 * 1024]
}

#[test]
fn absent_slow_ram_hole_mirrors_custom_registers() {
    let mut amiga = AmigaOcs::new(blank_kickstart());

    amiga.poke_word(0x00C3_F09A, 0xBFFF);

    assert_eq!(amiga.read_word(0x00C3_F01C), 0x3FFF);
    assert_eq!(amiga.read_word(0x00DF_F01C), 0x3FFF);
}

#[test]
fn installed_a501_slow_ram_masks_custom_mirror_until_ram_ends() {
    let mut amiga = AmigaOcs::with_slow_ram(blank_kickstart(), 512 * 1024);

    amiga.poke_word(0x00C7_F09A, 0x1357);
    assert_eq!(amiga.read_word(0x00C7_F09A), 0x1357);
    assert_eq!(amiga.read_word(0x00DF_F01C), 0x0000);

    amiga.poke_word(0x00CB_F09A, 0xBFFF);
    assert_eq!(amiga.read_word(0x00CB_F01C), 0x3FFF);
    assert_eq!(amiga.read_word(0x00DF_F01C), 0x3FFF);
}

// A500 photos of vAmigaTS Memory/Rom/mirror custC and custD: every
// unbacked address in $C00000-$D7FFFF and $DE0000-$DFFFFF answers as the
// custom registers, not only $xxFxxx, and $D80000-$DDFFFF does not.
#[test]
fn gary_mirrors_custom_registers_across_the_unbacked_bank_except_d8_to_dd() {
    let mut amiga = AmigaOcs::with_slow_ram(blank_kickstart(), 512 * 1024);

    for base in [
        0x00C8_0000,
        0x00D0_0000,
        0x00D7_E000,
        0x00DE_0000,
        0x00DF_0000,
    ] {
        amiga.poke_word(0x00DF_F09A, 0x7FFF);
        amiga.poke_word(base + 0x09A, 0xC000);
        assert_eq!(
            amiga.read_word(base + 0x01C),
            0x4000,
            "custom registers should answer at ${base:06X}"
        );
    }

    for base in [0x00D8_0000, 0x00DB_F000, 0x00DC_1000, 0x00DD_F000] {
        amiga.poke_word(0x00DF_F09A, 0x7FFF);
        amiga.poke_word(base + 0x09A, 0xC000);
        assert_eq!(
            amiga.read_word(0x00DF_F01C),
            0x0000,
            "a write at ${base:06X} must not reach INTENA"
        );
    }
}

// The kickmirror1 A500 photo and the Gary specification's NROM decode:
// Kickstart also answers at $E00000-$E7FFFF.
#[test]
fn gary_maps_kickstart_at_e00000_as_well() {
    let rom: Vec<u8> = (0..256 * 1024)
        .map(|i: usize| (i ^ (i >> 8)) as u8)
        .collect();
    let amiga = AmigaOcs::new(rom);

    for offset in [0x0000_0000, 0x0000_1234, 0x0004_0010, 0x0007_FFFE] {
        assert_eq!(
            amiga.read_word(0x00E0_0000 + offset),
            amiga.read_word(0x00F8_0000 + offset),
            "offset ${offset:06X}"
        );
    }
    assert_ne!(amiga.read_word(0x00E0_1234), 0xFFFF);
}
