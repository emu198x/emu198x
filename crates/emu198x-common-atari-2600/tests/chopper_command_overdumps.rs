//! Local ROM qualification for the two TOSEC Chopper Command overdumps.

use std::{collections::HashSet, env, fs, path::PathBuf};

use emu198x_common_atari_2600::{Atari2600Region, Atari2600State, BankingScheme, Cartridge};

fn boot(rom: Vec<u8>) -> (Vec<u64>, Vec<u32>) {
    let mut machine = Atari2600State::new(rom, Atari2600Region::Ntsc).expect("init NTSC 2600");
    machine.set_joystick_input(0xff);
    machine.set_switch_input(0xff);
    let frame_ticks = (0..200).map(|_| machine.run_frame()).collect();
    (frame_ticks, machine.framebuffer().to_vec())
}

#[test]
#[ignore = "FIXTURE: set EMU198X_ATARI_2600_CHOPPER_FIXTURES with clean, double and quad .a26 images"]
fn chopper_command_overdumps_boot_as_plain_4k() {
    let root = PathBuf::from(
        env::var_os("EMU198X_ATARI_2600_CHOPPER_FIXTURES").expect("set the fixture directory"),
    );
    let clean = fs::read(root.join("clean.a26")).expect("read clean NTSC dump");
    assert_eq!(clean.len(), 4096);

    let dumps = [
        fs::read(root.join("double.a26")).expect("read 8 KiB overdump"),
        fs::read(root.join("quad.a26")).expect("read 16 KiB overdump"),
    ];
    for (dump, copies) in dumps.iter().zip([2, 4]) {
        assert_eq!(dump.len(), copies * clean.len());
        assert!(dump.chunks_exact(clean.len()).all(|copy| copy == clean));
    }

    let mut carts = dumps
        .each_ref()
        .map(|dump| Cartridge::from_rom(dump).expect("parse overdump"));
    assert_eq!(
        carts.each_ref().map(|cart| cart.scheme()),
        [BankingScheme::None; 2]
    );
    for cart in &mut carts {
        cart.read(0x0220);
        cart.write(0x0240, 0);
        assert_eq!(cart.bank(), 0);
        let mapped: Vec<_> = (0x1000..=0x1fff).map(|addr| cart.read(addr)).collect();
        assert_eq!(mapped, clean);
    }

    let expected = boot(clean.clone());
    assert!(expected.1.iter().collect::<HashSet<_>>().len() >= 3);
    assert!(
        expected
            .1
            .iter()
            .filter(|&&px| px & 0x00ff_ffff != 0)
            .count()
            >= 1024,
        "clean dump must reach a visible playfield"
    );
    for mut dump in dumps {
        assert_eq!(boot(dump.clone()), expected, "{}-byte dump", dump.len());

        // A changed copy invalidates the repeat; a change to every copy
        // preserves the repeat but invalidates the image identity.
        dump[0] ^= 1;
        assert_ne!(
            Cartridge::from_rom(&dump)
                .expect("parse uneven dump")
                .scheme(),
            BankingScheme::None
        );
        for copy in dump.chunks_exact_mut(clean.len()).skip(1) {
            copy[0] ^= 1;
        }
        assert_ne!(
            Cartridge::from_rom(&dump)
                .expect("parse modified overdump")
                .scheme(),
            BankingScheme::None
        );
    }
}
