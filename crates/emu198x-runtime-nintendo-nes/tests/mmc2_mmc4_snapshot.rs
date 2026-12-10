//! Check reads across automatic bank changes and a real version-3 restore.
use emu198x_runtime_nintendo_nes::{Model, NesRuntime};
use emu198x_shell::{MachineCore, MediaImage, MediaKind, MediaSet};

fn write(program: &mut Vec<u8>, address: u16, value: u8) {
    let [lo, hi] = address.to_le_bytes();
    program.extend([0xa9, value, 0x8d, lo, hi]); // LDA #value; STA address
}

fn sample_chr(program: &mut Vec<u8>, address: u16, slot: u8) {
    let [lo, hi] = address.to_le_bytes();
    program.extend([0x2c, 0x02, 0x20]); // BIT $2002 resets the address toggle.
    write(program, 0x2006, hi);
    write(program, 0x2006, lo);
    // First PPUDATA read fills the buffer. The second returns that byte.
    program.extend([0xad, 0x07, 0x20, 0xad, 0x07, 0x20, 0x85, slot]);
}

fn cartridge(mapper: u8) -> Vec<u8> {
    let mut program = vec![0x78, 0xd8, 0xa2, 0xff, 0x9a]; // SEI; CLD; LDX #$ff; TXS
    write(&mut program, 0x2000, 0);
    write(&mut program, 0x2001, 0);
    program.extend([0x2c, 2, 0x20]); // Discard initial vblank.
    for _ in 0..2 {
        program.extend([0x2c, 2, 0x20, 0x10, 0xfb]); // BIT $2002; BPL back to BIT.
    }
    for (address, bank) in [
        (0xa000, 2),
        (0xb000, 1),
        (0xc000, 2),
        (0xd000, 3),
        (0xe000, 4),
    ] {
        write(&mut program, address, bank);
    }
    write(&mut program, 0x6000, 0x51);
    sample_chr(&mut program, 0x0fd8, 0x10);
    sample_chr(&mut program, 0x1fd9, 0x11);
    write(&mut program, 0x03ff, 0xa5); // Save with both FD banks selected.
    sample_chr(&mut program, 0x0000, 0x12);
    sample_chr(&mut program, 0x1000, 0x13);
    sample_chr(&mut program, 0x0fe8, 0x14);
    sample_chr(&mut program, 0x1fef, 0x15);
    sample_chr(&mut program, 0x0000, 0x16);
    sample_chr(&mut program, 0x1000, 0x17);
    sample_chr(&mut program, 0x0fd9, 0x18);
    sample_chr(&mut program, 0x0000, 0x19);
    write(&mut program, 0x03ff, 0x5a);
    let stop = 0xe100 + u16::try_from(program.len()).expect("short program");
    program.push(0x4c);
    program.extend(stop.to_le_bytes());

    let prg_banks = 8u8;
    let mut image = b"NES\x1a".to_vec();
    image.extend([prg_banks, 16, mapper << 4]);
    image.resize(16, 0);
    for bank in 0..prg_banks * 2 {
        image.extend(std::iter::repeat_n(0x80 + bank, 8192));
    }
    let prg_end = image.len();
    let code_start = prg_end - 0x1f00;
    image[code_start..code_start + program.len()].copy_from_slice(&program);
    for vector in [prg_end - 6, prg_end - 4, prg_end - 2] {
        image[vector..vector + 2].copy_from_slice(&0xe100u16.to_le_bytes());
    }
    for bank in 0..32 {
        image.extend(std::iter::repeat_n(0x40 + bank, 4096));
    }
    image
}

fn run_to_marker(runtime: &mut NesRuntime, marker: u8) {
    let machine = runtime.machine_mut().expect("cartridge machine");
    for _ in 0..2_000_000 {
        machine.tick();
        if machine.peek(0x03ff) == marker {
            return;
        }
    }
    panic!("guest did not reach marker {marker:02x}");
}

#[test]
fn both_boards_resume_mid_guest_after_the_latches_change() {
    for model in [Model::NesNtsc, Model::NesPal] {
        for mapper in [9, 10] {
            let mut uninterrupted = NesRuntime::blank(model);
            let image = cartridge(mapper);
            let mut media = MediaSet::new();
            media.push(MediaImage::new("cartridge-1", MediaKind::Cartridge, &image));
            uninterrupted.load_media(&media).expect("mapper loads");
            run_to_marker(&mut uninterrupted, 0xa5);

            let saved = uninterrupted.snapshot().expect("capture selected banks");
            assert_eq!(saved[0], 3);
            let mut restored = NesRuntime::blank(model);
            restored.restore(&saved).expect("restore selected banks");
            assert_eq!(restored.snapshot().expect("immediate snapshot"), saved);

            for runtime in [&mut uninterrupted, &mut restored] {
                run_to_marker(runtime, 0x5a);
                let machine = runtime.machine().expect("loaded machine");
                let observed: Vec<_> = (0x10..0x1a).map(|address| machine.peek(address)).collect();
                assert_eq!(
                    observed,
                    [
                        0x42,
                        0x44,
                        0x41,
                        0x43,
                        0x41,
                        0x43,
                        0x42,
                        0x44,
                        0x42,
                        if mapper == 9 { 0x42 } else { 0x41 }
                    ],
                    "mapper {mapper}"
                );
                assert_eq!(machine.peek(0x8000), if mapper == 9 { 0x82 } else { 0x84 });
                if mapper == 10 {
                    assert_eq!(machine.peek(0x6000), 0x51);
                }
            }
            assert_eq!(
                uninterrupted.snapshot().expect("continued snapshot"),
                restored.snapshot().expect("restored continuation")
            );
        }
    }
}
