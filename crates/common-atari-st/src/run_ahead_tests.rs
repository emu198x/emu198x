//! Running the CPU ahead of the other chips must change nothing.
//!
//! [`AtariSt::run_frame`] lets the CPU run alone and brings the other chips up
//! to it; [`AtariSt::tick`] steps them all every cycle. These tests race the two
//! through random programs that reach every chip, take interrupts, write to the
//! screen as it is drawn and move the borders.

use super::*;
use tests::{ROM_START, rom_with};

/// A small repeatable source of test values.
struct Lottery(u32);

impl Lottery {
    fn draw(&mut self, below: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 % below
    }

    fn pick(&mut self, from: &[u16]) -> u16 {
        from[self.draw(from.len() as u32) as usize]
    }
}

/// 68000 code being put together.
struct Program(Vec<u16>);

impl Program {
    /// Fill with `nop` up to `address`.
    fn pad_to(&mut self, address: u32) {
        let words = ((address - ROM_START) / 2) as usize;
        assert!(
            self.0.len() <= words,
            "the code before {address:X} is too long"
        );
        self.0.resize(words, 0x4E71);
    }

    fn address(&mut self, address: u32) {
        self.0.extend([(address >> 16) as u16, address as u16]);
    }

    /// `move.b #value,address`
    fn byte(&mut self, address: u32, value: u8) {
        self.0.extend([0x13FC, u16::from(value)]);
        self.address(address);
    }

    /// `move.w #value,address`
    fn word(&mut self, address: u32, value: u16) {
        self.0.extend([0x33FC, value]);
        self.address(address);
    }

    /// `move.b address,d0`
    fn read_byte(&mut self, address: u32) {
        self.0.push(0x1039);
        self.address(address);
    }

    /// Read a register and keep what it held, in RAM.
    fn note(&mut self, address: u32, lottery: &mut Lottery) {
        self.read_byte(address);
        self.0.push(0x13C0); // move.b d0,ram
        self.address(0x7_0000 + lottery.draw(0x8000));
    }

    /// Start a floppy command, or read or write a sector through the DMA chip.
    fn floppy(&mut self, lottery: &mut Lottery) {
        let writing = lottery.draw(3) == 0;
        let direction = if writing { 0x100 } else { 0 };
        let command = match lottery.draw(4) {
            0 => lottery.draw(4) as u16, // restore
            1 => {
                self.word(0xFF_8606, 0x86);
                self.word(0xFF_8604, lottery.draw(4) as u16);
                0x10 | lottery.draw(4) as u16 // seek
            }
            _ if writing => 0xA0,
            _ => 0x80,
        };
        self.byte(0xFF_8609, 1 + lottery.draw(4) as u8);
        self.byte(0xFF_860B, lottery.draw(256) as u8);
        self.byte(0xFF_860D, lottery.draw(256) as u8);
        self.word(0xFF_8606, 0x90 ^ direction);
        self.word(0xFF_8606, 0x90 | direction);
        self.word(0xFF_8604, 1);
        self.word(0xFF_8606, 0x84 | direction);
        self.word(0xFF_8604, 1 + lottery.draw(3) as u16);
        self.word(0xFF_8606, 0x80 | direction);
        self.word(0xFF_8604, command);
    }

    /// Write a little ahead of the word being fetched for the display.
    fn race_the_beam(&mut self, lottery: &mut Lottery) {
        self.0.extend([0x43F9, 0x00FF, 0x8203]); // lea $FF8203,a1
        self.0.extend([0x0549, 0x0000]); // movep.l 0(a1),d2
        self.0.extend([0x0282, 0x0007, 0xFFFE]); // andi.l #$7FFFE,d2
        self.0.extend([0x0082, 0x0001, 0x0000]); // ori.l #$10000,d2
        self.0.push(0x2042); // movea.l d2,a0
        for ahead in 0..4 {
            self.0.push(0xC0C1); // mulu d1,d0
            let (value, near) = (lottery.draw(0x1_0000), lottery.draw(16));
            // move.w #value,(ahead,a0)
            self.0
                .extend([0x317C, value as u16, (32 * ahead + 2 * near) as u16]);
        }
    }

