//! CPU loops that read a custom register must share the chip bus with DMA.
//!
//! The loop is the Amiga Fingerprint probe's `measure` routine: count
//! passes over a number of frames, polling INTREQR for VERTB on every
//! pass. Each mode runs on a freshly built machine from a synthetic ROM,
//! so no Kickstart is needed.
//!
//! Hardware rules under test:
//!
//! - Custom-register cycles are chip-bus cycles. Agnus asserts DBR* for
//!   a DMA cycle, which stops the processor's register access as well as
//!   its RAM access (Commodore *A500/A2000 Technical Reference Manual*,
//!   1987, Agnus pin and multiplexer description: "During a device DMA
//!   cycle, the multiplexer prevents the processor from doing a register
//!   access by asserting the DBR* line").
//! - Slow ("ranger") RAM at `$C00000` is arbitrated by the same gate as
//!   chip RAM, so the custom chips block the processor there too
//!   (*Amiga Hardware Reference Manual*, 3rd edition, chapter 1: "Since
//!   slow memory is arbitrated by the same gate that controls Chip memory,
//!   the custom chips can block processor access to slow memory"). The
//!   A2000 board PAL equations in the same Technical Reference Manual gate
//!   `/RGAE` for `$C00000-$D7FFFF` and `$DC0000-$DFFFFF` on DBR exactly as
//!   `/RE` is gated for chip RAM.

use runtime_commodore_amiga::{AmigaA1200PalRuntime, AmigaLiveAccess, AmigaRuntimeKind, Model};

const COPLIST: u32 = 0x0000_1000;
const RESULT: u32 = 0x0000_0F00;
const DONE: u32 = 0x0000_0F04;
const DONE_MAGIC: u32 = 0x600D_F00D;
const PLANES: u32 = 0x0002_0000;
const ROWS: u32 = 200;
const CHIP_CODE: u32 = 0x0001_0000;
const SLOW_CODE: u32 = 0x00C1_0000;

/// One display mode from the probe's `configs` table:
/// DMACON, BPLCON0, DDFSTRT, DDFSTOP and bytes per row.
#[derive(Clone, Copy, Debug)]
struct Mode {
    name: &'static str,
    dmacon: u16,
    bplcon0: u16,
    ddfstrt: u16,
    ddfstop: u16,
    row_bytes: u32,
}

const fn mode(
    name: &'static str,
    dmacon: u16,
    bplcon0: u16,
    ddfstrt: u16,
    ddfstop: u16,
    row_bytes: u32,
) -> Mode {
    Mode {
        name,
        dmacon,
        bplcon0,
        ddfstrt,
        ddfstop,
        row_bytes,
    }
}

const MODES: [Mode; 12] = [
    mode("all DMA off", 0x0000, 0x0200, 0x0038, 0x00D0, 40),
    mode("lowres 0", 0x8380, 0x0200, 0x0038, 0x00D0, 40),
    mode("lowres 1", 0x8380, 0x1200, 0x0038, 0x00D0, 40),
    mode("lowres 2", 0x8380, 0x2200, 0x0038, 0x00D0, 40),
    mode("lowres 3", 0x8380, 0x3200, 0x0038, 0x00D0, 40),
    mode("lowres 4", 0x8380, 0x4200, 0x0038, 0x00D0, 40),
    mode("lowres 5", 0x8380, 0x5200, 0x0038, 0x00D0, 40),
    mode("lowres 6", 0x8380, 0x6200, 0x0038, 0x00D0, 40),
    mode("hires 1", 0x8380, 0x9200, 0x003C, 0x00D4, 80),
    mode("hires 2", 0x8380, 0xA200, 0x003C, 0x00D4, 80),
    mode("hires 3", 0x8380, 0xB200, 0x003C, 0x00D4, 80),
    mode("hires 4", 0x8380, 0xC200, 0x003C, 0x00D4, 80),
];

const DMA_OFF: usize = 0;
const LOWRES_4: usize = 5;
const LOWRES_6: usize = 7;
const HIRES_4: usize = 11;

