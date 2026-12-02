//! A non-interlaced field is the long field while LOF is set.
//!
//! The measurement is the Amiga Fingerprint probe's
//! `lines_per_50_frames` (emu198x/emu198x#2440): with interrupts and all
//! DMA off, wait for VERTB in INTREQR, read CIA-B's TOD counter, clear
//! VERTB and wait for 50 more, then read it again. CIA-B's TOD input is
//! horizontal sync, so the difference is the number of lines in 50
//! fields. Each model runs on a freshly built machine from a synthetic
//! ROM, so no Kickstart is needed.
//!
//! Hardware rule under test: the 1985 *Amiga Hardware Reference Manual*
//! gives the fields as 312 and 313 lines for PAL and 262 and 263 for
//! NTSC. Its VPOSR/VPOSW entry names LOF the "long frame" bit with
//! BPLCON0 LACE as its "auto toggle control bit", and Table 7-5 says V8
//! lets "PAL line counts (313)" appear. With LACE clear LOF holds; it is
//! set from reset, so every non-interlaced field is the long field.

use runtime_commodore_amiga::{AmigaLiveAccess, AmigaRuntimeKind, Model};

const RESULT: u32 = 0x0000_0F00;
const DONE: u32 = 0x0000_0F04;
const DONE_MAGIC: u32 = 0x600D_F00D;
const FIELDS: u16 = 50;

/// Wait for VERTB, read CIA-B TOD, wait for `FIELDS` more VERTBs, read it
/// again and leave the 24-bit difference in D4. A5 = custom base, A4 =
/// CIA-B TOD LO.
#[rustfmt::skip]
const COUNT_LINES: [u16; 35] = [
    0x082D, 0x0005, 0x001F, // .sync: btst #5,$1f(a5)
    0x67F8, // beq.s .sync
    0x7600, // moveq #0,d3
    0x162C, 0x0200, // move.b $200(a4),d3 (TOD HI, latches)
    0xE18B, // lsl.l #8,d3
    0x162C, 0x0100, // move.b $100(a4),d3 (TOD MID)
    0xE18B, // lsl.l #8,d3
    0x1614, // move.b (a4),d3 (TOD LO, releases the latch)
    0x7400 | (FIELDS - 1), // moveq #FIELDS-1,d2
    0x3B7C, 0x0020, 0x009C, // .field: move.w #$0020,INTREQ(a5)
    0x082D, 0x0005, 0x001F, // .wait: btst #5,$1f(a5)
    0x67F8, // beq.s .wait
    0x51CA, 0xFFF0, // dbra d2,.field
    0x7800, // moveq #0,d4
    0x182C, 0x0200, // move.b $200(a4),d4
    0xE18C, // lsl.l #8,d4
    0x182C, 0x0100, // move.b $100(a4),d4
    0xE18C, // lsl.l #8,d4
    0x1814, // move.b (a4),d4
    0x9883, // sub.l d3,d4
    0x0284, 0x00FF, 0xFFFF, // andi.l #$00FFFFFF,d4 (24-bit TOD)
    0x23C4, // move.l d4,RESULT
];

fn words(code: &mut Vec<u8>, words: &[u16]) {
    for word in words {
        code.extend(word.to_be_bytes());
    }
}

fn long(code: &mut Vec<u8>, value: u32) {
    code.extend(value.to_be_bytes());
}

/// Build a ROM that quiets the machine, counts CIA-B TOD ticks across
/// `FIELDS` VERTB intervals and stores the count at `RESULT`.
fn probe_rom(rom_bytes: usize) -> Vec<u8> {
    const ENTRY: usize = 8;
    let mut rom = vec![0u8; rom_bytes];
    rom[0..4].copy_from_slice(&0x0000_8000u32.to_be_bytes());
    rom[4..8].copy_from_slice(&(0x00F8_0000 + ENTRY as u32).to_be_bytes());

    let mut code = Vec::new();
    // Drop OVL: CIA-A DDRA = 3, PRA = 2.
    words(&mut code, &[0x13FC, 0x0003]);
    long(&mut code, 0x00BF_E201);
    words(&mut code, &[0x13FC, 0x0002]);
    long(&mut code, 0x00BF_E001);
    // lea $DFF000,a5; lea $BFD800,a4 (CIA-B TOD LO; MID +$100, HI +$200)
    words(&mut code, &[0x4BF9]);
    long(&mut code, 0x00DF_F000);
    words(&mut code, &[0x49F9]);
    long(&mut code, 0x00BF_D800);
    // INTENA, DMACON and INTREQ all clear.
    words(&mut code, &[0x3B7C, 0x7FFF, 0x009A]);
    words(&mut code, &[0x3B7C, 0x7FFF, 0x0096]);
    words(&mut code, &[0x3B7C, 0x7FFF, 0x009C]);
    words(&mut code, &COUNT_LINES);
    long(&mut code, RESULT);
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

/// Run the probe on a fresh machine and return the lines it counted.
fn lines_per_50_fields(model: Model, rom_bytes: usize) -> u32 {
    let mut machine = AmigaRuntimeKind::new(model, probe_rom(rom_bytes)).expect("probe machine");
    // The counted fields plus the first VERTB wait, at no more than 313
    // lines of 228 CCKs and two system ticks per CCK.
    let budget = (u64::from(FIELDS) + 2) * 313 * 228 * 2;
    for _ in 0..budget {
        machine.tick();
        if machine.tick_count().is_multiple_of(4096) && read_long(&machine, DONE) == DONE_MAGIC {
            return read_long(&machine, RESULT);
        }
    }
    panic!("{model:?}: probe did not finish");
}

#[test]
fn non_interlaced_fields_are_long_fields() {
    let cases = [
        (Model::A500OcsPal, 256 * 1024, 313),
        (Model::A500OcsNtsc, 256 * 1024, 263),
        (Model::A600EcsPal, 512 * 1024, 313),
        (Model::A600EcsNtsc, 512 * 1024, 263),
        (Model::A1200AgaPal, 512 * 1024, 313),
        (Model::A1200AgaNtsc, 512 * 1024, 263),
    ];
    let mut failures = Vec::new();
    for (model, rom_bytes, lines_per_field) in cases {
        let lines = lines_per_50_fields(model, rom_bytes);
        eprintln!("{model:?}: {lines} lines in {FIELDS} fields");
        if lines != u32::from(FIELDS) * lines_per_field {
            failures.push(format!(
                "{model:?}: {lines} lines in {FIELDS} fields, expected {lines_per_field} a field"
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
