use super::*;

const MARKER: [u8; 16] = [
    0x6d, 0x2a, 0x9f, 0x53, 0x04, 0x7b, 0xb1, 0xec, 0x1d, 0xa8, 0x50, 0xd7, 0x2c, 0x46, 0x91, 0xfe,
];

#[test]
#[ignore = "DIAGNOSTIC: requires stock Dragon BASIC ROM via EMU198X_DRAGON32_ROM"]
fn stock_dragon32_csave_waveform() {
    let rom_path = std::env::var_os("EMU198X_DRAGON32_ROM").expect("stock Dragon 32 ROM path");
    let rom = std::fs::read(rom_path).expect("read ROM");
    let mut machine = DragonState::new(rom.as_slice().try_into().expect("16 KiB ROM"));
    for _ in 0..120 {
        assert!(machine.run_frame(0).1);
    }
    for (address, value) in (0x5000..).zip(MARKER) {
        machine.poke(address, value);
    }
    let command = "CSAVEM\"MARK\",20480,20495,20480";
    for (key, shift) in command.chars().map(chord) {
        tap(&mut machine, key, shift);
        for _ in 0..8 {
            assert!(machine.run_frame(0).1);
        }
    }
    machine
        .keyboard_mut()
        .press(MatrixKey::from_dragon_key(DragonKey::Enter))
        .expect("valid key");
    let mut trace = Vec::new();
    let mut last = (machine.cassette_motor_on(), machine.memory.pia1.pa & 0xfc);
    assert!(!last.0);
    let screen = machine.capture_text_screen().to_plain_text();
    assert!(screen.contains(command), "{screen}");

    for cycle in 0..8_000_000 {
        if cycle == 75_000 {
            machine
                .keyboard_mut()
                .release(MatrixKey::from_dragon_key(DragonKey::Enter))
                .expect("valid key");
        }
        let before = machine.master_ticks();
        machine.step_cycle();
        let pins = (machine.cassette_motor_on(), machine.memory.pia1.pa & 0xfc);
        if pins != last {
            let now = machine.master_ticks();
            if last.0 || pins.0 {
                trace.push((now - CpuPhaseMasterTicks::split(now - before).e_low, pins));
            }
            last = pins;
        }
    }
    let screen = machine.capture_text_screen().to_plain_text();
    assert_eq!(
        screen.lines().filter(|line| line.trim() == "OK").count(),
        2,
        "{screen}"
    );
    // This observer uses the CPU-cycle pin readings and the write phase;
    // it deliberately does not use the recorder's runs or its decoder.
    assert_eq!(trace.iter().filter(|(_, pins)| !pins.0).count(), 2);
    let rise_counts = trace
        .split_inclusive(|(_, pins)| !pins.0)
        .map(|window| {
            window
                .windows(2)
                .filter(|pair| {
                    let (_, (_, previous)) = pair[0];
                    let (_, (motor, level)) = pair[1];
                    motor && previous < 0x80 && level >= 0x80
                })
                .count()
        })
        .collect::<Vec<_>>();
    assert_eq!(rise_counts, [1_192, 1_248]);

    assert_eq!(trace.last().map(|(_, pins)| pins.0), Some(false));
    if let Some(path) = std::env::var_os("EMU198X_DRAGON_WAVEFORM") {
        use std::fmt::Write as _;
        let mut csv = String::from("master_tick,motor,dac\n");
        for (tick, (motor, dac)) in trace {
            writeln!(csv, "{tick},{},{dac}", u8::from(motor)).expect("write row");
        }
        std::fs::write(path, csv).expect("write optional waveform");
    }
}

fn tap(machine: &mut DragonState, key: DragonKey, shift: bool) {
    if shift {
        machine
            .keyboard_mut()
            .press(MatrixKey::from_dragon_key(DragonKey::Shift))
            .expect("valid key");
    }
    machine
        .keyboard_mut()
        .press(MatrixKey::from_dragon_key(key))
        .expect("valid key");
    for _ in 0..8 {
        assert!(machine.run_frame(0).1);
    }
    machine
        .keyboard_mut()
        .release(MatrixKey::from_dragon_key(key))
        .expect("valid key");
    machine
        .keyboard_mut()
        .release(MatrixKey::from_dragon_key(DragonKey::Shift))
        .expect("valid key");
}

fn chord(ch: char) -> (DragonKey, bool) {
    if ch == '"' {
        return (DragonKey::Digit2, true);
    }
    let label = ch.to_ascii_lowercase().to_string();
    (DragonKey::from_label(&label).expect("Dragon key"), false)
}
