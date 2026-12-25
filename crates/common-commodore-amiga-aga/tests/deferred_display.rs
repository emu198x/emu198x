//! Drawing the display in runs must not show in anything a program, a saved
//! state or the picture can tell.
//!
//! Two A1200s run the same random display: one draws every tick as it comes,
//! the other lets it wait. Their whole state must match wherever they stop.

mod support;
use support::AmigaA1200;

const COPPER_LIST: u32 = 0x1_0000;
const DISPLAY_DATA: u32 = 0x2_0000;

struct Random(u64);

impl Random {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 24) as u32
    }

    fn below(&mut self, limit: u32) -> u32 {
        self.next() % limit
    }

    fn word(&mut self) -> u16 {
        self.next() as u16
    }

    fn pick(&mut self, values: &[u16]) -> u16 {
        values[self.below(values.len() as u32) as usize]
    }
}

/// A ROM whose program keeps adding up CLXDAT, which reading clears, so a
/// collision found at the wrong time changes D1.
fn collision_reading_rom() -> Vec<u8> {
    let mut rom = vec![0; 512 * 1024];
    let program: [u16; 12] = [
        0x0004, 0x0000, // SSP
        0x00F8, 0x0008, // PC
        0x703C, // loop: MOVEQ #60,D0
        0x51C8, 0xFFFE, // DBRA D0,*
        0xD279, 0x00DF, 0xF00E, // ADD.W CLXDAT,D1
        0x60F2, // BRA.S loop
        0x4E71,
    ];
    for (bytes, word) in rom.as_chunks_mut::<2>().0.iter_mut().zip(program) {
        *bytes = word.to_be_bytes();
    }
    rom
}

/// A register that shapes the display, and a value worth giving it.
fn random_register(random: &mut Random) -> (u16, u16) {
    let sprite = random.below(8) as u16 * 8;
    match random.below(24) {
        0..=2 => {
            let planes = random.pick(&[0x0000, 0x1000, 0x3000, 0x5000, 0x6000, 0x0010]);
            let mode = random.pick(&[0, 0, 0, 0x8000, 0x0040, 0x0400, 0x0800, 0x0004]);
            (0x100, 0x0201 | planes | mode)
        }
        3 => (0x102, random.word()),
        4 => (0x104, random.word() & 0x7F),
        5 => (0x106, random.word()),
        6 => (0x10C, random.word()),
        // Mostly a window that stays open, but sometimes one whose vertical
        // edges open or close it while a line is being drawn.
        7 => {
            let top = random.pick(&[0x2C, 0x2C, 0x2C, 0x40, 0x80]);
            (0x08E, top << 8 | random.word() & 0xFF)
        }
        8 => {
            let bottom = random.pick(&[0x2C, 0x2C, 0x2C, 0x90, 0xC0]);
            (0x090, bottom << 8 | random.word() & 0xFF)
        }
        9 => (0x092, random.pick(&[0x18, 0x30, 0x38, 0x3C, 0x50])),
        10 => (0x094, random.pick(&[0x80, 0xA0, 0xD0, 0xD8])),
        11 => (0x1FC, random.pick(&[0, 1, 2, 3, 0xC, 0xF, 0x8003])),
        12 => (0x098, random.word()),
        13 => (0x1E4, random.word() & 0x2121),
        14 => (0x1C4, random.word() & 0x07FF),
        15 => (0x1C6, random.word() & 0x07FF),
        16 | 17 => (0x140 + sprite, random.word()),
        18 => (0x142 + sprite, random.word()),
        19 => (0x144 + sprite, random.word()),
        20 => (0x146 + sprite, random.word()),
        _ => (0x180 + random.below(32) as u16 * 2, random.word()),
    }
}

fn machine_with_random_display(random: &mut Random) -> AmigaA1200 {
    let mut amiga = AmigaA1200::new(collision_reading_rom());
    for offset in (0..0x8000).step_by(2) {
        // Mixed with blank stretches, which are drawn differently.
        let word = if offset & 0x300 == 0 {
            0
        } else {
            random.word()
        };
        amiga.poke_word(DISPLAY_DATA + offset, word);
    }
    let mut at = COPPER_LIST;
    let mut push = |amiga: &mut AmigaA1200, first: u16, second: u16| {
        amiga.poke_word(at, first);
        amiga.poke_word(at + 2, second);
        at += 4;
    };
    for pointer in 0..16_u16 {
        // Eight bitplane pointers, then eight sprite pointers.
        let register = if pointer < 8 {
            0x0E0 + pointer * 4
        } else {
            0x120 + (pointer - 8) * 4
        };
        let address = DISPLAY_DATA + random.below(0x800) * 8;
        push(&mut amiga, register, (address >> 16) as u16);
        push(&mut amiga, register + 2, address as u16);
    }
    for line in (4..0xF8).step_by(3) {
        push(&mut amiga, line << 8 | random.word() & 0xFE | 1, 0xFFFE);
        for _ in 0..random.below(5) {
            let (register, value) = random_register(random);
            push(&mut amiga, register, value);
        }
    }
    push(&mut amiga, 0xFFFF, 0xFFFE);

    for (register, value) in [
        (0x080, (COPPER_LIST >> 16) as u16),
        (0x082, COPPER_LIST as u16),
        (0x08E, 0x2C81),
        (0x090, 0x2CC1),
        (0x092, 0x0038),
        (0x094, 0x00D0),
        (0x100, 0x5201),
        (0x096, 0x83A0),
    ] {
        amiga.poke_word(0xDF_F000 + register, value);
    }
    amiga
}

#[test]
fn a_waiting_display_matches_one_drawn_every_tick() {
    let mut drawn_in_runs = 0;
    let mut drew = false;
    for seed in 1..=4_u64 {
        let start = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut every_tick = machine_with_random_display(&mut Random(start));
        let mut waiting = machine_with_random_display(&mut Random(start));
        let mut random = Random(!start);

        let mut ticks = 0;
        while ticks < 200_000 {
            waiting.set_display_deferral(true);
            let run = 1 + random.below(20_000);
            for tick in 0..run {
                every_tick.tick();
                waiting.tick();
                if tick % 911 == 0 {
                    let (register, value) = random_register(&mut random);
                    every_tick.poke_word(0xDF_F000 + u32::from(register), value);
                    waiting.poke_word(0xDF_F000 + u32::from(register), value);
                }
            }
            ticks += run;
            drawn_in_runs +=
                u32::from(waiting.denise().framebuffer() != every_tick.denise().framebuffer());
            waiting.set_display_deferral(false);

            let picture = every_tick.denise().framebuffer();
            drew |= picture.iter().any(|&pixel| pixel != picture[0]);
            assert!(
                waiting.denise().framebuffer() == every_tick.denise().framebuffer(),
                "picture after {ticks} ticks from seed {seed}"
            );
            assert!(
                postcard::to_allocvec(&waiting.snapshot_state()).expect("the state should encode")
                    == postcard::to_allocvec(&every_tick.snapshot_state())
                        .expect("the state should encode"),
                "state after {ticks} ticks from seed {seed}"
            );
        }
    }
    assert!(drew, "every display was blank");
    // Otherwise the two machines took the same path and this proves nothing.
    assert!(drawn_in_runs > 0, "no pixels ever waited");
}
