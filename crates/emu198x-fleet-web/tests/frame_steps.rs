//! One browser step runs one frame, on machines whose frames vary in length.
//!
//! An NTSC Amiga or Super Nintendo frame can be slightly shorter than the
//! nominal one. A step that ran to a nominal frame's end would find it had
//! not arrived and run a second frame, so the machine ran at double speed.

use emu198x_fleet_web::{Fleet, catalogue};

const STEPS: u32 = 12;

/// How many nominal frames `STEPS` steps take, by the machine's own time,
/// which counts at `clock_hz`.
fn frames_run(fleet: &mut Fleet, clock_hz: f64) -> f64 {
    let time = |fleet: &Fleet| {
        fleet
            .query("session.time")
            .expect("machine time")
            .parse::<f64>()
            .expect("a number of clocks")
    };
    fleet.step().expect("the frame the machine starts in");
    let start = time(fleet);
    for _ in 0..STEPS {
        fleet.step().expect("a frame");
    }
    let nominal = fleet.frame_ms().expect("frame length") * clock_hz / 1000.0;
    (time(fleet) - start) / nominal
}

fn variants(family: &str) -> Vec<String> {
    let ids: Vec<_> = catalogue()
        .into_iter()
        .filter(|profile| profile["family"] == family)
        .map(|profile| profile["id"].as_str().expect("an id").to_owned())
        .collect();
    assert!(!ids.is_empty(), "{family} is compiled in");
    ids
}

#[test]
fn an_amiga_step_is_one_frame() {
    for variant in variants("commodore-amiga") {
        let mut fleet = Fleet::new("commodore-amiga", &variant).expect("compiled variant");
        let (id, size) = if variant.starts_with("a1000") {
            ("commodore-amiga-a1000-bootstrap-rom", 64 * 1024)
        } else {
            ("commodore-amiga-kickstart-rom", 512 * 1024)
        };
        fleet.firmware(id, &vec![0; size]).expect("synthetic ROM");
        fleet.boot().expect("boot");
        let clock = if variant.ends_with("-ntsc") {
            7_159_090.0
        } else {
            7_093_790.0
        };
        let frames = frames_run(&mut fleet, clock);
        assert!(
            (frames - f64::from(STEPS)).abs() < 0.1,
            "{variant}: {frames} frames"
        );
    }
}

#[test]
fn a_super_nintendo_step_is_one_frame() {
    for variant in variants("nintendo-snes") {
        let mut fleet = Fleet::new("nintendo-snes", &variant).expect("compiled variant");
        fleet
            .load("cartridge-1", &[0; 32 * 1024])
            .expect("synthetic cartridge");
        fleet.boot().expect("boot");
        let clock = if variant == "snes-pal" {
            21_281_370.0
        } else {
            21_477_272.0
        };
        let frames = frames_run(&mut fleet, clock);
        assert!(
            (frames - f64::from(STEPS)).abs() < 0.1,
            "{variant}: {frames} frames"
        );
    }
}
