//! What each access to the 68000's bus costs, timed on the whole board.

use crate::tests::{Asm, RAM, cart, frames_match, ram_word};
use crate::*;

const NOP: u16 = 0x4E71;
/// BRA.S to itself.
const STAY: u16 = 0x60FE;

/// A bus cycle of the 68000's: the 68000 clock its strobe falls on, its
/// address, and the clocks it takes beyond four.
type Cycle = (u64, u32, u64);
/// An access of the Z80's: its address, and the master clocks /MREQ is low.
type Window = (u16, u64);

/// Run for `mclks`, recording the 68000's bus cycles and the Z80's accesses
/// to the 68000's bus.
fn record(md: &mut MegaDriveState, mclks: u64) -> (Vec<Cycle>, Vec<Window>) {
    let (mut cycles, mut windows) = (Vec::new(), Vec::new());
    let mut strobe: Option<(u64, u32)> = None;
    let (mut mreq, mut fell, mut address) = (md.z80.mreq, 0, 0);
    for _ in 0..mclks {
        let now = md.mclk();
        let clock = now / u64::from(MCLKS_PER_68K);
        md.tick();
        if now.is_multiple_of(u64::from(MCLKS_PER_68K)) {
            let cycle = match md.cpu.state {
                State::BusCycle {
                    addr, cycle_count, ..
                } => Some((cycle_count, addr & 0xFF_FFFF)),
                _ => None,
            };
            if let Some((fell, addr)) = strobe
                && !matches!(cycle, Some((2.., _)))
            {
                cycles.push((fell, addr, clock - fell - 2));
                strobe = None;
            }
            if let Some((2, addr)) = cycle {
                strobe.get_or_insert((clock, addr));
            }
        }
        if md.z80.mreq != mreq {
            mreq = md.z80.mreq;
            if mreq {
                (fell, address) = (now, md.z80.addr);
            } else if address >= 0x7F00 {
                windows.push((address, now - fell));
            }
        }
    }
    (cycles, windows)
}

/// A console whose 68000 runs `program` and whose Z80 runs `z80`.
fn console(program: &[u16], z80: &[u8]) -> MegaDriveState {
    let mut md = MegaDriveState::new(
        cart(&Asm(program.to_vec()), None, &[0x1234; 64]),
        Region::Americas,
    );
    md.z80_ram[..z80.len()].copy_from_slice(z80);
    md.z80_reset = z80.is_empty();
    md
}

/// Nothing but ROM cycles: NOPs, and a branch back to the first.
fn nops() -> Vec<u16> {
    let mut program = vec![NOP; 64];
    program.extend([0x6000, (-2i16 * 64 - 2) as u16]); // BRA.W
    program
}

/// "SEGA Mega Drive / Genesis hardware notes" 1.5 (Kabuto, 2018): each read
/// of the window delays the Z80 by two to five of its clocks, and the 68000 by
/// about eleven of its own. What it comes to depends on the programs. For these two the
/// gate-level simulation gives the Z80 two waits for 35% of its reads, three
/// for 47% and four for 18%, 2.83 on average, and the 68000 loses 9.84 clocks.
#[test]
fn a_window_read_costs_both_processors_what_a_console_loses() {
    // loop: LD A,($8400); then XOR A three times, and JR loop.
    let reads = [0x3A, 0x00, 0x84, 0xAF, 0xAF, 0xAF, 0x18, 0xF8];
    // The same with the sound RAM's $1400 in place of the window.
    let none = [0x3A, 0x00, 0x14, 0xAF, 0xAF, 0xAF, 0x18, 0xF8];
    let mclks = 7 * 200_000;
    let (idle, _) = record(&mut console(&nops(), &none), mclks);
    let (shared, windows) = record(&mut console(&nops(), &reads), mclks);

    let n = windows.len() as f64;
    assert!(n > 1000.0, "{n} reads");
    let low: Vec<u64> = windows.iter().map(|w| w.1).collect();
    // /MREQ is low for two clocks of a read that does not wait.
    let waits: Vec<f64> = low.iter().map(|l| *l as f64 / 15.0 - 2.0).collect();
    assert!(
        waits.iter().all(|w| (2.0..=5.0).contains(w)),
        "{:?}",
        low.iter().collect::<std::collections::BTreeSet<_>>()
    );
    let z80_mean = waits.iter().sum::<f64>() / n;
    assert!((2.75..=2.9).contains(&z80_mean), "Z80 waits {z80_mean}");

    let lost = (idle.len() - shared.len()) as f64 * 4.0 / n;
    assert!((9.7..=10.0).contains(&lost), "68000 loses {lost}");
}

