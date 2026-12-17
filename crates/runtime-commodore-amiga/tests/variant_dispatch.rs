//! The variant enum must forward every `MachineCore` method it is asked for.
//!
//! `AmigaRuntimeKind` dispatches to one of three chip stacks by hand, method
//! by method. Most of the trait has no default, so a forgotten method fails to
//! compile — but the ones with defaults do not. `display` was missed for
//! exactly that reason: the enum compiled, answered `None`, and the Amiga
//! reported no display at all while its inner runtimes each stated one. The
//! harness then fell back to square pixels on a machine whose pixels are not.
//!
//! Found by the #1054 audit, which read `session.display.kind` across the
//! fleet and got null for one machine out of thirty.

use emu198x_shell::MachineCore;
use emu198x_shell::display::Display;
use runtime_commodore_amiga::{AmigaLiveAccess, AmigaRuntimeKind, Model};

/// One model per chip stack — the three arms the enum dispatches over.
const ONE_PER_STACK: [Model; 3] = [Model::A500OcsPal, Model::A600EcsPal, Model::A1200AgaPal];

#[test]
fn every_chip_stack_states_its_display_through_the_variant_enum() {
    for model in ONE_PER_STACK {
        let runtime = AmigaRuntimeKind::blank(model);

        let display = runtime
            .display()
            .unwrap_or_else(|| panic!("{model:?} states no display through the variant enum"));

        // A television specifically, and with usable numbers: the failure this
        // guards against answers `None`, but a half-forwarded one could answer
        // a default-constructed television that divides by zero downstream.
        let Display::Television {
            pixel_clock_hz,
            lines_per_tv_height,
            ..
        } = display
        else {
            panic!("{model:?} drives a television, not {display:?}");
        };
        assert!(
            pixel_clock_hz > 0.0 && lines_per_tv_height > 0.0,
            "{model:?} states an unusable raster: {pixel_clock_hz} Hz over {lines_per_tv_height} lines"
        );
    }
}

/// The standard display, HSTART $81 to HSTOP $1C1, has as much border on its
/// left as on its right in what a window and a recording show.
#[test]
fn every_chip_stack_centres_the_standard_display() {
    // The framebuffer starts at colour clock $2C, two lores pixels a clock.
    const FIRST: u32 = 0x81 - 0x2C * 2;
    const END: u32 = 0x1C1 - 0x2C * 2;
    for model in ONE_PER_STACK {
        let runtime = AmigaRuntimeKind::blank(model);
        let (width, height) = runtime.framebuffer_dims();
        let area = runtime
            .picture_area()
            .unwrap_or_else(|| panic!("{model:?} states no picture area"));
        assert_eq!(area.within(width, height), area, "{model:?} must fit");

        let samples = width / 384;
        assert_eq!(area.x % samples, 0);
        let left = FIRST * samples - area.x;
        let right = area.x + area.width - END * samples;
        assert_eq!(left, right, "{model:?}");
        assert_eq!((area.y, area.height), (0, height), "{model:?}");
    }
}
