//! Drawing the display in runs must not show in anything a program, a saved
//! state or the picture can tell.
//!
//! A1200s run the same random display: one draws every tick as it comes, one
//! lets it wait and one draws on a second thread. Their whole state must match
//! wherever they stop.

mod support;
use support::AmigaA1200 as Machine;

#[path = "../../common-commodore-amiga/test-support/random_display.rs"]
mod random_display;
use random_display::{
    Random, busy_rom, collision_reading_rom, matching_machines, random_register,
    thread_matches_every_tick,
};

fn start_drawing_thread(amiga: &mut Machine) {
    amiga.set_drawing_thread(true);
    amiga.set_display_deferral(true);
}

#[test]
fn a_waiting_display_matches_one_drawn_every_tick() {
    let mut drawn_in_runs = 0;
    let mut drew = false;
    for seed in 1..=4_u64 {
        let start = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let (mut every_tick, mut waiting) = matching_machines(start, &collision_reading_rom());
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

#[test]
fn a_display_drawn_on_a_thread_matches_one_drawn_every_tick() {
    let rom = busy_rom();
    for seed in 1..=3 {
        thread_matches_every_tick(&rom, seed);
    }
}

#[test]
fn a_program_reading_collisions_sees_the_same_with_a_drawing_thread() {
    let rom = collision_reading_rom();
    for seed in 4..=6 {
        thread_matches_every_tick(&rom, seed);
    }
}
