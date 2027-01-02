//! A save made while the Z80 has the 68000's bus, and saves from before the
//! bus's state was in them.

use emu198x_shell::MachineCore;
use runtime_sega_mega_drive::{MegaDriveRuntime, Model, blank, with_cartridge};

/// The 68000 loads the Z80 with a loop that reads the window, starts it, and
/// counts in work RAM.
fn cartridge() -> Vec<u8> {
    let mut words = vec![
        0x33FCu16, 0x0100, 0x00A1, 0x1100, 0x33FC, 0x0100, 0x00A1, 0x1200,
    ];
    // loop: LD A,($8000); LD ($1000),A; JR loop
    for (at, byte) in [0x3Au16, 0x00, 0x80, 0x32, 0x00, 0x10, 0x18, 0xF8]
        .into_iter()
        .enumerate()
    {
        words.extend([0x13FC, byte, 0x00A0, at as u16]);
    }
    // Reset the Z80, let it have its bus, and let it go.
    words.extend([
        0x33FC, 0x0000, 0x00A1, 0x1200, 0x33FC, 0x0000, 0x00A1, 0x1100,
    ]);
    words.extend([0x33FC, 0x0100, 0x00A1, 0x1200]);
    words.extend([0x5279, 0x00FF, 0x0000, 0x60F8]); // ADDQ.W #1,$FF0000; BRA.S back
    let mut rom = vec![0; 0x400];
    rom[1..4].copy_from_slice(&[0xFF, 0xFE, 0x00]);
    rom[6] = 0x02;
    for (i, word) in words.iter().enumerate() {
        rom[0x200 + 2 * i..][..2].copy_from_slice(&word.to_be_bytes());
    }
    rom
}

#[test]
fn a_save_part_way_through_a_window_access_resumes_in_step() {
    let mut runtime = with_cartridge(Model::Genesis, cartridge());
    let run = |runtime: &mut MegaDriveRuntime, mclks: u32| {
        for _ in 0..mclks {
            runtime.machine_mut().expect("machine").tick();
        }
    };
    run(&mut runtime, 100_000);
    let mut waiting = 0;
    // A prime step, so the saves fall on every part of an access.
    for _ in 0..200 {
        run(&mut runtime, 41);
        if !runtime.machine().expect("machine").z80().wait {
            continue;
        }
        waiting += 1;
        let save = runtime.snapshot().expect("save");
        assert_eq!(save[0], 11, "older releases must refuse it");
        let mut restored = blank(Model::Genesis);
        restored.restore(&save).expect("restore");
        assert_eq!(restored.snapshot().expect("again"), save);
        run(&mut runtime, 300);
        run(&mut restored, 300);
        assert_eq!(
            restored.snapshot().expect("ahead"),
            runtime.snapshot().expect("ahead")
        );
    }
    assert!(waiting >= 10, "{waiting} saves while the Z80 waited");
}

/// Made by release 0.93.0 from this cartridge, part way through a read.
#[test]
fn a_save_from_before_the_bus_was_saved_still_loads() {
    let save = include_bytes!("fixtures/window-read-v7.state");
    assert_eq!(save[0], 7);
    let mut runtime = blank(Model::Genesis);
    runtime.restore(save).expect("restore");
    let count = |runtime: &MegaDriveRuntime| {
        let ram = runtime.machine().expect("machine").ram();
        u16::from_be_bytes([ram[0], ram[1]])
    };
    let before = count(&runtime);
    for _ in 0..100_000 {
        runtime.machine_mut().expect("machine").tick();
    }
    assert!(count(&runtime) > before + 100, "the 68000 ran on");
    let machine = runtime.machine().expect("machine");
    assert_eq!(machine.z80_ram()[0x1000], 0x00, "the vector's first byte");
    assert_eq!(runtime.snapshot().expect("save")[0], 11);
}