/// The Z80 reads the byte the cartridge holds, however long it waits.
#[test]
fn the_z80_reads_and_writes_through_its_window_while_the_68000_runs() {
    // Bank $1FF is $FF8000. The bank register takes nine writes of bit 0.
    let mut z80 = vec![0x3E, 0x01, 0x06, 0x09, 0x32, 0x00, 0x60, 0x10, 0xFB];
    // LD A,$5A; LD ($9000),A; LD A,($9000); LD ($1000),A; JR $
    z80.extend([
        0x3E, 0x5A, 0x32, 0x00, 0x90, 0x3A, 0x00, 0x90, 0x32, 0x00, 0x10, 0x18, 0xFE,
    ]);
    let mut md = console(&nops(), &z80);
    md.run_frame();
    assert_eq!(md.ram()[0x9000], 0x5A, "the Z80's write");
    assert_eq!(md.z80_ram()[0x1000], 0x5A, "the Z80's read");
}

/// The 68000's own cycles are four clocks, and five on the Z80's side of the
/// bus, granted or not.
#[test]
fn the_z80s_side_of_the_bus_takes_the_68000_a_clock_longer() {
    let mut p = Asm::default();
    p.move_w(0x0100, 0xA0_0000); // not granted
    p.move_w(0x0100, 0xA1_1100).move_w(0x0100, 0xA0_0000);
    p.move_w(0x0022, 0xA0_4000).halt();
    let (cycles, _) = record(&mut console(&p.0, &[]), 7 * 120);
    let waits = |range: std::ops::Range<u32>| -> Vec<u64> {
        let found = cycles.iter().filter(|c| range.contains(&c.1));
        found.map(|c| c.2).collect()
    };
    assert_eq!(waits(0xA0_0000..0xA1_0000), [1, 1, 1]);
    assert_eq!(waits(0xA1_1100..0xA1_1102), [0]);
}

/// Two clocks of every 128 go to refresh, taken from one cartridge access.
#[test]
fn a_cartridge_access_carries_each_refresh() {
    let (cycles, _) = record(&mut console(&nops(), &[]), 7 * 128 * 100);
    let waits: Vec<&Cycle> = cycles.iter().filter(|c| c.2 > 0).collect();
    assert!((98..=100).contains(&waits.len()), "{}", waits.len());
    for pair in waits.windows(2) {
        assert!((124..=132).contains(&(pair[1].0 - pair[0].0)), "{pair:?}");
        assert_eq!(pair[1].2, 2);
    }
}

/// With the 68000 running from work RAM, each refresh takes three clocks.
#[test]
fn a_work_ram_access_carries_each_refresh() {
    // Move BRA.S * to RAM and jump to it: nothing but RAM cycles follow.
    let mut p = Asm::default();
    p.move_w(STAY, RAM);
    p.0.push(0x4EF9); // JMP RAM
    p.long(RAM);
    let mut md = console(&p.0, &[]);
    record(&mut md, 7 * 200);
    let (cycles, _) = record(&mut md, 7 * 120 * 100);
    let waits: Vec<&Cycle> = cycles.iter().filter(|c| c.2 > 0).collect();
    assert!((95..=105).contains(&waits.len()), "{}", waits.len());
    for pair in waits.windows(2) {
        // The refresh is due 112 clocks after the last, which itself ended
        // four clocks after the strobe that carried it.
        assert!((116..=126).contains(&(pair[1].0 - pair[0].0)), "{pair:?}");
        assert_eq!(pair[1].2, 3);
    }
}

/// An access to neither the cartridge nor the work RAM has no refresh to
/// wait for, so a loop's wait depends on where it runs.
#[test]
fn the_vdp_ports_wait_for_no_refresh() {
    let mut p = Asm::default();
    for _ in 0..40 {
        p.0.extend([0x3039, 0x00C0, 0x0008]); // MOVE.W $C00008,D0
    }
    p.halt();
    let (cycles, _) = record(&mut console(&p.0, &[]), 7 * 700);
    let hv: Vec<&Cycle> = cycles.iter().filter(|c| c.1 == 0xC0_0008).collect();
    assert_eq!(hv.len(), 40);
    assert!(hv.iter().all(|c| c.2 == 0));
}

/// The VDP's FIFO holds four words, and holds up a fifth write from the Z80
/// until it has room, as it does one from the 68000.
#[test]
fn the_z80s_writes_to_a_full_fifo_wait_their_turn() {
    let mut p = Asm::default();
    p.move_w(0x8154, 0xC0_0004) // display on, mode 5
        .move_w(0x8F02, 0xC0_0004)
        .move_l(0x4000_0000, 0xC0_0004) // VRAM write at 0
        .halt();
    // Wait 58 lines, until the picture is being drawn, then LD HL,$7F00;
    // LD (HL),n 64 times; JR $
    let mut z80 = vec![0x06, 0x00];
    z80.extend([0x10, 0xFE].repeat(4));
    z80.extend([0x21, 0x00, 0x7F]);
    for n in 1..=64 {
        z80.extend([0x36, n]); // LD (HL),n
    }
    z80.extend([0x18, 0xFE]);
    let mut md = console(&p.0, &z80);
    // The first frame after power-on has no picture to slow the VDP's writes,
    // and ends where the picture does.
    md.z80_reset = true;
    md.run_frame();
    md.z80_reset = false;
    let (_, windows) = record(&mut md, 3420 * 100);
    let longest = windows.iter().map(|w| w.1).max();
    assert!(longest > Some(15 * 8), "{longest:?}");
    let expected: Vec<u8> = (1..=64).flat_map(|n| [n, n]).collect();
    assert_eq!(&md.vdp.vram()[..128], expected);
}

