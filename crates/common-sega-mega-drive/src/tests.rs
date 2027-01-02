//! Whole-machine tests on hand-assembled 68000 programs.

use super::*;

pub(crate) const RAM: u32 = 0xFF_0000;

/// A 68000 program builder.
#[derive(Default)]
pub(crate) struct Asm(pub(crate) Vec<u16>);

impl Asm {
    pub(crate) fn long(&mut self, value: u32) -> &mut Self {
        self.0.push((value >> 16) as u16);
        self.0.push(value as u16);
        self
    }
    /// MOVE.W #imm,(abs).L
    pub(crate) fn move_w(&mut self, imm: u16, to: u32) -> &mut Self {
        self.0.extend([0x33FC, imm]);
        self.long(to)
    }
    /// MOVE.L #imm,(abs).L
    pub(crate) fn move_l(&mut self, imm: u32, to: u32) -> &mut Self {
        self.0.push(0x23FC);
        self.long(imm).long(to)
    }
    /// MOVE.B #imm,(abs).L
    pub(crate) fn move_b(&mut self, imm: u8, to: u32) -> &mut Self {
        self.0.extend([0x13FC, u16::from(imm)]);
        self.long(to)
    }
    /// MOVE.B (abs).L,(abs).L
    pub(crate) fn copy_b(&mut self, from: u32, to: u32) -> &mut Self {
        self.0.push(0x13F9);
        self.long(from).long(to)
    }
    /// Wait until bit 0 of the byte at `at` is clear: BTST then BNE.S back.
    fn wait_bit0_clear(&mut self, at: u32) -> &mut Self {
        self.0.extend([0x0839, 0x0000]);
        self.long(at);
        self.0.push(0x66F6);
        self
    }
    /// ADDQ.W #1,(abs).L
    pub(crate) fn inc_w(&mut self, at: u32) -> &mut Self {
        self.0.push(0x5279);
        self.long(at)
    }
    /// MOVE.W #imm,SR
    fn set_sr(&mut self, imm: u16) -> &mut Self {
        self.0.extend([0x46FC, imm]);
        self
    }
    fn rte(&mut self) -> &mut Self {
        self.0.push(0x4E73);
        self
    }
    /// BRA.S *
    pub(crate) fn halt(&mut self) -> &mut Self {
        self.0.push(0x60FE);
        self
    }
}

/// A cartridge: reset vectors, the program at $200, an optional V-int
/// handler at $300, and `data` at $400.
pub(crate) fn cart(program: &Asm, vint: Option<&Asm>, data: &[u16]) -> Vec<u8> {
    let mut rom = vec![0u8; 0x800];
    let put_long =
        |rom: &mut Vec<u8>, at: usize, v: u32| rom[at..at + 4].copy_from_slice(&v.to_be_bytes());
    put_long(&mut rom, 0, 0x00FF_FE00);
    put_long(&mut rom, 4, 0x200);
    if vint.is_some() {
        put_long(&mut rom, 0x78, 0x300);
    }
    let put = |rom: &mut Vec<u8>, at: usize, words: &[u16]| {
        for (i, w) in words.iter().enumerate() {
            rom[at + i * 2..at + i * 2 + 2].copy_from_slice(&w.to_be_bytes());
        }
    };
    put(&mut rom, 0x200, &program.0);
    if let Some(handler) = vint {
        put(&mut rom, 0x300, &handler.0);
    }
    put(&mut rom, 0x400, data);
    rom
}

fn frames(md: &mut MegaDriveState, n: usize) {
    for _ in 0..n {
        md.run_frame();
    }
}

pub(crate) fn ram_word(md: &MegaDriveState, at: u32) -> u16 {
    let a = (at & 0xFFFF) as usize;
    u16::from(md.ram()[a]) << 8 | u16::from(md.ram()[a + 1])
}

#[test]
fn the_68000_sets_the_backdrop_through_the_vdp_ports() {
    let mut p = Asm::default();
    p.move_w(0x8144, 0xC0_0004)
        .move_w(0x8C81, 0xC0_0004)
        .move_w(0x8701, 0xC0_0004)
        .move_l(0xC002_0000, 0xC0_0004) // CRAM write, address 2
        .move_w(0x000E, 0xC0_0000)
        .halt();
    let mut md = MegaDriveState::new(cart(&p, None, &[]), Region::Americas);
    frames(&mut md, 3);
    assert_eq!(md.vdp.cram()[1], 0x000E);
    let middle = md.vdp.framebuffer()[120 * emu198x_sega_315_5313::render::LINE_WIDTH + 170];
    assert_eq!(middle, 0xFFFF_0000, "red backdrop");
}

