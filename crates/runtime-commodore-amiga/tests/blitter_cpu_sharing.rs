//! With BLTPRI clear, a blitter that wants every cycle must still share the
//! chip bus with a CPU that keeps asking for it.
//!
//! The guest is the Amiga Fingerprint probe's `blitrun` routine, running
//! from chip RAM: start a 64-by-65-word blit at the start of line 40, then
//! poll DMACONR's BBUSY until it is done, timing the blit from the beam.
//! Each blit runs on a freshly built A500 from a synthetic ROM, so no
//! Kickstart is needed.
//!
//! Hardware rules under test:
//!
//! - "If DMAF_BLITHOG is a 0, the DMA manager will monitor the 68000 cycle
//!   requests. If the 68000 is unsatisfied for three consecutive memory
//!   cycles, the blitter will release the bus for one cycle" (*Amiga
//!   Hardware Reference Manual*, 3rd edition, chapter 6). A blit that uses
//!   every cycle therefore keeps at least three of every four, and takes at
//!   most 4/3 of its BLTPRI time.
//! - BLTPRI "disables /BLS pin, preventing micro from stealing any bus
//!   cycles while blitter DMA is running" (appendix A), so BLTPRI never
//!   makes a blit slower.
//! - The CPU waits for at most three refused cycles before it gets one, so
//!   its polling loop keeps moving while the blit runs. A request that
//!   arrives mid-cycle also waits out the rest of that cycle.

use runtime_commodore_amiga::{AmigaLiveAccess, AmigaRuntimeKind, Model};

const RUN: u32 = 0x0001_0000;
const RESULT: u32 = 0x0000_0F00;
const DONE: u32 = 0x0000_0EFC;
const DONE_MAGIC: u32 = 0x600D_F00D;
const PLANES: u32 = 0x0002_0000;
const BLTSIZE: u16 = 0x1040; // 65 rows of 64 words

/// The probe's `blitrun`: A5 = custom base, D0 = BLTSIZE. Stores the beam
/// (VPOSR:VHPOSR) at the start and the end and the number of DMACONR polls
/// at `RESULT`.
const BLITRUN: [u16; 32] = [
    0x7600, // moveq #0,d3
    0x3B7C, 0x0020, 0x009C, // move.w #$0020,INTREQ(a5)
    0x082D, 0x0005, 0x001F, // .sync: btst #5,$1f(a5)
    0x67F8, // beq.s .sync
    0x0C2D, 0x0028, 0x0006, // .line: cmp.b #$28,VHPOSR(a5)
    0x66F8, // bne.s .line
    0x222D, 0x0004, // move.l VPOSR(a5),d1
    0x3B40, 0x0058, // move.w d0,BLTSIZE(a5)
    0x4A6D, 0x0002, // tst.w DMACONR(a5)
    0x5283, // .wait: addq.l #1,d3
    0x082D, 0x0006, 0x0002, // btst #6,DMACONR(a5)
    0x66F6, // bne.s .wait
    0x242D, 0x0004, // move.l VPOSR(a5),d2
    0x45F9, 0x0000, 0x0F00, // lea RESULT,a2
    0x24C1, // move.l d1,(a2)+
    0x24C2, // move.l d2,(a2)+
    0x24C3, // move.l d3,(a2)+
    0x4E75, // rts
];

/// One pass of the `.wait` loop without contention, in CCKs: `addq.l #,Dn`
/// 8(1/0), static `btst` 8(2/0) plus `(d16,An)` 8(2/0), and a taken `bne.s`
/// 10(2/0) clocks (*MC68000 User's Manual*, 9th edition, tables 8-5, 8-8,
/// 8-1 and 8-9), at two 68000 clocks per CCK.
const UNCONTENDED_PASS_CCKS: u64 = 17;
/// Bus cycles in one pass: one, four and two.
const PASS_BUS_CYCLES: u64 = 7;
/// The longest wait for one bus cycle, in CCKs: the rest of the cycle it
/// asked in, then three refused ones before the blitter releases one.
const MAX_WAIT_PER_BUS_CYCLE: u64 = 1 + 3;
/// Fixed refresh cells per PAL line, which neither CPU nor blitter can use.
const REFRESH_CCKS_PER_LINE: u64 = 4;
const PAL_CCKS_PER_LINE: u64 = 227;

fn words(code: &mut Vec<u8>, words: &[u16]) {
    for word in words {
        code.extend(word.to_be_bytes());
    }
}

fn long(code: &mut Vec<u8>, value: u32) {
    code.extend(value.to_be_bytes());
}

fn custom_word(code: &mut Vec<u8>, register: u16, value: u16) {
    words(code, &[0x3B7C, value, register]); // move.w #value,register(a5)
}

fn custom_long(code: &mut Vec<u8>, register: u16, value: u32) {
    words(code, &[0x2B7C]); // move.l #value,register(a5)
    long(code, value);
    words(code, &[register]);
}