    /// One step of a random program.
    fn step(&mut self, lottery: &mut Lottery) {
        let value = lottery.draw(0x1_0000) as u16;
        let byte = value as u8;
        match lottery.draw(40) {
            0..=5 => self.0.push(0x4E71),              // nop
            6..=8 => self.0.push(0xC0C1),              // mulu d1,d0
            9..=10 => self.0.push(0xE3A8),             // lsl.l d1,d0
            11..=12 => self.0.extend([0x323C, value]), // move.w #value,d1
            13 => self.race_the_beam(lottery),
            14..=20 => self.word(0x1_0000 + 2 * lottery.draw(0x3_4000), value),
            21 => {
                self.0.push(0x3039); // move.w ram,d0
                self.address(0x1_0000 + 2 * lottery.draw(0x3_4000));
            }
            22..=23 => self.word(0xFF_8240 + 2 * lottery.draw(16), value),
            24 => self.byte(0xFF_8201, 1 + lottery.draw(6) as u8),
            25 => self.byte(0xFF_8203, byte),
            // A moment at another timing, as border-opening programs do.
            26..=27 => {
                self.byte(0xFF_820A, 0);
                for _ in 0..lottery.draw(4) {
                    self.0.push(0x4E71);
                }
                self.byte(0xFF_820A, 2);
            }
            28 => {
                self.byte(0xFF_8260, 2);
                for _ in 0..lottery.draw(4) {
                    self.0.push(0x4E71);
                }
                self.byte(0xFF_8260, lottery.draw(2) as u8);
            }
            29 => self.note(0xFF_8205 + 2 * lottery.draw(3), lottery),
            30..=31 => {
                self.byte(0xFF_8800, lottery.draw(14) as u8);
                self.byte(0xFF_8802, byte);
            }
            // Interrupt enables, masks and timers.
            32 => {
                let register = [0x03, 0x07, 0x09, 0x13, 0x15][lottery.draw(5) as usize];
                self.byte(0xFF_FA00 + register, byte | byte.rotate_left(3));
            }
            33..=34 => {
                let timer = lottery.draw(4);
                self.byte(0xFF_FA1F + 2 * timer, byte | 0x40);
                let control = lottery.pick(&[3, 5, 6, 7, 8, 8, 8, 11, 13, 0]) as u8;
                self.byte(
                    0xFF_FA19 + 2 * timer.min(2),
                    if timer < 2 {
                        control
                    } else {
                        control & 7 | (3 + byte % 5) << 4
                    },
                );
            }
            // Timer B from counting clocks to timing the display, mid-line.
            35 if value & 1 != 0 => {
                self.byte(0xFF_FA1B, 3);
                for _ in 0..lottery.draw(8) {
                    self.0.push(0xC0C1); // mulu d1,d0
                }
                self.byte(0xFF_FA1B, 11);
            }
            35 => self.note(0xFF_FA01 + 2 * lottery.draw(24), lottery),
            36 => {
                let control = lottery.pick(&[0x96, 0x96, 0x95, 0xB6, 0x03]) as u8;
                self.byte(0xFF_FC00 + 4 * lottery.draw(2), control);
            }
            37 => {
                // Keyboard reset, clock, joystick and mouse commands.
                for command in [&[0x80, 1][..], &[0x1C], &[0x16], &[0x08]][lottery.draw(4) as usize]
                {
                    self.byte(0xFF_FC02 + 4 * lottery.draw(2), *command);
                }
            }
            38 => match lottery.draw(12) {
                0 => {
                    self.0.push(0x4E70); // reset
                    self.byte(0xFF_FA17, 0x48);
                }
                1..=6 => self.floppy(lottery),
                7 => self
                    .0
                    .extend([0x4E72, lottery.pick(&[0x2300, 0x2100, 0x2100])]), // stop
                _ => {}
            },
            _ => {
                let level = lottery.pick(&[0x2000, 0x2100, 0x2300, 0x2300, 0x2500, 0x2700]);
                self.0.extend([0x46FC, level]); // move.w #level,sr
            }
        }
    }
}

/// Where the interrupt handlers start, [`HANDLER_SIZE`] apart.
const HANDLERS: u32 = ROM_START + 0x400;
const HANDLER_SIZE: u32 = 0x40;
/// Where a program ends up if it goes wrong.
const CRASHED: u32 = HANDLERS + HANDLER_SIZE * 19;
/// Where a program's body starts.
const BODY: u32 = ROM_START + 0x1000;