#[test]
fn v_int_runs_the_level_6_handler_once_a_frame() {
    let mut p = Asm::default();
    p.move_w(0x8164, 0xC0_0004).set_sr(0x2000).halt();
    let mut handler = Asm::default();
    handler.inc_w(RAM).rte();
    let mut md = MegaDriveState::new(cart(&p, Some(&handler), &[]), Region::Americas);
    frames(&mut md, 6);
    let count = ram_word(&md, RAM);
    assert!((5..=6).contains(&count), "{count} V-ints in six frames");
}

#[test]
fn the_68000_loads_and_starts_a_z80_program() {
    // LD A,$42; LD ($1000),A; JR $
    let z80_program = [0x3E, 0x42, 0x32, 0x00, 0x10, 0x18, 0xFE];
    let mut p = Asm::default();
    p.move_w(0x0100, 0xA1_1100).wait_bit0_clear(0xA1_1100);
    for (i, &byte) in z80_program.iter().enumerate() {
        p.move_b(byte, 0xA0_0000 + i as u32);
    }
    p.move_w(0x0000, 0xA1_1100).move_w(0x0100, 0xA1_1200).halt();
    let mut md = MegaDriveState::new(cart(&p, None, &[]), Region::Americas);
    frames(&mut md, 2);
    assert!(!md.z80_in_reset());
    assert_eq!(md.z80_ram()[0x1000], 0x42, "the Z80 ran");
}

#[test]
fn busreq_stops_the_z80_at_a_cycle_boundary_and_release_resumes_it() {
    // LD HL,$1000; loop: INC (HL); JR loop
    let mut md = MegaDriveState::new(cart(Asm::default().halt(), None, &[]), Region::Americas);
    md.z80_ram[..6].copy_from_slice(&[0x21, 0x00, 0x10, 0x34, 0x18, 0xFD]);
    md.z80_reset = false;
    for _ in 0..20_000 {
        md.tick();
    }
    assert_ne!(md.z80_ram()[0x1000], 0, "running");
    md.z80_busreq = true;
    // The Z80 stops within a machine cycle or two.
    for _ in 0..200 {
        md.tick();
    }
    assert!(md.z80_bus_acknowledged());
    let held = md.z80_ram()[0x1000];
    for _ in 0..20_000 {
        md.tick();
    }
    assert_eq!(md.z80_ram()[0x1000], held, "stopped while the bus is held");
    md.z80_busreq = false;
    for _ in 0..20_000 {
        md.tick();
    }
    assert_ne!(md.z80_ram()[0x1000], held, "resumed");
    assert!(!md.z80_bus_acknowledged());
}

#[test]
fn the_pad_reads_through_the_io_port() {
    let mut p = Asm::default();
    p.move_b(0x40, 0xA1_0009)
        .move_b(0x40, 0xA1_0003)
        .copy_b(0xA1_0003, RAM)
        .move_b(0x00, 0xA1_0003)
        .copy_b(0xA1_0003, RAM + 1)
        .halt();
    let mut md = MegaDriveState::new(cart(&p, None, &[]), Region::Americas);
    md.set_buttons(
        0,
        Buttons {
            up: true,
            c: true,
            start: true,
            ..Buttons::default()
        },
    );
    frames(&mut md, 1);
    assert_eq!(md.ram()[0] & 0x3F, 0b01_1110, "TH high: C and Up pressed");
    assert_eq!(
        md.ram()[1] & 0x3F,
        0b01_0010,
        "TH low: Start and Up pressed, 0 0"
    );
}

#[test]
fn the_version_register_reports_the_region() {
    for (region, expected) in [
        (Region::Japan, 0x20),
        (Region::Americas, 0xA0),
        (Region::Europe, 0xE0),
    ] {
        let mut p = Asm::default();
        p.copy_b(0xA1_0001, RAM).halt();
        let mut md = MegaDriveState::new(cart(&p, None, &[]), region);
        frames(&mut md, 1);
        assert_eq!(md.ram()[0], expected, "{region:?}");
    }
}

#[test]
fn a_dma_from_rom_fills_cram_while_the_68000_waits() {
    let mut p = Asm::default();
    p.move_w(0x8114, 0xC0_0004) // Mode 5, DMA enabled, display off
        .move_w(0x8F02, 0xC0_0004)
        .move_w(0x9303, 0xC0_0004) // three words
        .move_w(0x9400, 0xC0_0004)
        .move_w(0x9500, 0xC0_0004) // source $400 = word $200
        .move_w(0x9602, 0xC0_0004)
        .move_w(0x9700, 0xC0_0004)
        .move_l(0xC000_0080, 0xC0_0004) // CRAM write + DMA at 0
        .move_w(0x1234, RAM) // runs once the DMA has released the bus
        .halt();
    let mut md = MegaDriveState::new(cart(&p, None, &[0x0E00, 0x00E0, 0x000E]), Region::Americas);
    frames(&mut md, 2);
    assert_eq!(&md.vdp.cram()[..3], &[0x0E00, 0x00E0, 0x000E]);
    assert_eq!(ram_word(&md, RAM), 0x1234);
}