/// The Z80 waits for a DMA to end, the DMA loses nothing, and running a frame
/// at a time still matches running every clock.
#[test]
fn the_z80_waits_out_a_dma() {
    let mut p = Asm::default();
    p.move_w(0x8154, 0xC0_0004).move_w(0x8F02, 0xC0_0004);
    let start = p.0.len();
    p.move_w(0x9320, 0xC0_0004) // 32 words
        .move_w(0x9400, 0xC0_0004)
        .move_w(0x9500, 0xC0_0004) // from $400
        .move_w(0x9602, 0xC0_0004)
        .move_w(0x9700, 0xC0_0004)
        .move_l(0x4000_0080, 0xC0_0004) // to VRAM 0
        .inc_w(RAM);
    let back = (start as i32 - p.0.len() as i32 - 1) * 2;
    p.0.extend([0x6000, back as i16 as u16]); // BRA.W
    // loop: LD A,($8400); LD ($1000),A; JR loop
    let z80 = [0x3A, 0x00, 0x84, 0x32, 0x00, 0x10, 0x18, 0xF8];

    let mut md = console(&p.0, &z80);
    let (_, windows) = record(&mut md, 7 * 50_000);
    let longest = windows.iter().map(|w| w.1).max();
    assert!(longest > Some(1000), "{longest:?}");
    assert!(windows.len() > 100, "{} reads", windows.len());
    assert_eq!(md.z80_ram()[0x1000], 0x12);
    assert_eq!(md.vdp.vram()[..64], [0x12, 0x34].repeat(32));

    let mut quick = console(&p.0, &z80);
    let mut every = console(&p.0, &z80);
    frames_match(&mut quick, &mut every);
    assert!(ram_word(&quick, RAM) > 100);
}

/// The Z80 has let go of the bus before a DMA that it starts wants a word, and
/// its next access waits for the DMA to end, though the 68000 is stopped and
/// wants nothing.
#[test]
fn a_dma_the_z80_starts_waits_for_it_to_finish() {
    let mut p = Asm::default();
    p.move_w(0x8154, 0xC0_0004)
        .move_w(0x8F02, 0xC0_0004)
        .move_w(0x9320, 0xC0_0004) // 32 words
        .move_w(0x9400, 0xC0_0004)
        .move_w(0x9500, 0xC0_0004) // from $400
        .move_w(0x9602, 0xC0_0004)
        .move_w(0x9700, 0xC0_0004)
        .move_w(0x4000, 0xC0_0004) // the first half of a write to VRAM 0
        .0
        .extend([0x4E72, 0x2700]); // STOP #$2700
    for delay in 0..8 {
        // Wait; then LD A,$80; LD ($7F04),A, the other half; LD A,($8400);
        // JR $
        let mut z80 = vec![0x06, 0x00, 0x10, 0xFE];
        z80.extend(vec![0x00; delay]);
        z80.extend([0x3E, 0x80, 0x32, 0x04, 0x7F, 0x3A, 0x00, 0x84, 0x18, 0xFE]);

        let mut md = console(&p.0, &z80);
        for _ in 0..3420 * 40 {
            md.tick();
            assert!(md.vdp.dma_read().is_none() || !md.bus.z80_owns());
        }
        assert_eq!(md.vdp.vram()[..64], [0x12, 0x34].repeat(32));

        let (_, windows) = record(&mut console(&p.0, &z80), 3420 * 40);
        assert_eq!(windows.len(), 2, "{windows:?}");
        assert!(windows[1].1 > 500, "{windows:?}");

        let mut quick = console(&p.0, &z80);
        let mut every = console(&p.0, &z80);
        frames_match(&mut quick, &mut every);
    }
}

/// A Z80 put into reset while it waits for the bus lets the 68000 run on.
#[test]
fn a_z80_reset_in_an_access_lets_go_of_the_bus() {
    // loop: LD A,($8400); JR loop
    let z80 = [0x3A, 0x00, 0x84, 0x18, 0xFB];
    for nops in 0..24 {
        let mut p = Asm(vec![NOP; 100 + nops]);
        p.move_w(0x0000, 0xA1_1200);
        let loops = p.0.len() as i32;
        p.inc_w(RAM);
        let back = (loops - p.0.len() as i32 - 1) * 2;
        p.0.extend([0x6000, back as i16 as u16]);
        let mut md = console(&p.0, &z80);
        md.run_frame();
        assert!(md.z80_in_reset());
        assert!(ram_word(&md, RAM) > 3000, "{}", ram_word(&md, RAM));
        assert!(!md.bus.z80_waiting());
    }
}
