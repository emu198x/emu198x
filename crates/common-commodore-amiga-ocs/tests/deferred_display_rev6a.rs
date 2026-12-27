//! An NTSC A500 rev 6A's picture drawn late, or on a second thread, must match
//! one drawn every tick, in anything a program, a saved state or the picture
//! can tell.

#[allow(dead_code)]
mod support;
type Machine = common_commodore_amiga_ocs::OcsCore<support::FatNtsc>;

#[path = "../../common-commodore-amiga/test-support/random_display.rs"]
mod random_display;
use random_display::{
    busy_rom, collision_reading_rom, thread_matches_every_tick, waiting_matches_every_tick,
};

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

#[test]
fn a_waiting_display_matches_one_drawn_every_tick() {
    waiting_matches_every_tick();
}