#[test]
fn the_z80_reaches_the_ym2612_and_the_68000_window() {
    // LD A,($8400): the 68000's $400 through bank 0. LD ($1000),A.
    // LD A,$22; LD ($4000),A; LD A,$08; LD ($4001),A: LFO on.
    let z80_program = [
        0x3A, 0x00, 0x84, 0x32, 0x00, 0x10, 0x3E, 0x22, 0x32, 0x00, 0x40, 0x3E, 0x08, 0x32, 0x01,
        0x40, 0x18, 0xFE,
    ];
    let mut md = MegaDriveState::new(
        cart(Asm::default().halt(), None, &[0xAB00]),
        Region::Americas,
    );
    md.z80_ram[..z80_program.len()].copy_from_slice(&z80_program);
    md.z80_reset = false;
    for _ in 0..100_000 {
        md.tick();
    }
    assert_eq!(md.z80_ram()[0x1000], 0xAB, "read through the bank window");
}

#[test]
fn a_snapshot_resumes_in_lockstep() {
    let mut p = Asm::default();
    p.move_w(0x8164, 0xC0_0004).set_sr(0x2000).halt();
    let mut handler = Asm::default();
    handler.inc_w(RAM).rte();
    let mut md = MegaDriveState::new(cart(&p, Some(&handler), &[]), Region::Europe);
    frames(&mut md, 2);
    let bytes = postcard::to_allocvec(&md).expect("encode");
    let mut restored: MegaDriveState = postcard::from_bytes(&bytes).expect("decode");
    restored.finish_restore();
    for _ in 0..200_000 {
        md.tick();
        restored.tick();
    }
    assert_eq!(md.ram(), restored.ram());
    assert_eq!(md.cpu.regs.pc, restored.cpu.regs.pc);
    assert_eq!(md.mclk(), restored.mclk());
}

#[test]
fn the_68000_runs_at_a_seventh_of_the_master_clock_less_refresh() {
    // loop: ADDQ.W #1,(abs).L (20 clocks); BRA.S loop (10 clocks).
    let mut p = Asm::default();
    p.inc_w(RAM);
    p.0.push(0x60F8);
    let mut md = MegaDriveState::new(cart(&p, None, &[]), Region::Americas);
    md.run_frame();
    let start = ram_word(&md, RAM);
    md.run_frame();
    let per_frame = u32::from(ram_word(&md, RAM).wrapping_sub(start));
    // 262 lines x 3420 master clocks / 7 = 128,005 clocks: 4,267 passes
    // with no refresh. The cartridge's refresh takes two of every 128, and
    // the work RAM's three of about every 130, from this loop's accesses to
    // each.
    assert!(
        (4095..=4130).contains(&per_frame),
        "{per_frame} passes a frame"
    );
}

#[test]
fn the_z80_reaches_the_vdp_and_psg_and_the_68000_reads_the_hv_counter() {
    // LD A,$9F; LD ($7F11),A: PSG channel 0 silent. LD A,($7F08): V counter.
    // LD ($1000),A; JR $
    let z80_program = [
        0x3E, 0x9F, 0x32, 0x11, 0x7F, 0x3A, 0x08, 0x7F, 0x32, 0x00, 0x10, 0x18, 0xFE,
    ];
    let mut p = Asm::default();
    p.0.extend([0x33F9]); // MOVE.W (abs).L,(abs).L
    p.long(0xC0_0008).long(RAM);
    p.halt();
    let mut md = MegaDriveState::new(cart(&p, None, &[]), Region::Americas);
    md.z80_ram[..z80_program.len()].copy_from_slice(&z80_program);
    md.z80_reset = false;
    frames(&mut md, 1);
    assert!(md.z80_ram()[0x1000] < 0xFF, "a V counter came back");
    assert_ne!(ram_word(&md, RAM), 0, "the 68000 read the HV counter");
}

#[test]
fn the_reset_button_restarts_the_68000_and_holds_the_z80() {
    let mut p = Asm::default();
    p.inc_w(RAM).halt();
    let mut md = MegaDriveState::new(cart(&p, None, &[]), Region::Americas);
    frames(&mut md, 1);
    md.z80_reset = false;
    md.reset();
    assert!(md.z80_in_reset());
    frames(&mut md, 1);
    assert_eq!(
        ram_word(&md, RAM),
        2,
        "the program ran again from the vector"
    );
}