/// A ROM that runs `body` over and over, with handlers for every interrupt.
fn rom(lottery: &mut Lottery, body: impl FnOnce(&mut Program, &mut Lottery)) -> Vec<u8> {
    let mut code = Program(vec![0x46FC, 0x2700]);
    for (vector, handler) in [(24, 2), (26, 0), (28, 1)]
        .into_iter()
        .chain((64..80).map(|vector| (vector, vector - 61)))
        .chain((2..12).map(|vector| (vector, 19)))
    {
        code.0.push(0x23FC); // move.l #handler,vector
        code.address(HANDLERS + HANDLER_SIZE * handler);
        code.address(vector * 4);
    }
    let software_end = lottery.draw(2) != 0;
    code.byte(0xFF_FA17, if software_end { 0x48 } else { 0x40 });
    code.byte(0xFF_8001, 0x04);
    code.byte(0xFF_8201, 1);
    code.byte(0xFF_8800, 14); // drive A, side 0
    code.byte(0xFF_8802, 0x05);
    code.0.extend([0x4EF9]); // jmp
    code.address(BODY);
    for handler in 0..19 {
        code.pad_to(HANDLERS + HANDLER_SIZE * handler);
        match handler {
            0 => code.word(0xFF_8240, lottery.draw(0x1_0000) as u16),
            1 => code.byte(0xFF_8260, 0),
            2 => {}
            _ => {
                code.read_byte(0xFF_FC02);
                code.read_byte(0xFF_FC06);
                // When it came, by timer C.
                code.note(0xFF_FA23, lottery);
                code.word(0xFF_8242, lottery.draw(0x1_0000) as u16);
                code.byte(0xFF_FA0F, 0);
                code.byte(0xFF_FA11, 0);
            }
        }
        code.0.push(0x4E73); // rte
    }
    code.pad_to(CRASHED);
    code.0.extend([0x4E72, 0x2700, 0x60FA]); // stop #$2700; bra.s back
    code.pad_to(BODY);
    body(&mut code, lottery);
    code.0.push(0x4EF9);
    code.address(BODY);
    rom_with(&code.0)
}

/// Fail unless the two machines are in the same state.
fn assert_same(ahead: &AtariSt, stepped: &AtariSt, when: &str) {
    let text = |value: serde_json::Result<String>| value.expect("a chip serialises");
    macro_rules! same {
        ($($chip:ident)*) => {$(
            assert_eq!(
                text(serde_json::to_string(&ahead.$chip)),
                text(serde_json::to_string(&stepped.$chip)),
                "{} {when}", stringify!($chip),
            );
        )*};
    }
    assert_eq!(ahead.cycle, stepped.cycle, "cycle {when}");
    same!(glue cpu shifter mfp acia_keyboard acia_midi fdc dma ikbd);
    same!(mfp_phase hbl_pending vbl_pending dma_timer ikbd_scan);
    same!(floppy_side audio_error audio_pending frame_mono);
    assert_eq!(ahead.glue.raster_state(), stepped.glue.raster_state());
    assert!(ahead.ram == stepped.ram, "RAM {when}");
    assert!(ahead.framebuffer == stepped.framebuffer, "picture {when}");
    assert_eq!((ahead.chips_behind, ahead.video_behind), (0, 0));
}

/// Run one machine a frame ahead and step the other through it.
fn race_a_frame(ahead: &mut AtariSt, stepped: &mut AtariSt, when: &str) {
    let cycles = ahead.run_frame();
    let start = stepped.cycle;
    let frames = stepped.glue.frames();
    while stepped.glue.frames() == frames {
        stepped.tick();
    }
    assert_eq!(cycles, stepped.cycle - start, "{when}");
    assert_same(ahead, stepped, when);
    let pc = ahead.cpu.instr_start_pc;
    assert!(!(CRASHED..CRASHED + 6).contains(&pc), "crashed {when}");
}

