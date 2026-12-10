//! Denise copies BPL1DAT into its shifters when its horizontal counter
//! matches BPLCON1, so the picture keeps to a 16-pixel grid fixed to the
//! line, whatever DDFSTRT is. The A500 photos of vAmigaTS Agnus/DDF/DDF
//! ddf1, ddf3 and ddf5 show a lores picture fetched from $3C starting where
//! one fetched from $40 does, 16 pixels right of one fetched from $38.
//! In hires the grid is 16 hires pixels, so $3C sits half-way. (#2489)

#[allow(dead_code)]
mod support;
use common_commodore_amiga_ocs::{PAL_FRAME_TICKS, RamConfig};
#[allow(unused_imports)]
use support::*;

const BITPLANE_BASE: u32 = 0x0001_0000;
const ROW: u32 = 200;

fn parked_cpu_rom() -> Vec<u8> {
    let mut rom = vec![0u8; 256 * 1024];
    rom[0..4].copy_from_slice(&0x0008_0000u32.to_be_bytes());
    rom[4..8].copy_from_slice(&0x00F8_0008u32.to_be_bytes());
    rom[8] = 0x60; // BRA.S
    rom[9] = 0xFE; // -2: branch to self
    rom
}

/// First framebuffer column on `ROW` showing playfield colour 1.
fn first_playfield_column(ddfstrt: u16, hires: bool) -> u32 {
    let mut amiga = AmigaOcs::with_ram_config(parked_cpu_rom(), RamConfig::bare());
    amiga.poke_byte(0x00BF_E201, 0x03); // drop the ROM overlay
    amiga.poke_byte(0x00BF_E001, 0x02);
    for offset in (0..0x2_0000).step_by(2) {
        amiga.poke_word(BITPLANE_BASE + offset, 0xFFFF);
    }
    amiga.poke_word(0x00DF_F180, 0x0000);
    amiga.poke_word(0x00DF_F182, 0x0FFF);
    amiga.poke_word(0x00DF_F100, if hires { 0x9200 } else { 0x1200 });
    amiga.poke_word(0x00DF_F102, 0x0000);
    amiga.poke_word(0x00DF_F0E0, (BITPLANE_BASE >> 16) as u16);
    amiga.poke_word(0x00DF_F0E2, BITPLANE_BASE as u16);
    amiga.poke_word(0x00DF_F108, 0);
    amiga.poke_word(0x00DF_F092, ddfstrt);
    amiga.poke_word(0x00DF_F094, 0x00C0);
    amiga.poke_word(0x00DF_F08E, 0x2C41);
    amiga.poke_word(0x00DF_F090, 0xF4C1);
    amiga.poke_word(0x00DF_F096, 0x8300);
    for _ in 0..2 * PAL_FRAME_TICKS {
        amiga.tick();
    }

    let (width, _) = amiga.denise().framebuffer_size();
    let row = &amiga.denise().framebuffer()[(ROW * width) as usize..((ROW + 1) * width) as usize];
    row.iter()
        .position(|&pixel| pixel & 0x00FF_FFFF == 0x00FF_FFFF)
        .expect("the playfield should reach the framebuffer") as u32
}

#[test]
fn a_lores_picture_fetched_off_the_grid_starts_on_the_next_grid_point() {
    let at_38 = first_playfield_column(0x38, false);
    let at_3c = first_playfield_column(0x3C, false);
    let at_40 = first_playfield_column(0x40, false);

    assert_eq!(at_3c, at_40, "$3C should start where $40 does");
    // 16 lores pixels, two framebuffer columns each.
    assert_eq!(at_40 - at_38, 32);
}

#[test]
fn a_hires_picture_fetched_from_3c_starts_half_way() {
    let at_38 = first_playfield_column(0x38, true);
    let at_3c = first_playfield_column(0x3C, true);
    let at_40 = first_playfield_column(0x40, true);

    assert_eq!(at_3c - at_38, 16);
    assert_eq!(at_40 - at_3c, 16);
}