#[test]
fn run_frame_returns_a_frames_master_clocks() {
    for (region, lines) in [(Region::Americas, NTSC_LINES), (Region::Europe, PAL_LINES)] {
        let mut md = MegaDriveState::new(cart(Asm::default().halt(), None, &[]), region);
        md.run_frame();
        assert_eq!(md.run_frame(), lines * MCLKS_PER_LINE, "{region:?}");
    }
}

#[test]
fn the_framebuffer_passes_the_vdps_through() {
    let mut md = MegaDriveState::new(cart(Asm::default().halt(), None, &[]), Region::Americas);
    md.run_frame();
    assert_eq!(md.frame_width() as usize, md.vdp.frame_width());
    assert_eq!(md.frame_height() as usize, md.vdp.frame_height());
    assert!(md.framebuffer().len() >= FRAME_STRIDE * md.frame_height() as usize);
}

#[test]
fn audio_comes_out_as_48_khz_stereo_within_range() {
    // A PSG tone at full volume: channel 0, period $010, attenuation 0.
    let mut p = Asm::default();
    p.move_b(0x80, 0xC0_0011)
        .move_b(0x01, 0xC0_0011)
        .move_b(0x90, 0xC0_0011)
        .halt();
    let mut md = MegaDriveState::new(cart(&p, None, &[]), Region::Americas);
    let mut samples = Vec::new();
    for _ in 0..60 {
        md.run_frame();
        samples.extend(md.take_audio());
    }
    assert_eq!(samples.len() % 2, 0, "interleaved pairs");
    // 48 kHz over the clocks run, give or take what is still pending. The
    // first frame is short: it ends at the first V-blank after power-on.
    let pairs = samples.len() as u64 / 2;
    let expected = md.mclk() * u64::from(AUDIO_SAMPLE_RATE) / NTSC_MASTER_HZ;
    assert!(
        pairs.abs_diff(expected) <= 2,
        "{pairs} pairs where {expected} were due"
    );
    assert!(samples.iter().all(|s| s.abs() <= 0.75), "no clipping");
    assert!(samples.iter().any(|s| s.abs() > 0.01), "the PSG is heard");
}

#[test]
fn peek_and_poke_reach_rom_and_both_rams_without_side_effects() {
    let mut md = MegaDriveState::new(
        cart(Asm::default().halt(), None, &[0xABCD]),
        Region::Americas,
    );
    assert_eq!(md.peek(0x400), 0xAB);
    assert_eq!(md.peek(0x401), 0xCD);
    md.poke(0xFF_1234, 0x5A);
    md.poke(0xA0_0010, 0x77);
    md.poke(0x400, 0x00);
    assert_eq!(md.peek(0xFF_1234), 0x5A);
    assert_eq!(md.ram()[0x1234], 0x5A);
    assert_eq!(md.peek(0xA0_0010), 0x77);
    assert_eq!(md.z80_ram()[0x10], 0x77);
    assert_eq!(md.peek(0x400), 0xAB, "ROM is read-only");
    assert_eq!(md.peek(0xC0_0004), 0xFF, "ports are not read");
}

/// Passing over the quiet clocks leaves the whole machine exactly as running
/// every clock does: the 68000 taking V-ints and starting DMAs, the Z80
/// running, and the display on.
#[test]
fn a_frame_matches_running_every_clock() {
    let mut p = Asm::default();
    p.move_w(0x8174, 0xC0_0004)
        .move_w(0x8C81, 0xC0_0004)
        .move_w(0x8F02, 0xC0_0004)
        .set_sr(0x2000)
        .halt();
    let mut handler = Asm::default();
    handler
        .inc_w(RAM)
        .move_w(0x9340, 0xC0_0004)
        .move_w(0x9400, 0xC0_0004)
        .move_w(0x9500, 0xC0_0004)
        .move_w(0x9602, 0xC0_0004)
        .move_w(0x9700, 0xC0_0004)
        .move_l(0x4000_0080, 0xC0_0004) // VRAM write + DMA at 0
        .rte();
    for region in [Region::Americas, Region::Europe] {
        let mut quick = MegaDriveState::new(cart(&p, Some(&handler), &[0x1234; 64]), region);
        // LD HL,$1000; loop: INC (HL); JR loop
        quick.z80_ram[..6].copy_from_slice(&[0x21, 0x00, 0x10, 0x34, 0x18, 0xFD]);
        quick.z80_reset = false;
        let bytes = postcard::to_allocvec(&quick).expect("encode");
        let mut every: MegaDriveState = postcard::from_bytes(&bytes).expect("decode");
        every.finish_restore();
        frames_match(&mut quick, &mut every);
        assert!(ram_word(&quick, RAM) >= 6, "V-ints ran");
        assert_eq!(&quick.vdp.vram()[..2], &[0x12, 0x34], "the DMA ran");
    }
}