/// The probe's `measure` routine. A5 = custom base, D2 = frames; returns
/// the pass count in D0.
const MEASURE: [u16; 19] = [
    0x7000, // moveq #0,d0
    0x3B7C, 0x0020, 0x009C, // move.w #$0020,INTREQ(a5)
    0x082D, 0x0005, 0x001F, // .sync: btst #5,$1f(a5)
    0x67F8, // beq.s .sync
    0x3B7C, 0x0020, 0x009C, // .frame: move.w #$0020,INTREQ(a5)
    0x5280, // .loop: addq.l #1,d0
    0x082D, 0x0005, 0x001F, // btst #5,$1f(a5)
    0x67F6, // beq.s .loop
    0x5342, // subq.w #1,d2
    0x66EC, // bne.s .frame
    0x4E75, // rts
];

/// The probe's Copper template with the mode patched in: 200-line window,
/// every plane pointer, BPLCON0 last.
fn copper_list(mode: Mode) -> Vec<u16> {
    let mut list = vec![
        0x008E,
        0x2C81,
        0x0090,
        0xF4C1, // DIWSTRT, DIWSTOP
        0x0092,
        mode.ddfstrt,
        0x0094,
        mode.ddfstop, // DDFSTRT, DDFSTOP
        0x0108,
        0x0000,
        0x010A,
        0x0000, // modulos
        0x0102,
        0x0000,
        0x0104,
        0x0000, // BPLCON1, BPLCON2
        0x01FC,
        0x0000,
        0x0106,
        0x0000, // FMODE, BPLCON3
    ];
    let plane_bytes = mode.row_bytes * ROWS;
    for plane in 0..6u16 {
        let pointer = PLANES + u32::from(plane) * plane_bytes;
        list.extend([
            0x00E0 + plane * 4,
            (pointer >> 16) as u16,
            0x00E2 + plane * 4,
            pointer as u16,
        ]);
    }
    list.extend([0x0100, mode.bplcon0, 0xFFFF, 0xFFFE]);
    list
}

fn words(code: &mut Vec<u8>, words: &[u16]) {
    for word in words {
        code.extend(word.to_be_bytes());
    }
}

fn long(code: &mut Vec<u8>, value: u32) {
    code.extend(value.to_be_bytes());
}

