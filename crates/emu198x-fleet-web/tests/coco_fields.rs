//! The browser presents one completed NTSC CoCo field per step.

use emu198x_fleet_web::Fleet;

#[test]
fn coco_steps_follow_the_video_field() {
    // An idle 6809 at the normal SAM rate. Put a branch to itself at the
    // start of the BASIC ROM and point the reset vector there.
    let mut rom = vec![0; 8192];
    rom[..2].copy_from_slice(&[0x20, 0xfe]);
    rom[8190..].copy_from_slice(&[0xa0, 0x00]);

    for variant in ["coco1", "coco2"] {
        let mut fleet = Fleet::new("tandy-coco", variant).expect("compiled variant");
        fleet
            .firmware("coco-color-basic-rom", &rom)
            .expect("synthetic ROM");
        fleet.boot().expect("boot");
        let field_ticks = 57 * 262;
        for fields in 1..=4 {
            fleet.step().expect("complete field");
            assert_eq!(
                fleet.query("session.time").expect("machine time"),
                (fields * field_ticks).to_string(),
                "{variant}, field {fields}"
            );
            assert_eq!(
                (
                    fleet.width().expect("width"),
                    fleet.height().expect("height")
                ),
                (744, 262),
                "{variant}, field {fields}"
            );
            assert_eq!(fleet.pixels().expect("field pixels").len(), 744 * 262 * 4);
        }
    }
}
