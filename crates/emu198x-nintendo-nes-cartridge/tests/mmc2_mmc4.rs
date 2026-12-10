//! Marker ROMs with a distinct byte in each program and pattern bank.
use emu198x_nintendo_nes_cartridge::{Mapper, Mirroring, parse_ines};

fn cartridge(mapper: u8, battery: bool) -> Vec<u8> {
    let prg_banks = if mapper == 9 { 8 } else { 16 };
    let mut image = b"NES\x1a".to_vec();
    image.extend([prg_banks, 16, (mapper << 4) | (u8::from(battery) << 1)]);
    image.resize(16, 0);
    for bank in 0..prg_banks * 2 {
        image.extend(std::iter::repeat_n(0x80 + bank, 8192));
    }
    for bank in 0..32 {
        image.extend(std::iter::repeat_n(0x40 + bank, 4096));
    }
    image
}

fn select_pattern_banks(mapper: &mut dyn Mapper) {
    for (address, register) in [(0xbfff, 1), (0xcfff, 2), (0xdfff, 3), (0xefff, 4)] {
        mapper.cpu_write(address, register | 0xe0);
    }
}

#[test]
fn program_windows_mirroring_and_work_ram_match_each_board() {
    for (id, expected) in [
        (9, [0x82, 0x8d, 0x8e, 0x8f]),
        (10, [0x84, 0x85, 0x9e, 0x9f]),
    ] {
        let mut cart = parse_ines(&cartridge(id, id == 10)).expect("mapper loads");
        cart.mapper.cpu_write(0x9fff, 0xff);
        assert_eq!(cart.mapper.cpu_read(0x8000), 0x80);
        cart.mapper.cpu_write(0xafff, 0xf2);
        assert_eq!(
            [0x8000, 0xa000, 0xc000, 0xe000].map(|address| cart.mapper.cpu_read(address)),
            expected
        );

        assert_eq!(cart.mapper.mirroring(), Mirroring::Horizontal);
        cart.mapper.cpu_write(0xf000, 0xfe);
        assert_eq!(cart.mapper.mirroring(), Mirroring::Vertical);
        cart.mapper.cpu_write(0xffff, 0xff);
        assert_eq!(cart.mapper.mirroring(), Mirroring::Horizontal);

        cart.mapper.cpu_write(0x6000, 0x5a);
        cart.mapper.cpu_write(0x7fff, 0xb5);
        if id == 9 {
            assert!(cart.mapper.save_ram().is_empty());
        } else {
            assert!(cart.has_battery);
            assert_eq!(cart.mapper.save_ram().len(), 8192);
            assert_eq!(cart.mapper.cpu_read(0x6000), 0x5a);
            assert_eq!(cart.mapper.cpu_read(0x7fff), 0xb5);
            cart.mapper.restore_save_ram(&[0x42]);
            assert_eq!(cart.mapper.cpu_read(0x6000), 0x42);
            assert_eq!(cart.mapper.cpu_read(0x7fff), 0xb5);
        }
    }
}

#[test]
fn every_pattern_address_returns_the_old_bank_and_only_documented_reads_latch() {
    for id in [9, 10] {
        let mut cart = parse_ines(&cartridge(id, false)).expect("mapper loads");
        select_pattern_banks(cart.mapper.as_mut());
        for addr in 0..0x2000u16 {
            for latch_fe in [false, true] {
                let initial_latch = if latch_fe { 0x0fe8 } else { 0x0fd8 };
                cart.mapper.chr_read(initial_latch);
                cart.mapper.chr_read(initial_latch + 0x1000);
                let left = if latch_fe { 0x42 } else { 0x41 };
                let right = if latch_fe { 0x44 } else { 0x43 };
                assert_eq!(
                    cart.mapper.chr_read(addr),
                    if addr < 0x1000 { left } else { right },
                    "mapper {id}, triggering byte at {addr:04x}"
                );
                assert_eq!(
                    cart.mapper.chr_read(0),
                    match addr {
                        0x0fd8 => 0x41,
                        0x0fe8 => 0x42,
                        0x0fd9..=0x0fdf if id == 10 => 0x41,
                        0x0fe9..=0x0fef if id == 10 => 0x42,
                        _ => left,
                    },
                    "mapper {id}, left latch after {addr:04x}"
                );
                assert_eq!(
                    cart.mapper.chr_read(0x1000),
                    match addr {
                        0x1fd8..=0x1fdf => 0x43,
                        0x1fe8..=0x1fef => 0x44,
                        _ => right,
                    },
                    "mapper {id}, right latch after {addr:04x}"
                );
            }
        }
        cart.mapper.chr_read(0x0fe8);
        cart.mapper.chr_write(0x0fd8, 0x5a);
        assert_eq!(cart.mapper.chr_read(0), 0x42);
        assert_eq!(cart.mapper.chr_read(0x0fd8), 0x42);
    }
}

#[test]
fn boards_reject_missing_pattern_rom() {
    for id in [9, 10] {
        let mut image = cartridge(id, false);
        image.truncate(16 + usize::from(image[4]) * 16384);
        image[5] = 0;
        let reason = parse_ines(&image).err().expect("no CHR ROM is unsupported");
        assert!(reason.contains("CHR ROM"), "{reason}");
    }
}