fn race(seeds: std::ops::Range<u32>) {
    let mut interrupts = 0;
    let mut instructions = 0;
    for seed in seeds {
        let mut lottery = Lottery(seed.wrapping_mul(0x9E37_79B9) | 1);
        let (standard, monitor) = match seed % 6 {
            0 => (VideoStandard::Ntsc, Monitor::Colour),
            1 => (VideoStandard::Pal, Monitor::Mono),
            _ => (VideoStandard::Pal, Monitor::Colour),
        };
        let rom = rom(&mut lottery, |code, lottery| {
            for _ in 0..4_000 {
                code.step(lottery);
            }
        });
        let machine = || {
            let mut machine =
                AtariSt::new(Model::St520, standard, monitor, rom.clone()).expect("192 KB ROM");
            let disk = Disk::new(vec![0x5A; 10 * 2 * 9 * 512], 10, 2, 9, 512);
            machine.insert_disk(0, disk);
            machine
        };
        let (mut ahead, mut stepped) = (machine(), machine());
        for frame in 0..12 {
            let (key, move_x) = (lottery.draw(0x40) as u8, lottery.draw(9) as i32 - 4);
            for machine in [&mut ahead, &mut stepped] {
                machine.key(key, key & 1 != 0);
                if frame % 3 == 1 {
                    machine.mouse_move(move_x, 1);
                }
            }
            let when = format!("after frame {frame} of program {seed}");
            race_a_frame(&mut ahead, &mut stepped, &when);
            assert_eq!(ahead.take_audio(), stepped.take_audio(), "sound {when}");
            interrupts += u32::from(ahead.cpu.regs.sr >> 8 & 7 != 7);
        }
        instructions += ahead.cpu.instruction_starts;
    }
    // Enough of the programs ran for the race to mean something.
    assert!(instructions > 400_000, "{instructions}");
    assert!(interrupts > 50, "{interrupts}");
}

#[test]
fn random_programs_run_the_same_ahead_or_in_step_1() {
    race(0..12);
}

#[test]
fn random_programs_run_the_same_ahead_or_in_step_2() {
    race(12..24);
}

#[test]
fn random_programs_run_the_same_ahead_or_in_step_3() {
    race(24..36);
}

#[test]
fn random_programs_run_the_same_ahead_or_in_step_4() {
    race(36..48);
}

/// A sector goes each way by DMA, and each command's end interrupts.
#[test]
fn floppy_transfers_run_the_same_ahead_or_in_step() {
    const BUFFER: usize = 0x2_0000;
    for writing in [false, true] {
        let mut lottery = Lottery(77);
        let direction = if writing { 0x100 } else { 0 };
        let rom = rom(&mut lottery, |code, _| {
            code.byte(0xFF_FA1D, 0x10); // timer C running
            code.byte(0xFF_FA09, 0x80); // the controller's interrupt
            code.byte(0xFF_FA15, 0x80);
            for track in [3, 1, 0] {
                code.word(0xFF_8606, 0x86);
                code.word(0xFF_8604, track);
                code.word(0xFF_8606, 0x80);
                code.word(0xFF_8604, 0x10); // seek
                code.0.extend([0x4E72, 0x2500]); // stop #$2500, until it is done
                code.0.push(0x3039); // move.w $FF8604,d0
                code.address(0xFF_8604);
            }
            code.byte(0xFF_8609, (BUFFER >> 16) as u8);
            code.byte(0xFF_860B, 0);
            code.byte(0xFF_860D, 0);
            code.word(0xFF_8606, 0x90 ^ direction);
            code.word(0xFF_8606, 0x90 | direction);
            code.word(0xFF_8604, 1);
            code.word(0xFF_8606, 0x84 | direction);
            code.word(0xFF_8604, 2);
            code.word(0xFF_8606, 0x80 | direction);
            code.word(0xFF_8604, if writing { 0xA0 } else { 0x80 });
            code.0.extend([0x4E72, 0x2300, 0x60FA]); // stop #$2300; bra.s back
        });
        let machine = || {
            let mut machine = AtariSt::new(
                Model::St520,
                VideoStandard::Pal,
                Monitor::Colour,
                rom.clone(),
            )
            .expect("192 KB ROM");
            machine.insert_disk(0, Disk::new(vec![0x5A; 4 * 2 * 9 * 512], 4, 2, 9, 512));
            // As the program sets it: where RAM is depends on it.
            machine.glue.set_config(0x04);
            for address in 0..512 {
                machine.poke((BUFFER + address) as u32, 0xC3);
            }
            machine
        };
        let (mut ahead, mut stepped) = (machine(), machine());
        for frame in 0..130 {
            race_a_frame(&mut ahead, &mut stepped, &format!("after frame {frame}"));
        }
        let (at, value) = if writing { (512, 0xC3) } else { (0, 0x5A) };
        let disk = ahead.disk(0).expect("a disk").data();
        let copied = if writing { disk } else { &ahead.ram[BUFFER..] };
        assert_eq!(copied[at..at + 512], [value; 512], "writing: {writing}");
    }
}
