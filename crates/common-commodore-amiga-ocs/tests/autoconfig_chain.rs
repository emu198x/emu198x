//! Several Zorro II boards on one A2000's Autoconfig chain.
//!
//! "Upon reset, each board appears in turn at $E80000", and a board that gets
//! an address or is told to shut up "passes a signal called CONFIG-OUT that
//! causes the next board to appear" (*Amiga Hardware Reference Manual*, 1989,
//! appendix G). The A2000's slots follow each other this way.

#[allow(dead_code)]
mod support;
#[allow(unused_imports)]
use support::*;

use common_commodore_amiga_ocs::{AutoconfigBoard, AutoconfigState, OcsCore, RamConfig};

type A2000 = OcsCore<A2000Pal>;

const PROBE: u32 = 0x00E8_0000;
const EMPTY: u16 = 0xFFFF;

/// A board whose product number says which one it is.
fn board(size_kib: u32, product: u8) -> AutoconfigBoard {
    AutoconfigBoard::fast_ram_with_identity(size_kib, 2011, product, 1)
}

/// An A2000 with these boards. Its ROM runs `RESET` and then loops.
///
/// It leaves the overlay on, so ROM fills empty space below `$400000`.
fn a2000(boards: &[(u32, u8)]) -> A2000 {
    let mut rom = vec![0; 512 * 1024];
    rom[0..4].copy_from_slice(&0x0000_4000u32.to_be_bytes());
    rom[4..8].copy_from_slice(&0x00F8_0008u32.to_be_bytes());
    rom[8..12].copy_from_slice(&[0x4E, 0x70, 0x60, 0xFE]);
    let mut amiga = A2000::with_ram_config(rom, RamConfig::bare());
    for &(size_kib, product) in boards {
        amiga.fit_autoconfig_board(board(size_kib, product));
    }
    amiga
}

/// The product number at the probe window, or `None` if no board answers.
fn product_at_probe(amiga: &A2000) -> Option<u8> {
    let (high, low) = (amiga.read_word(PROBE + 4), amiga.read_word(PROBE + 6));
    (high != EMPTY || low != EMPTY).then_some(!(((high >> 8) & 0xF0) as u8 | (low >> 12) as u8))
}

fn configure(amiga: &mut A2000, base: u32) {
    amiga.poke_word(PROBE + 0x4A, ((base >> 16) as u16) << 12);
    amiga.poke_word(PROBE + 0x48, ((base >> 20) as u16) << 12);
}

fn shut_up(amiga: &mut A2000) {
    amiga.poke_word(PROBE + 0x4C, 0);
}

fn bases(amiga: &A2000) -> Vec<Option<u32>> {
    amiga
        .autoconfig_boards()
        .iter()
        .map(AutoconfigBoard::base)
        .collect()
}

#[test]
fn each_board_appears_after_the_one_before_it_is_configured() {
    let mut amiga = a2000(&[(2048, 1), (512, 2), (64, 3)]);
    assert_eq!(product_at_probe(&amiga), Some(1));

    // The low nibble alone does not pass the chain on.
    amiga.poke_word(PROBE + 0x4A, 0);
    assert_eq!(product_at_probe(&amiga), Some(1));
    assert_eq!(
        amiga.autoconfig_boards()[1].state(),
        AutoconfigState::Unconfigured
    );

    configure(&mut amiga, 0x0020_0000);
    assert_eq!(product_at_probe(&amiga), Some(2));
    configure(&mut amiga, 0x0040_0000);
    assert_eq!(product_at_probe(&amiga), Some(3));
    configure(&mut amiga, 0x0048_0000);
    assert_eq!(product_at_probe(&amiga), None);
    assert_eq!(
        bases(&amiga),
        [Some(0x0020_0000), Some(0x0040_0000), Some(0x0048_0000)]
    );
}

#[test]
fn each_board_answers_only_in_its_own_range() {
    let mut amiga = a2000(&[(64, 1), (128, 2)]);
    configure(&mut amiga, 0x0040_0000);
    // Not mapped yet, so nothing answers here.
    amiga.poke_word(0x0042_0000, 0xDEAD);
    assert_eq!(amiga.read_word(0x0042_0000), EMPTY);
    configure(&mut amiga, 0x0042_0000);

    let ends = [0x0040_0000, 0x0040_FFFE, 0x0042_0000, 0x0043_FFFE];
    for (addr, value) in ends.into_iter().zip(0x1111u16..) {
        assert_eq!(amiga.read_word(addr), 0, "{addr:06X}");
        amiga.poke_word(addr, value);
    }
    for (addr, value) in ends.into_iter().zip(0x1111u16..) {
        assert_eq!(amiga.read_word(addr), value, "{addr:06X}");
    }
    // The gap between the boards, and the space after them.
    for addr in [0x0041_0000, 0x0041_FFFE, 0x0044_0000] {
        amiga.poke_word(addr, 0x2222);
        assert_eq!(amiga.read_word(addr), EMPTY, "{addr:06X}");
    }
    let boards = amiga.autoconfig_boards();
    assert_eq!(boards[0].ram_bytes()[..2], [0x11, 0x11]);
    assert_eq!(boards[1].ram_bytes()[..2], [0x11, 0x13]);
}