/// Build a ROM that quiets the machine, copies `BLITRUN` to chip RAM, sets
/// up an ascending blit with every source 8K apart and no modulo, and runs
/// it with DMA enabled for the blitter alone.
fn blit_rom(bltcon0: u16, bltpri: bool) -> Vec<u8> {
    const ENTRY: usize = 8;
    let mut rom = vec![0u8; 256 * 1024];
    rom[0..4].copy_from_slice(&0x0000_8000u32.to_be_bytes());
    rom[4..8].copy_from_slice(&(0x00F8_0000 + ENTRY as u32).to_be_bytes());

    let mut code = Vec::new();
    // Drop OVL: CIA-A DDRA = 3, PRA = 2.
    words(&mut code, &[0x13FC, 0x0003]);
    long(&mut code, 0x00BF_E201);
    words(&mut code, &[0x13FC, 0x0002]);
    long(&mut code, 0x00BF_E001);
    // lea $DFF000,a5
    words(&mut code, &[0x4BF9]);
    long(&mut code, 0x00DF_F000);
    custom_word(&mut code, 0x009A, 0x7FFF); // INTENA
    custom_word(&mut code, 0x0096, 0x7FFF); // DMACON
    custom_word(&mut code, 0x009C, 0x7FFF); // INTREQ
    for (index, word) in BLITRUN.iter().enumerate() {
        words(&mut code, &[0x33FC, *word]);
        long(&mut code, RUN + 2 * index as u32);
    }
    // DMAEN | BLTEN, and BLTPRI if asked.
    custom_word(&mut code, 0x0096, if bltpri { 0x8640 } else { 0x8240 });
    custom_word(&mut code, 0x0044, 0xFFFF); // BLTAFWM
    custom_word(&mut code, 0x0046, 0xFFFF); // BLTALWM
    custom_word(&mut code, 0x0040, bltcon0);
    custom_word(&mut code, 0x0042, 0x0000); // BLTCON1
    custom_long(&mut code, 0x0050, PLANES); // BLTAPT
    custom_long(&mut code, 0x004C, PLANES + 0x2000); // BLTBPT
    custom_long(&mut code, 0x0048, PLANES + 0x4000); // BLTCPT
    custom_long(&mut code, 0x0054, PLANES + 0x8000); // BLTDPT
    for modulo in [0x0060, 0x0062, 0x0064, 0x0066] {
        custom_word(&mut code, modulo, 0);
    }
    // move.w #BLTSIZE,d0; jsr RUN
    words(&mut code, &[0x303C, BLTSIZE, 0x4EB9]);
    long(&mut code, RUN);
    // move.l #DONE_MAGIC,DONE; bra.s *
    words(&mut code, &[0x23FC]);
    long(&mut code, DONE_MAGIC);
    long(&mut code, DONE);
    words(&mut code, &[0x60FE]);

    rom[ENTRY..ENTRY + code.len()].copy_from_slice(&code);
    rom
}

fn read_long(machine: &AmigaRuntimeKind, address: u32) -> u32 {
    (u32::from(machine.read_word(address)) << 16) | u32::from(machine.read_word(address + 2))
}

/// A timed blit: colour clocks from BLTSIZE to the end of the BBUSY wait,
/// and the DMACONR polls made meanwhile.
#[derive(Clone, Copy, Debug)]
struct Timed {
    ccks: u64,
    polls: u64,
}

fn time_blit(bltcon0: u16, bltpri: bool) -> Timed {
    let mut machine =
        AmigaRuntimeKind::new(Model::A500OcsPal, blit_rom(bltcon0, bltpri)).expect("machine");
    // Three PAL frames at two system ticks per CCK cover the VERTB wait,
    // the wait for line 40 and the blit.
    let budget = 3 * 313 * PAL_CCKS_PER_LINE * 2;
    for _ in 0..budget {
        machine.tick();
        if machine.tick_count().is_multiple_of(1024) && read_long(&machine, DONE) == DONE_MAGIC {
            let start = read_long(&machine, RESULT);
            let end = read_long(&machine, RESULT + 4);
            let line = |beam: u32| u64::from((beam >> 8) & 0x1FF);
            let hpos = |beam: u32| u64::from(beam & 0xFF);
            assert!(line(end) > line(start), "the blit stays in one frame");
            return Timed {
                ccks: (line(end) - line(start)) * PAL_CCKS_PER_LINE + hpos(end) - hpos(start),
                polls: u64::from(read_long(&machine, RESULT + 8)),
            };
        }
    }
    panic!("blit {bltcon0:#06x} did not finish");
}

/// Blits whose every cycle is a bus cycle: A then D, A B D and A B C D.
const BUS_BOUND_BLITS: [(&str, u16); 3] = [
    ("A to D", 0x09F0),
    ("A or B to D", 0x0DFC),
    ("cookie-cut ABC to D", 0x0FCA),
];

#[test]
fn a500_non_nasty_blit_keeps_three_of_every_four_cycles() {
    for (name, bltcon0) in BUS_BOUND_BLITS {
        let nasty = time_blit(bltcon0, true);
        let polite = time_blit(bltcon0, false);
        eprintln!("{name}: BLTPRI on {nasty:?}, off {polite:?}");
        assert!(
            polite.ccks >= nasty.ccks,
            "{name}: BLTPRI cannot slow a blit: {polite:?} against {nasty:?}"
        );
        assert!(
            polite.ccks * 3 <= nasty.ccks * 4,
            "{name}: with BLTPRI off the blitter keeps three of every four \
             cycles, so the blit takes at most 4/3 of {} CCKs; it took {}",
            nasty.ccks,
            polite.ccks
        );
        assert!(
            polite.polls > nasty.polls,
            "{name}: the CPU must get cycles with BLTPRI off: {polite:?} against {nasty:?}"
        );
        // Each bus cycle of a pass waits at most MAX_WAIT_PER_BUS_CYCLE,
        // plus any fixed refresh cells it meets.
        let max_pass_ccks = UNCONTENDED_PASS_CCKS + PASS_BUS_CYCLES * MAX_WAIT_PER_BUS_CYCLE;
        let refresh = polite.ccks * REFRESH_CCKS_PER_LINE / PAL_CCKS_PER_LINE;
        assert!(
            polite.polls * max_pass_ccks + refresh >= polite.ccks,
            "{name}: the CPU gets one cycle in four: {} polls in {} CCKs",
            polite.polls,
            polite.ccks
        );
    }
}
