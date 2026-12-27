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
    busy_rom, collision_reading_rom, thread_matches_every_tick, waiting_matches_every_tick,
};

#[test]
fn a_waiting_display_matches_one_drawn_every_tick() {
    waiting_matches_every_tick();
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