/// Run eight frames of one machine as [`MegaDriveState::run_frame`] does and
/// of the other a clock at a time, comparing everything after each.
pub(crate) fn frames_match(quick: &mut MegaDriveState, every: &mut MegaDriveState) {
    for frame in 0..8 {
        quick.run_frame();
        let start = every.vdp.frames();
        while every.vdp.frames() == start {
            every.tick();
        }
        assert!(
            postcard::to_allocvec(&*quick).expect("encode")
                == postcard::to_allocvec(&*every).expect("encode"),
            "states differ after frame {frame}"
        );
        assert_eq!(quick.vdp.framebuffer(), every.vdp.framebuffer());
        assert_eq!(quick.bus, every.bus, "after frame {frame}");
        assert_eq!(quick.take_audio(), every.take_audio());
    }
}

/// Both processors reading the VDP all through the picture get the answers
/// running every clock gives, and so do H-ints and mid-line colour changes.
#[test]
fn polling_the_vdp_matches_running_every_clock() {
    let mut p = Asm::default();
    p.move_w(0x8174, 0xC0_0004)
        .move_w(0x8014, 0xC0_0004)
        .move_w(0x8A02, 0xC0_0004)
        .move_w(0x8F02, 0xC0_0004)
        .move_l(0xC000_0000, 0xC0_0004) // CRAM write
        .set_sr(0x2000);
    p.0.push(0xD079); // loop: ADD.W (HV counter).L,D0
    p.long(0xC0_0008);
    p.0.extend([0xE358, 0xD079]); // ROL.W #1,D0; ADD.W (status).L,D0
    p.long(0xC0_0004);
    p.0.push(0x33C0); // MOVE.W D0,(RAM).L
    p.long(RAM);
    p.0.push(0x33C0); // MOVE.W D0,(data port).L
    p.long(0xC0_0000);
    p.0.push(0x60E4); // BRA.S loop
    let mut handler = Asm::default();
    handler.inc_w(RAM + 4).rte();
    let mut rom = cart(&p, Some(&handler), &[]);
    rom[0x70..0x74].copy_from_slice(&0x300u32.to_be_bytes()); // H-int
    for h40 in [false, true] {
        for region in [Region::Americas, Region::Europe] {
            let mut quick = MegaDriveState::new(rom.clone(), region);
            quick.vdp.write_control(0x8174);
            quick.vdp.write_control(0x8C00 | u16::from(h40));
            // LD HL,$7F08; loop: ADD A,(HL); LD ($1000),A; JR loop
            quick.z80_ram[..9]
                .copy_from_slice(&[0x21, 0x08, 0x7F, 0x86, 0x32, 0x00, 0x10, 0x18, 0xFA]);
            quick.z80_reset = false;
            let bytes = postcard::to_allocvec(&quick).expect("encode");
            let mut every: MegaDriveState = postcard::from_bytes(&bytes).expect("decode");
            every.finish_restore();
            frames_match(&mut quick, &mut every);
            assert!(ram_word(&quick, RAM + 4) > 300, "H-ints ran");
            assert_ne!(quick.z80_ram()[0x1000], 0, "the Z80 read the V counter");
        }
    }
}

/// Both processors using the YM2612 in mid-frame, the 68000 resetting it on
/// each H-int, get what running every clock gives.
#[test]
fn using_the_ym2612_matches_running_every_clock() {
    let mut p = Asm::default();
    p.move_w(0x8014, 0xC0_0004)
        .move_w(0x8A20, 0xC0_0004)
        .move_w(0x8174, 0xC0_0004)
        .move_w(0x0100, 0xA1_1100) // take the Z80's bus
        .move_w(0x0100, 0xA1_1200)
        .set_sr(0x2000)
        .move_b(0x2B, 0xA0_4000) // loop:
        .move_b(0x80, 0xA0_4001)
        .copy_b(0xA0_4000, RAM)
        .move_b(0x2A, 0xA0_4000)
        .copy_b(RAM + 5, 0xA0_4001)
        .move_w(0x0000, 0xA1_1100) // let the Z80 run
        .inc_w(RAM + 2)
        .move_w(0x0100, 0xA1_1100);
    p.0.push(0x60BC); // BRA.S loop
    let mut handler = Asm::default();
    handler
        .inc_w(RAM + 4)
        .move_w(0x0000, 0xA1_1200)
        .move_w(0x0100, 0xA1_1200)
        .rte();
    let mut rom = cart(&p, Some(&handler), &[]);
    rom[0x70..0x74].copy_from_slice(&0x300u32.to_be_bytes()); // H-int
    for region in [Region::Americas, Region::Europe] {
        let mut quick = MegaDriveState::new(rom.clone(), region);
        // LD HL,$4000; loop: LD A,(HL); LD ($1000),A; LD (HL),$28; JR loop
        quick.z80_ram[..11].copy_from_slice(&[
            0x21, 0x00, 0x40, 0x7E, 0x32, 0x00, 0x10, 0x36, 0x28, 0x18, 0xF8,
        ]);
        let bytes = postcard::to_allocvec(&quick).expect("encode");
        let mut every: MegaDriveState = postcard::from_bytes(&bytes).expect("decode");
        every.finish_restore();
        frames_match(&mut quick, &mut every);
        assert!(ram_word(&quick, RAM + 4) > 20, "the resets ran");
        assert!(ram_word(&quick, RAM + 2) > 1000, "the loop ran");
    }
}

