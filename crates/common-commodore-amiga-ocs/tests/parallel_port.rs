//! The parallel port as a program sees it, on a PAL A500.
//!
//! The *Amiga Hardware Reference Manual* (third edition, appendix E, "Parallel
//! Connector Interface Timing") gives the handshake in both directions. The
//! device here is a script: it watches the connector's outputs after every
//! system clock, and drives its inputs.

#[path = "support/parallel_guest.rs"]
mod parallel_guest;
#[allow(dead_code)]
mod support;

use common_commodore_amiga::ParallelPort;
use parallel_guest::{FLAGS_AT, RECEIVED_AT, SENT, rom};
use support::AmigaOcs;

/// System clocks in a microsecond, on a PAL machine.
const CLOCKS_PER_US: f64 = 7.093_79;
const CIA_A_ICR_FLAG: u8 = 0x10;
const INTREQ_PORTS: u16 = 0x0008;

/// Run until `DRDY*` is low. Returns the clocks it took.
fn wait_for_data_ready(amiga: &mut AmigaOcs) -> u64 {
    for clocks in 0..100_000 {
        if amiga.parallel_port().data_ready() {
            return clocks;
        }
        amiga.tick();
    }
    panic!("DRDY* never fell");
}

/// Run until `DRDY*` is high again. Returns the clocks it took.
fn wait_for_data_ready_to_end(amiga: &mut AmigaOcs) -> u64 {
    let mut clocks = 0;
    while amiga.parallel_port().data_ready() {
        amiga.tick();
        clocks += 1;
    }
    clocks
}

fn received(amiga: &AmigaOcs, count: u32) -> Vec<u8> {
    (0..count)
        .map(|index| {
            let word = amiga.read_word((RECEIVED_AT + index) & !1);
            word.to_be_bytes()[(index & 1) as usize]
        })
        .collect()
}

#[test]
fn bytes_cross_both_ways_with_a_handshake_for_each() {
    let mut amiga = AmigaOcs::new(rom());
    for (index, &byte) in SENT.iter().enumerate() {
        wait_for_data_ready(&mut amiga);
        assert_eq!(amiga.cia_a().port_b_output(), byte, "byte {index}");
        let width = wait_for_data_ready_to_end(&mut amiga) as f64 / CLOCKS_PER_US;
        assert!((1.3..1.5).contains(&width), "DRDY* is low for {width} µs");
        // Nothing more comes until the device acknowledges.
        for _ in 0..2_000 {
            amiga.tick();
            assert!(!amiga.parallel_port().data_ready(), "byte {index}");
        }
        assert_eq!(amiga.intreq() & INTREQ_PORTS, 0, "no interrupt yet");
        amiga.cia_a_mut().flag_falling_edge();
        amiga.tick();
        assert_ne!(amiga.intreq() & INTREQ_PORTS, 0, "ACK* interrupts");
    }
    while amiga.cia_a().ddr_b() != 0 {
        amiga.tick();
    }

    let incoming = b"\x00\xFFin";
    for &byte in incoming {
        amiga.cia_a_mut().set_external_b(byte);
        amiga.cia_a_mut().flag_falling_edge();
        // The program's read of the byte pulses DRDY* to say it has it.
        wait_for_data_ready(&mut amiga);
        wait_for_data_ready_to_end(&mut amiga);
    }
    assert_eq!(received(&amiga, incoming.len() as u32), incoming);
    assert_eq!(
        (amiga.read_word(FLAGS_AT) >> 8) as u8 & 0x1F,
        CIA_A_ICR_FLAG,
        "every interrupt came from FLAG*"
    );
}

#[test]
fn the_data_is_set_up_as_long_as_the_manual_says() {
    let mut amiga = AmigaOcs::new(rom());
    // Port B's output is $FF until the program writes the first byte, 0.
    while amiga.cia_a().port_b_output() != SENT[0] {
        amiga.tick();
    }
    let setup = wait_for_data_ready(&mut amiga) as f64 / CLOCKS_PER_US;
    assert!((4.3..5.3).contains(&setup), "{setup} µs");
}

#[test]
fn with_nothing_plugged_in_the_first_byte_is_never_acknowledged() {
    let mut amiga = AmigaOcs::new(rom());
    wait_for_data_ready(&mut amiga);
    wait_for_data_ready_to_end(&mut amiga);
    for _ in 0..200_000 {
        amiga.tick();
        assert!(!amiga.parallel_port().data_ready());
    }
    // BUSY, POUT and SEL, on CIA-B port A, all read high.
    assert_eq!(amiga.read_word(0x00BF_D000) as u8 & 0x07, 0x07);
    assert_eq!(amiga.intreq() & INTREQ_PORTS, 0);
}

#[test]
fn a_printer_shows_busy_from_the_strobe_to_the_acknowledge() {
    let status = |amiga: &AmigaOcs| amiga.read_word(0x00BF_D000) as u8 & 0x07;
    let mut amiga = AmigaOcs::new(rom());
    amiga.change_parallel_port(ParallelPort::connect_printer);
    assert_eq!(status(&amiga), 0x04, "selected, with paper, not busy");
    wait_for_data_ready(&mut amiga);
    assert_eq!(status(&amiga), 0x05, "busy");
    let mut clocks = 0;
    while status(&amiga) == 0x05 {
        assert_eq!(amiga.intreq() & INTREQ_PORTS, 0, "not acknowledged yet");
        amiga.tick();
        clocks += 1;
    }
    assert_eq!(status(&amiga), 0x04);
    assert_ne!(amiga.intreq() & INTREQ_PORTS, 0, "both at once");
    // The MPS 1230 takes 5,000 bytes a second.
    let microseconds = f64::from(clocks) / CLOCKS_PER_US;
    assert!((199.0..202.0).contains(&microseconds), "{microseconds} µs");
}
