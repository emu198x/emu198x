//! Joysticks beyond the one in controller port 1, on the OCS board: a second
//! in port 0, and two on the parallel port's four-player adapter, wired as
//! Commodore published in *Amiga Mail* volume II, "Four Can Play".

#[allow(dead_code)]
mod support;
#[allow(unused_imports)]
use support::*;

const JOY0DAT: u32 = 0x00DF_F00A;
const JOY1DAT: u32 = 0x00DF_F00C;
const POTGOR: u32 = 0x00DF_F016;
const CIA_A_PRA: u32 = 0x00BF_E001;
const CIA_A_PRB: u32 = 0x00BF_E101;
const CIA_B_PRA: u32 = 0x00BF_D000;

fn machine() -> AmigaOcs {
    AmigaOcs::new(vec![0u8; 256 * 1024])
}

/// A CIA register, which the board reads back in the low byte.
fn cia(amiga: &AmigaOcs, register: u32) -> u8 {
    amiga.read_word(register) as u8
}

#[test]
fn port0_reads_the_same_as_port1_through_its_own_registers() {
    for name in ["up", "down", "left", "right", "fire", "button2", "button3"] {
        let mut port0 = machine();
        let mut port1 = machine();
        let idle = port0.read_word(JOY1DAT);
        assert!(port0.set_joystick_control(0, name, true));
        assert!(port1.set_joystick_control(1, name, true));

        assert_eq!(port0.read_word(JOY0DAT), port1.read_word(JOY1DAT), "{name}");
        assert_eq!(port0.read_word(JOY1DAT), idle, "{name} stays in port 0");
        // Port 0's fire line is one bit below port 1's, and its pot pins are
        // four bits below.
        assert_eq!(
            cia(&port0, CIA_A_PRA) & 0x40,
            (cia(&port1, CIA_A_PRA) & 0x80) >> 1,
            "{name}"
        );
        assert_eq!(cia(&port0, CIA_A_PRA) & 0x80, 0x80, "{name}");
        assert_eq!(
            port0.read_word(POTGOR) & 0x0500,
            (port1.read_word(POTGOR) & 0x5000) >> 4,
            "{name}"
        );
        assert_eq!(port0.read_word(POTGOR) & 0x5000, 0x5000, "{name}");
    }
}

#[test]
fn the_parallel_port_adapter_reaches_both_cias() {
    let mut amiga = machine();
    assert!(!amiga.set_joystick_control(2, "up", true), "no adapter yet");
    assert_eq!(cia(&amiga, CIA_A_PRB), 0xFF);

    amiga.set_parallel_joysticks(true);
    assert!(amiga.set_joystick_control(2, "right", true));
    assert!(amiga.set_joystick_control(3, "up", true));
    assert_eq!(cia(&amiga, CIA_A_PRB), 0xE7);
    assert_eq!(cia(&amiga, CIA_B_PRA), 0xFF);

    assert!(amiga.set_joystick_control(2, "fire", true));
    assert_eq!(cia(&amiga, CIA_B_PRA), 0xFB, "joystick 3 fires on SEL");
    assert!(amiga.set_joystick_control(2, "fire", false));
    assert!(amiga.set_joystick_control(3, "fire", true));
    assert_eq!(cia(&amiga, CIA_B_PRA), 0xFE, "joystick 4 fires on BUSY");

    amiga.set_parallel_joysticks(false);
    assert_eq!(cia(&amiga, CIA_A_PRB), 0xFF);
    assert_eq!(cia(&amiga, CIA_B_PRA), 0xFF);
}