/// An interrupt acknowledged on the clock before a quiet stretch counts as
/// gone by the end of it, so one raised on the very next slot still pulses
/// the Z80's /INT.
#[test]
fn passing_over_quiet_clocks_notices_an_acknowledged_interrupt() {
    let mut p = Asm::default();
    p.halt();
    let mut s = MegaDriveState::new(cart(&p, None, &[]), Region::Americas);
    s.tick();
    assert!(!s.vdp.vint_pending());
    s.vint_seen = true;
    let before = s.mclk;
    assert!(s.run_unseen());
    assert!(s.mclk > before, "there were quiet clocks to pass over");
    assert!(!s.vint_seen);
}

/// `rom` grown to `len` with an external RAM entry in its header: `kind` is
/// the type byte, whose bits 4 and 3 name the byte lanes.
fn with_ram_header(mut rom: Vec<u8>, len: usize, kind: u8, start: u32, end: u32) -> Vec<u8> {
    rom.resize(len, 0x11);
    rom[0x1B0..0x1B4].copy_from_slice(&[b'R', b'A', kind, 0x20]);
    rom[0x1B4..0x1B8].copy_from_slice(&start.to_be_bytes());
    rom[0x1B8..0x1BC].copy_from_slice(&end.to_be_bytes());
    rom
}

const ODD_BATTERY_RAM: u8 = 0xF8;

/// A cartridge smaller than 2 MB decodes its save RAM by address alone.
#[test]
fn a_game_reads_back_what_it_saved_beyond_the_end_of_a_small_rom() {
    let mut p = Asm::default();
    p.move_b(0x5A, 0x20_0001)
        .move_b(0xA5, 0x20_3FFF)
        .copy_b(0x20_0001, RAM)
        .copy_b(0x20_3FFF, RAM + 1)
        .halt();
    let rom = with_ram_header(
        cart(&p, None, &[]),
        0x8000,
        ODD_BATTERY_RAM,
        0x20_0001,
        0x20_3FFF,
    );
    let mut md = MegaDriveState::new(rom, Region::Americas);
    frames(&mut md, 1);
    assert_eq!(md.ram()[..2], [0x5A, 0xA5]);
}

/// A cartridge whose RAM lies over its ROM shows the ROM until the game
/// switches the RAM in at `$A130F1`, and bit 1 there protects the RAM.
#[test]
fn a_game_switches_between_rom_and_save_ram_and_protects_it() {
    const REGISTER: u32 = 0xA1_30F1;
    const SAVE: u32 = 0x20_0001;
    let mut p = Asm::default();
    p.move_b(0x01, SAVE) // lost: the ROM is showing
        .copy_b(SAVE, RAM)
        .move_b(1, REGISTER)
        .copy_b(SAVE, RAM + 1)
        .move_b(0x5A, SAVE)
        .move_b(3, REGISTER)
        .move_b(0x02, SAVE) // lost: protected
        .copy_b(SAVE, RAM + 2)
        .move_w(0, REGISTER - 1)
        .copy_b(SAVE, RAM + 3)
        .move_b(1, REGISTER - 1) // the register is on the low byte
        .copy_b(SAVE, RAM + 4)
        .move_w(1, REGISTER - 1)
        .copy_b(SAVE, RAM + 5)
        .halt();
    let rom = with_ram_header(
        cart(&p, None, &[]),
        0x30_0000,
        ODD_BATTERY_RAM,
        0x20_0001,
        0x20_3FFF,
    );
    let mut md = MegaDriveState::new(rom.clone(), Region::Americas);
    frames(&mut md, 1);
    assert_eq!(md.ram()[..6], [0x11, 0xFF, 0x5A, 0x11, 0x11, 0x5A]);

    // The reset line gives the addresses back to the ROM and no more.
    md.reset();
    assert_eq!(md.peek(SAVE), 0x11);
    let ram = md.cartridge_ram.as_ref().expect("RAM");
    assert_eq!((ram.bytes()[0], ram.bytes().len()), (0x5A, 0x2000));
    assert!(ram.battery() && ram.dirty());
    assert_eq!(md.rom(), rom, "the ROM is never written");
}