#[test]
fn shutting_up_the_middle_board_passes_the_chain_on() {
    let mut amiga = a2000(&[(64, 1), (64, 2), (64, 3)]);
    configure(&mut amiga, 0x0020_0000);
    assert_eq!(product_at_probe(&amiga), Some(2));
    shut_up(&mut amiga);
    assert_eq!(product_at_probe(&amiga), Some(3));
    configure(&mut amiga, 0x0021_0000);
    assert_eq!(product_at_probe(&amiga), None);
    assert_eq!(bases(&amiga), [Some(0x0020_0000), None, Some(0x0021_0000)]);
    assert_eq!(
        amiga.autoconfig_boards()[1].state(),
        AutoconfigState::ShutUp
    );
}

#[test]
fn a_reset_starts_the_chain_again_and_keeps_the_memory() {
    let mut amiga = a2000(&[(64, 1), (64, 2), (64, 3)]);
    configure(&mut amiga, 0x0040_0000);
    shut_up(&mut amiga);
    configure(&mut amiga, 0x0041_0000);
    amiga.poke_word(0x0040_0000, 0x1234);
    amiga.poke_word(0x0041_0000, 0x5678);

    // The program's RESET instruction.
    for _ in 0..1_000 {
        amiga.tick();
    }

    assert_eq!(bases(&amiga), [None, None, None]);
    assert_eq!(amiga.read_word(0x0040_0000), EMPTY);
    // Swap the addresses, to show that nothing of the old map is left.
    assert_eq!(product_at_probe(&amiga), Some(1));
    configure(&mut amiga, 0x0041_0000);
    assert_eq!(product_at_probe(&amiga), Some(2));
    configure(&mut amiga, 0x0042_0000);
    assert_eq!(product_at_probe(&amiga), Some(3));
    configure(&mut amiga, 0x0040_0000);
    assert_eq!(amiga.read_word(0x0041_0000), 0x1234);
    assert_eq!(amiga.read_word(0x0040_0000), 0x5678);
    assert_eq!(amiga.read_word(0x0042_0000), 0);
}

#[test]
fn a_restored_save_carries_on_part_way_along_the_chain() {
    let mut amiga = a2000(&[(64, 1), (128, 2)]);
    configure(&mut amiga, 0x0020_0000);
    amiga.poke_word(0x0020_0000, 0x1234);
    // Half way through the second board's address.
    amiga.poke_word(PROBE + 0x4A, 0x2000);

    let saved = postcard::to_allocvec(&amiga.snapshot_state()).expect("save");
    // Into a machine with no boards, so that both come from the save.
    let mut restored = a2000(&[]);
    restored
        .restore_snapshot_state(postcard::from_bytes(&saved).expect("load"))
        .expect("restore");

    assert_eq!(bases(&restored), [Some(0x0020_0000), None]);
    assert_eq!(product_at_probe(&restored), Some(2));
    restored.poke_word(PROBE + 0x48, 0x2000);
    assert_eq!(bases(&restored), [Some(0x0020_0000), Some(0x0022_0000)]);
    assert_eq!(product_at_probe(&restored), None);
    restored.poke_word(0x0022_0000, 0x5678);
    assert_eq!(restored.read_word(0x0020_0000), 0x1234);
    assert_eq!(restored.read_word(0x0022_0000), 0x5678);

    // And again with both boards mapped.
    let saved = postcard::to_allocvec(&restored.snapshot_state()).expect("save");
    let mut again = a2000(&[]);
    again
        .restore_snapshot_state(postcard::from_bytes(&saved).expect("load"))
        .expect("restore");
    assert_eq!(again.read_word(0x0020_0000), 0x1234);
    assert_eq!(again.read_word(0x0022_0000), 0x5678);
    assert!(saved == postcard::to_allocvec(&again.snapshot_state()).expect("save"));
}

#[test]
fn no_board_and_one_board_behave_as_they_did() {
    let empty = a2000(&[]);
    assert!(empty.autoconfig().is_none());
    assert_eq!(product_at_probe(&empty), None);

    let mut one = A2000::with_ram_config(
        vec![0; 512 * 1024],
        RamConfig {
            fast_kb: 512,
            ..RamConfig::bare()
        },
    );
    assert_eq!(one.autoconfig_boards().len(), 1);
    assert_eq!(product_at_probe(&one), Some(9));
    configure(&mut one, 0x0020_0000);
    assert_eq!(product_at_probe(&one), None);
    assert_eq!(
        one.autoconfig().and_then(AutoconfigBoard::base),
        Some(0x0020_0000)
    );
}

#[test]
fn an_a530_comes_before_every_board() {
    use common_commodore_amiga_ocs::{A530Config, A530RamSize};
    let mut amiga = AmigaOcs::with_gvp_a530_config(
        vec![0; 512 * 1024],
        RamConfig {
            fast_kb: 64,
            ..RamConfig::bare()
        },
        A530Config::new(A530RamSize::Mib1, 1),
    );
    amiga.fit_autoconfig_board(board(64, 2));
    for base in [0x2000, 0x3000, 0x4000] {
        amiga.poke_word(PROBE + 0x4A, 0);
        amiga.poke_word(PROBE + 0x48, base);
    }
    let a530 = amiga.gvp_a530().expect("fitted").autoconfig_state();
    assert_eq!(a530, AutoconfigState::Configured { base: 0x0020_0000 });
    let mapped: Vec<_> = amiga
        .autoconfig_boards()
        .iter()
        .map(|board| (board.product_id(), board.base()))
        .collect();
    assert_eq!(mapped, [(9, Some(0x0030_0000)), (2, Some(0x0040_0000))]);
    assert_eq!(amiga.read_word(PROBE), EMPTY);
}
