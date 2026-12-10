//! The A500+ decodes through the same 5719 Gary as the A500. The vAmigaTS
//! Memory/Rom/mirror customC1-customD2 and kickmirror1 A500+ photos show its
//! custom-register and Kickstart mirrors.
use common_commodore_amiga_ecs::{AgnusRegion, Configuration, EcsCore, RamConfig};

struct A500PlusPal;
impl Configuration for A500PlusPal {
    const REGION: AgnusRegion = AgnusRegion::Pal;
    const HAS_GAYLE: bool = false;
    const MACHINE_ID: &'static str = "test-gary-mirrors";
}

fn board(kickstart: Vec<u8>) -> EcsCore<A500PlusPal> {
    EcsCore::<A500PlusPal>::with_ram_config(
        kickstart,
        RamConfig {
            chip_kb: 1024,
            slow_kb: 0,
            fast_kb: 0,
        },
    )
}

#[test]
fn custom_registers_answer_across_the_bank_except_d8_to_dd() {
    let mut board = board(vec![0; 512 * 1024]);

    for base in [0x00C0_0000, 0x00C8_1000, 0x00D7_F000, 0x00DE_0000] {
        board.poke_word(0x00DF_F09A, 0x7FFF);
        board.poke_word(base + 0x09A, 0xC000);
        assert_eq!(board.read_word(base + 0x01C), 0x4000, "${base:06X}");
    }
    for base in [0x00D8_0000, 0x00DA_1000, 0x00DD_F000] {
        board.poke_word(0x00DF_F09A, 0x7FFF);
        board.poke_word(base + 0x09A, 0xC000);
        assert_eq!(board.read_word(0x00DF_F01C), 0x0000, "${base:06X}");
    }
}

#[test]
fn kickstart_also_answers_at_e00000() {
    let rom: Vec<u8> = (0..512 * 1024)
        .map(|i: usize| (i ^ (i >> 8)) as u8)
        .collect();
    let board = board(rom);

    for offset in [0x0000_0000, 0x0000_1234, 0x0004_0010, 0x0007_FFFE] {
        assert_eq!(
            board.read_word(0x00E0_0000 + offset),
            board.read_word(0x00F8_0000 + offset),
            "offset ${offset:06X}"
        );
    }
}