/// Bytes and words reach only the lanes the RAM is wired to.
#[test]
fn save_ram_answers_on_the_byte_lanes_its_header_names() {
    for (kind, start, end, expected) in [
        (0xF0, 0x20_0000, 0x20_0FFE, &[0x12, 0x9A][..]),
        (ODD_BATTERY_RAM, 0x20_0001, 0x20_0FFF, &[0x34, 0xBC]),
        (0xE0, 0x20_0000, 0x20_0FFF, &[0x12, 0x34, 0x9A, 0xBC]),
        // Released cartridges carry this one: words, from an odd address.
        (0xE0, 0x20_0001, 0x20_0FFF, &[0x34, 0xBC]),
    ] {
        let mut p = Asm::default();
        p.move_w(0x1234, 0x20_0000)
            .move_b(0x9A, 0x20_0002)
            .move_b(0xBC, 0x20_0003)
            .halt();
        let rom = with_ram_header(cart(&p, None, &[]), 0x8000, kind, start, end);
        let mut md = MegaDriveState::new(rom, Region::Americas);
        frames(&mut md, 1);
        let ram = md.cartridge_ram.as_ref().expect("RAM");
        assert_eq!(ram.bytes()[..expected.len()], *expected, "{kind:02X}");
        assert_eq!(ram.bytes().len(), 0x400 * expected.len(), "{kind:02X}");
    }
}

#[test]
fn a_header_without_usable_ram_leaves_the_cartridge_as_rom() {
    for (kind, start, end) in [
        (0xE8, 0x20_0001, 0x20_0001),    // a serial EEPROM
        (0xF8, 0x20_0001, 0x20_0001),    // one address is a port, not RAM
        (0xF8, 0x20_3FFF, 0x20_0001),    // backwards
        (0xF8, 0xFF_0000, 0xFF_FFFF),    // the console's own RAM
        (0xF8, 0x2000_0020, 0x100_0020), // nonsense
    ] {
        let rom = with_ram_header(cart(&Asm::default(), None, &[]), 0x800, kind, start, end);
        assert!(CartridgeRam::from_header(&rom).is_none(), "{kind:02X}");
    }
    let blank = vec![b' '; 0x800];
    assert!(CartridgeRam::from_header(&blank).is_none());
    assert!(CartridgeRam::from_header(b"RA").is_none());
}

#[test]
fn the_z80_reaches_save_ram_through_its_window() {
    // LD HL,$6000; LD B,9; LD A,$40 (bank bits of $200000, low first);
    // loop: LD (HL),A; RRCA; DJNZ loop; then LD A,$5A; LD ($8001),A;
    // LD A,0; LD A,($8001); LD ($1000),A; JR $
    let z80_program = [
        0x21, 0x00, 0x60, 0x06, 0x09, 0x3E, 0x40, 0x77, 0x0F, 0x10, 0xFC, 0x3E, 0x5A, 0x32, 0x01,
        0x80, 0x3E, 0x00, 0x3A, 0x01, 0x80, 0x32, 0x00, 0x10, 0x18, 0xFE,
    ];
    let rom = with_ram_header(
        cart(Asm::default().halt(), None, &[]),
        0x8000,
        ODD_BATTERY_RAM,
        0x20_0001,
        0x20_3FFF,
    );
    let mut md = MegaDriveState::new(rom, Region::Americas);
    md.z80_ram[..z80_program.len()].copy_from_slice(&z80_program);
    md.z80_reset = false;
    frames(&mut md, 1);
    assert_eq!(md.z80_bank << 15, 0x20_0000);
    assert_eq!(md.z80_ram()[0x1000], 0x5A);
    assert_eq!(md.cartridge_ram.as_ref().expect("RAM").bytes()[0], 0x5A);
}

/// How a maker's games work the two wires of their serial EEPROM.
struct EepromGame {
    serial: &'static [u8; 8],
    /// The first bytes of a write and of the read that follows it.
    write: &'static [u8],
    read: &'static [u8],
    /// Put levels on SCL and SDA.
    wires: fn(&mut Asm, u8, u8),
    /// The byte SDA is read from, and its bit there.
    sda: u32,
    bit: u8,
}

impl EepromGame {
    fn send(&self, p: &mut Asm, bytes: &[u8]) {
        for (scl, sda) in [(0, 1), (1, 1), (1, 0), (0, 0)] {
            (self.wires)(p, scl, sda);
        }
        for byte in bytes {
            for bit in (0..8).rev().map(|n| byte >> n & 1).chain([1]) {
                for scl in [0, 1, 0] {
                    (self.wires)(p, scl, bit);
                }
            }
        }
    }