/// Build a ROM that quiets the machine, copies `MEASURE` to `target`,
/// installs the mode's Copper list, settles for one frame, counts eight
/// frames and stores the count at `RESULT`.
fn probe_rom(rom_bytes: usize, mode: Mode, target: u32, enable_icache: bool) -> Vec<u8> {
    const ENTRY: usize = 8;
    let mut rom = vec![0u8; rom_bytes];
    rom[0..4].copy_from_slice(&0x0000_8000u32.to_be_bytes());
    rom[4..8].copy_from_slice(&(0x00F8_0000 + ENTRY as u32).to_be_bytes());

    let copper = copper_list(mode);
    let mut code = Vec::new();
    // Drop OVL: CIA-A DDRA = 3, PRA = 2.
    words(&mut code, &[0x13FC, 0x0003]);
    long(&mut code, 0x00BF_E201);
    words(&mut code, &[0x13FC, 0x0002]);
    long(&mut code, 0x00BF_E001);
    // lea $DFF000,a5
    words(&mut code, &[0x4BF9]);
    long(&mut code, 0x00DF_F000);
    // INTENA, DMACON and INTREQ all clear.
    words(&mut code, &[0x3B7C, 0x7FFF, 0x009A]);
    words(&mut code, &[0x3B7C, 0x7FFF, 0x0096]);
    words(&mut code, &[0x3B7C, 0x7FFF, 0x009C]);
    // Store MEASURE and the Copper list with immediate word moves.
    for (index, word) in MEASURE.iter().enumerate() {
        words(&mut code, &[0x33FC, *word]);
        long(&mut code, target + 2 * index as u32);
    }
    for (index, word) in copper.iter().enumerate() {
        words(&mut code, &[0x33FC, *word]);
        long(&mut code, COPLIST + 2 * index as u32);
    }
    if enable_icache {
        // moveq #9,d0; movec d0,cacr — clear and enable the
        // instruction cache, as Kickstart 2.0+ leaves it on.
        words(&mut code, &[0x7009, 0x4E7B, 0x0002]);
    }
    // move.l #COPLIST,COP1LC(a5); move.w d0,COPJMP1(a5)
    words(&mut code, &[0x2B7C]);
    long(&mut code, COPLIST);
    words(&mut code, &[0x0080, 0x3B40, 0x0088]);
    // move.w #dmacon,DMACON(a5)
    words(&mut code, &[0x3B7C, mode.dmacon, 0x0096]);
    // moveq #1,d2; jsr target; moveq #8,d2; jsr target
    words(&mut code, &[0x7401, 0x4EB9]);
    long(&mut code, target);
    words(&mut code, &[0x7408, 0x4EB9]);
    long(&mut code, target);
    // move.l d0,RESULT; move.l #DONE_MAGIC,DONE; bra.s *
    words(&mut code, &[0x23C0]);
    long(&mut code, RESULT);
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

/// Run the probe for one mode on a fresh machine and return its count.
fn count(model: Model, rom_bytes: usize, mode: Mode, target: u32, enable_icache: bool) -> u32 {
    let rom = probe_rom(rom_bytes, mode, target, enable_icache);
    let mut machine = AmigaRuntimeKind::new(model, rom).expect("probe machine");
    // Eleven PAL or NTSC frames at two system ticks per CCK cover the
    // settling frame, the counted frames and the first VERTB wait.
    let budget = 12 * 313 * 227 * 2;
    for _ in 0..budget {
        machine.tick();
        if machine.tick_count().is_multiple_of(4096) && read_long(&machine, DONE) == DONE_MAGIC {
            return read_long(&machine, RESULT);
        }
    }
    panic!("{model:?} {}: probe did not finish", mode.name);
}

/// Amiga Fingerprint passes in eight frames for each mode in [`MODES`].
/// FS-UAE 3.2.35 cycle-exact and vAmiga 4.4.0, stock 512K A500 with
/// Kickstart 1.3 (issue #2460). These are emulator comparisons. We have
/// no corresponding measurements from a stock board.
const FS_UAE_A500_PAL: [u32; 12] = [
    33380, 33376, 32576, 32521, 32521, 32442, 29108, 27244, 32521, 32443, 27356, 18441,
];
const FS_UAE_A500_NTSC: [u32; 12] = [
    28047, 28043, 27242, 27189, 27189, 27111, 23777, 21913, 27242, 27189, 22043, 13108,
];

/// The references start each run at a different beam position, after
/// Kickstart, so a count may land one pass either side.
const REFERENCE_PASS_TOLERANCE: u32 = 1;

/// Check the whole display-mode matrix, including DMA off. Even with
/// four or fewer lowres planes, some 68000 instructions miss a memory
/// slot (Commodore, *Amiga Hardware Reference Manual*, 1989, chapter 6).
fn a500_counts_match_references(model: Model, references: [u32; 12]) {
    let counts: Vec<u32> = MODES
        .iter()
        .map(|mode| count(model, 512 * 1024, *mode, CHIP_CODE, false))
        .collect();
    eprintln!("{model:?}: {counts:?}");
    for ((mode, count), reference) in MODES.iter().zip(&counts).zip(references) {
        assert!(
            count.abs_diff(reference) <= REFERENCE_PASS_TOLERANCE,
            "{model:?} {}: {count} passes against FS-UAE and vAmiga's {reference}",
            mode.name
        );
    }
}

#[test]
fn a500_pal_display_dma_costs_match_fs_uae_and_vamiga() {
    a500_counts_match_references(Model::A500OcsPal, FS_UAE_A500_PAL);
}

#[test]
fn a500_ntsc_display_dma_costs_match_fs_uae_and_vamiga() {
    a500_counts_match_references(Model::A500OcsNtsc, FS_UAE_A500_NTSC);
}

#[test]
fn a500_slow_ram_code_contends_with_dma_like_chip_ram_code() {
    let mut rows = Vec::new();
    for mode in MODES {
        let slow = count(Model::A500OcsPalA501, 256 * 1024, mode, SLOW_CODE, false);
        let chip = count(Model::A500OcsPalA501, 256 * 1024, mode, CHIP_CODE, false);
        rows.push((mode.name, slow, chip));
    }
    eprintln!("{rows:#?}");
    for (name, slow, chip) in &rows {
        assert_eq!(
            slow, chip,
            "{name}: slow-RAM and chip-RAM code share one bus"
        );
    }
    let (_, dma_off, _) = rows[DMA_OFF];
    let (_, hires_4, _) = rows[HIRES_4];
    assert!(
        u64::from(hires_4) * 4 < u64::from(dma_off) * 3,
        "four hires planes take most chip-bus slots: {hires_4} against {dma_off} with DMA off"
    );
}

fn a1200_count_drops_with_dma(model: Model) {
    let counts: Vec<u32> = MODES
        .iter()
        .map(|mode| count(model, 512 * 1024, *mode, CHIP_CODE, true))
        .collect();
    eprintln!("{model:?}: {counts:?}");
    assert!(
        counts[LOWRES_6] < counts[DMA_OFF],
        "six lowres planes take free cells from INTREQR reads: {counts:?}"
    );
    assert!(
        u64::from(counts[HIRES_4]) * 4 < u64::from(counts[DMA_OFF]) * 3,
        "four hires planes take most chip-bus slots: {counts:?}"
    );
}

#[test]
fn a1200_cached_loop_register_reads_wait_for_dma() {
    a1200_count_drops_with_dma(Model::A1200AgaPal);
}

#[test]
fn a1200_ntsc_cached_loop_register_reads_wait_for_dma() {
    a1200_count_drops_with_dma(Model::A1200AgaNtsc);
}

/// Chip-bus cycles an A1200 program made between two writes of a marker.
struct BusRun {
    /// CCKs from one marker to the other.
    ccks: u64,
    /// CPU chip-bus cycles in that time.
    cycles: u64,
    /// The fewest CCKs from one of them to the next.
    smallest_gap: u64,
    /// The same, for pairs with the end of a line between them.
    smallest_gap_across_lines: u64,
}

impl BusRun {
    /// Megabytes a second on a PAL machine, if every cycle moves a long word.
    fn megabytes_per_second(&self) -> f64 {
        const PAL_CCK_MHZ: f64 = 3.546_895;
        4.0 * PAL_CCK_MHZ * self.cycles as f64 / self.ccks as f64
    }
}

/// Run `body` 4,000 times from the instruction cache on a fresh A1200, with A0
/// and A1 pointing at chip RAM and one display mode on, and watch the CPU's
/// chip-bus cycles.
fn a1200_bus_run(mode: Mode, body: &[u16]) -> BusRun {
    const MARKER: u32 = 0x0F00;
    let mut code = Vec::new();
    // Drop OVL, then clear INTENA and DMACON.
    words(&mut code, &[0x13FC, 0x0003, 0x00BF, 0xE201]);
    words(&mut code, &[0x13FC, 0x0002, 0x00BF, 0xE001]);
    words(&mut code, &[0x4BF9, 0x00DF, 0xF000]);
    words(&mut code, &[0x3B7C, 0x7FFF, 0x009A, 0x3B7C, 0x7FFF, 0x0096]);
    for (index, word) in copper_list(mode).iter().enumerate() {
        words(&mut code, &[0x33FC, *word]);
        long(&mut code, COPLIST + 2 * index as u32);
    }
    words(&mut code, &[0x2B7C]);
    long(&mut code, COPLIST);
    words(&mut code, &[0x0080, 0x3B40, 0x0088]);
    words(&mut code, &[0x3B7C, mode.dmacon, 0x0096]);
    // moveq #9,d0; movec d0,cacr: clear and enable the instruction cache.
    words(&mut code, &[0x7009, 0x4E7B, 0x0002]);
    // lea $10000,a0; lea $11000,a1
    words(&mut code, &[0x41F9, 0x0001, 0x0000, 0x43F9, 0x0001, 0x1000]);
    // move.w #3999,d7; move.w #1,MARKER
    words(&mut code, &[0x3E3C, 3999, 0x31FC, 1, MARKER as u16]);
    words(&mut code, body);
    // dbf d7,body; move.w #2,MARKER; bra.s *
    words(&mut code, &[0x51CF, (-(2 * body.len() as i16 + 2)) as u16]);
    words(&mut code, &[0x31FC, 2, MARKER as u16, 0x60FE]);

    let mut rom = vec![0u8; 512 * 1024];
    rom[0..4].copy_from_slice(&0x0000_8000u32.to_be_bytes());
    rom[4..8].copy_from_slice(&0x00F8_0008u32.to_be_bytes());
    rom[8..8 + code.len()].copy_from_slice(&code);
    let mut runtime = AmigaA1200PalRuntime::new(Model::A1200AgaPal, rom).expect("A1200");

    let mut started = None;
    let mut run = BusRun {
        ccks: 0,
        cycles: 0,
        smallest_gap: u64::MAX,
        smallest_gap_across_lines: u64::MAX,
    };
    let mut last = None;
    let mut last_hpos = 0;
    for _ in 0..4_000_000u32 {
        let machine = runtime.machine_mut();
        machine.tick();
        let now = machine.tick_count() / 2;
        let cycle = machine.last_cpu_chip_bus_cck();
        let marker = machine.read_word(MARKER);
        let hpos = machine.agnus().hpos;
        if let Some(start) = started {
            if marker == 2 {
                run.ccks = now - start;
                return run;
            }
            if let (Some(this), Some(previous)) = (cycle, last)
                && this != previous
            {
                run.cycles += 1;
                let gap = this - previous;
                run.smallest_gap = run.smallest_gap.min(gap);
                if hpos < last_hpos {
                    run.smallest_gap_across_lines = run.smallest_gap_across_lines.min(gap);
                }
            }
        } else if marker == 1 {
            started = Some(now);
        }
        if cycle != last {
            last = cycle;
            last_hpos = hpos;
        }
    }
    panic!("{}: the loop did not finish", mode.name);
}

/// Eight MOVEM.L D0-D6,(A0): seven long writes with almost nothing between.
const MOVEM_WRITE: [u16; 16] = [
    0x48D0, 0x007F, 0x48D0, 0x007F, 0x48D0, 0x007F, 0x48D0, 0x007F, 0x48D0, 0x007F, 0x48D0, 0x007F,
    0x48D0, 0x007F, 0x48D0, 0x007F,
];
/// Eight MOVE.L (A0),(A1): a read, then a write, and so on.
const COPY: [u16; 8] = [0x2290; 8];

/// Commodore's *1993 International Amiga Developers Conference Notes* (p. 200)
/// say that with AAA, unlike "past systems", the CPU is "not limited to one out
/// of every two slots". One long word in two PAL CCKs is 7.09 MB/s.
const ONE_SLOT_IN_TWO: f64 = 7.09;

fn assert_slots(run: &BusRun, label: &str, megabytes: std::ops::Range<f64>) {
    let rate = run.megabytes_per_second();
    eprintln!("{label}: {rate:.2} MB/s, smallest gap {}", run.smallest_gap);
    assert_eq!(run.smallest_gap, 2, "{label}: CCKs between CPU cycles");
    assert_eq!(
        run.smallest_gap_across_lines, 2,
        "{label}: CCKs between CPU cycles on either side of a line's end"
    );
    assert!(megabytes.contains(&rate), "{label}: {rate:.2} MB/s");
}

#[test]
fn a1200_cpu_uses_at_most_one_chip_bus_slot_in_two() {
    let limit = ONE_SLOT_IN_TWO + 0.01;
    for (name, body) in [("writes", &MOVEM_WRITE[..]), ("copy", &COPY[..])] {
        // Nothing else but refresh wants the bus, so the CPU gets its full
        // share. Four lowres planes leave half the slots free, which is enough.
        for mode in [MODES[DMA_OFF], MODES[LOWRES_4]] {
            let run = a1200_bus_run(mode, body);
            assert_slots(&run, &format!("{}, {name}", mode.name), 6.6..limit);
        }
        // Here the CPU waits for DMA as well, and takes the next free slot
        // once its own gap has passed.
        for (mode, range) in [(MODES[LOWRES_6], 4.5..6.0), (MODES[HIRES_4], 2.5..4.0)] {
            let run = a1200_bus_run(mode, body);
            assert_slots(&run, &format!("{}, {name}", mode.name), range);
        }
    }
}