    /// A program that stores $A5, waits for the write cycle, and reads it
    /// back to the first eight bytes of work RAM, a bit to each.
    fn program(&self) -> Asm {
        let mut p = Asm::default();
        p.move_w(0, 0x20_0000);
        self.send(&mut p, &[self.write, &[0xA5]].concat());
        for (scl, sda) in [(0, 0), (1, 0), (1, 1)] {
            (self.wires)(&mut p, scl, sda);
        }
        // MOVE.W #6000,D0; DBRA D0,*: 7.8 ms.
        p.0.extend([0x303C, 6000, 0x51C8, 0xFFFE]);
        self.send(&mut p, self.write);
        self.send(&mut p, self.read);
        for n in 0..8 {
            (self.wires)(&mut p, 1, 1);
            p.copy_b(self.sda, RAM + n);
            (self.wires)(&mut p, 0, 1);
        }
        p.move_w(1, 0x20_0000).halt();
        p
    }
}

/// Each maker's wiring, worked by a 68000 program the way its games do.
#[test]
fn a_game_reads_back_what_it_stored_in_its_serial_eeprom() {
    for (game, size) in [
        (
            EepromGame {
                serial: b"G-4060  ",
                write: &[0x24],
                read: &[0x25],
                wires: |p, scl, sda| {
                    p.move_b(scl << 1 | sda, 0x20_0001);
                },
                sda: 0x20_0001,
                bit: 0,
            },
            0x80,
        ),
        (
            EepromGame {
                serial: b"T-50396 ",
                write: &[0x24],
                read: &[0x25],
                wires: |p, scl, sda| {
                    p.move_w((scl << 6 | sda << 7).into(), 0x20_0000);
                },
                sda: 0x20_0001,
                bit: 7,
            },
            0x80,
        ),
        (
            EepromGame {
                serial: b"T-081326",
                write: &[0xA0, 0x12],
                read: &[0xA1],
                wires: |p, scl, sda| {
                    p.move_w((scl << 1 | sda).into(), 0x20_0000);
                },
                sda: 0x20_0001,
                bit: 1,
            },
            0x100,
        ),
        (
            EepromGame {
                serial: b"T-81576 ",
                write: &[0xA0, 0x00, 0x12],
                read: &[0xA1],
                wires: |p, scl, sda| {
                    p.move_b(scl, 0x20_0000).move_b(sda, 0x20_0001);
                },
                sda: 0x20_0001,
                bit: 0,
            },
            0x2000,
        ),
        (
            EepromGame {
                serial: b"T-120096",
                write: &[0xA0, 0x12],
                read: &[0xA1],
                wires: |p, scl, sda| {
                    p.move_b(scl << 1 | sda, 0x30_0000);
                },
                sda: 0x38_0001,
                bit: 7,
            },
            0x400,
        ),
    ] {
        let name = String::from_utf8_lossy(game.serial);
        let program = game.program();
        let mut rom = cart(&Asm::default(), None, &[]);
        rom.truncate(0x200);
        rom[0x183..0x18B].copy_from_slice(game.serial);
        rom.extend(program.0.iter().flat_map(|word| word.to_be_bytes()));
        rom.resize(0x40_0000, 0x22);
        let mut md = MegaDriveState::new(rom.clone(), Region::Americas);
        frames(&mut md, 4);
        let read = md.ram()[..8]
            .iter()
            .fold(0, |byte, read| byte << 1 | read >> game.bit & 1);
        assert_eq!(read, 0xA5, "{name}");
        let eeprom = md.cartridge_eeprom.as_ref().expect("EEPROM");
        assert_eq!((eeprom.bytes()[0x12], eeprom.bytes().len()), (0xA5, size));
        assert!(eeprom.dirty() && md.cartridge_ram.is_none());
        assert_eq!(md.rom(), rom, "the ROM is never written");
    }
}

/// Acclaim's larger games reach the chip and the ROM at the same addresses.
#[test]
fn a_word_write_switches_acclaims_eeprom_and_rom() {
    let mut p = Asm::default();
    p.copy_b(0x20_0001, RAM)
        .move_w(0, 0x20_0000)
        .copy_b(0x20_0001, RAM + 1)
        .copy_b(0x30_0001, RAM + 2)
        .move_w(1, 0x20_0000)
        .copy_b(0x20_0001, RAM + 3)
        .move_w(0, 0x20_0000)
        .halt();
    let mut rom = cart(&p, None, &[]);
    rom[0x183..0x18B].copy_from_slice(b"T-81576 ");
    rom.resize(0x40_0000, 0x22);
    let mut md = MegaDriveState::new(rom, Region::Americas);
    frames(&mut md, 1);
    let sda = md.ram()[1] & 1;
    assert_eq!(
        [md.ram()[0], sda, md.ram()[2], md.ram()[3]],
        [0x22, 1, 0x22, 0x22]
    );
    assert_eq!(md.peek(0x20_0001) & 1, 1);
    md.reset();
    assert_eq!(md.peek(0x20_0001), 0x22);
}
