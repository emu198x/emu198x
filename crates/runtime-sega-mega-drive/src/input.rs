//! Mega Drive pad input mapping.
//!
//! Each pad's buttons live on the machine's port as a [`Buttons`] set, so
//! an event changes one button and leaves the rest as they were. There is
//! no cache to keep, unlike the Master System's whole-byte ports: the
//! machine holds the state, and snapshots carry it.
//!
//! The four extra buttons of the six-button pad (X, Y, Z and Mode) reach
//! the port whatever is plugged in; a three-button pad never reports them.

use crate::machine::MegaDrive;
use common_sega_mega_drive::Buttons;
use emu198x_shell::InputEvent;

/// Apply one host input event to the machine's pads. Button events name a
/// player, 1 or 2, or up to 5 with an adapter; key events go to player 1.
/// Without an adapter a player's number is their port's.
pub(crate) fn apply_input_event(machine: &mut MegaDrive, event: &InputEvent) {
    let (port, name, pressed) = match event {
        InputEvent::Button {
            port,
            name,
            pressed,
        } => (*port, name.as_ref(), *pressed),
        InputEvent::Key { name, pressed } => (1, name.as_ref(), *pressed),
        _ => return,
    };
    let Some(index) = usize::from(port).checked_sub(1) else {
        return;
    };
    let Some(mut buttons) = machine.buttons(index) else {
        return;
    };
    if let Some(button) = button(&mut buttons, name) {
        *button = pressed;
        machine.set_buttons(index, buttons);
    }
}

/// The pad button `name` means. The face buttons sit in a row, A B C, so
/// a host pad's west, south and east buttons take them, and its north and
/// select buttons take X and Mode.
fn button<'a>(buttons: &'a mut Buttons, name: &str) -> Option<&'a mut bool> {
    Some(match name.to_ascii_lowercase().as_str() {
        "up" | "arrowup" => &mut buttons.up,
        "down" | "arrowdown" => &mut buttons.down,
        "left" | "arrowleft" => &mut buttons.left,
        "right" | "arrowright" => &mut buttons.right,
        "a" | "west" | "square" | "button1" | "fire" | "fire1" => &mut buttons.a,
        "b" | "south" | "cross" | "button2" | "fire2" => &mut buttons.b,
        "c" | "east" | "circle" | "button3" => &mut buttons.c,
        "start" | "enter" => &mut buttons.start,
        "x" | "north" | "triangle" => &mut buttons.x,
        "y" => &mut buttons.y,
        "z" => &mut buttons.z,
        "mode" | "select" => &mut buttons.mode,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::apply_input_event;
    use crate::{MegaDrive, Model};
    use common_sega_mega_drive::Buttons;
    use emu198x_shell::InputEvent;

    fn machine() -> MegaDrive {
        MegaDrive::new(vec![0; 0x400], Model::Genesis)
    }

    fn button(port: u8, name: &str, pressed: bool) -> InputEvent {
        InputEvent::Button {
            port,
            name: name.to_owned().into(),
            pressed,
        }
    }

    #[test]
    fn each_name_reaches_its_button_on_its_port() {
        let mut md = machine();
        for name in [
            "up", "west", "south", "east", "start", "x", "y", "z", "mode",
        ] {
            apply_input_event(&mut md, &button(2, name, true));
        }
        assert_eq!(
            md.ports()[1].buttons,
            Buttons {
                up: true,
                a: true,
                b: true,
                c: true,
                start: true,
                x: true,
                y: true,
                z: true,
                mode: true,
                ..Buttons::default()
            }
        );
        assert_eq!(md.ports()[0].buttons, Buttons::default());
    }

    /// A pad held with Mode as the console comes on answers as a three-button
    /// pad: a host holds it in the input it gives the first frame.
    #[test]
    fn mode_held_as_the_console_comes_on_leaves_a_three_button_pad() {
        use crate::{Device, MegaDriveRuntime};
        use emu198x_shell::{AudioCapture, HostIo, MachineCore, NullFrameSink, NullTraceSink};
        let first_frame = |held: &[InputEvent]| {
            let mut runtime = MegaDriveRuntime::blank(Model::Genesis);
            let mut rom = vec![0; 0x400];
            rom[..4].copy_from_slice(&0x00ff_fe00u32.to_be_bytes());
            rom[4..8].copy_from_slice(&0x200u32.to_be_bytes());
            rom[0x200..0x202].copy_from_slice(&0x60feu16.to_be_bytes()); // bra.s to itself
            runtime.insert_mega_drive_cartridge(rom);
            runtime
                .run_frame(&mut HostIo {
                    input_events: held,
                    frame_sink: &mut NullFrameSink,
                    audio_sink: &mut AudioCapture::default(),
                    trace_sink: &mut NullTraceSink,
                })
                .expect("first frame");
            let ports = runtime.machine().expect("machine").ports();
            [ports[0].device, ports[1].device]
        };
        assert_eq!(first_frame(&[]), [Device::SixButton, Device::SixButton]);
        assert_eq!(
            first_frame(&[button(1, "mode", true)]),
            [Device::ThreeButton, Device::SixButton]
        );
    }

    #[test]
    fn a_release_clears_only_its_own_button() {
        let mut md = machine();
        apply_input_event(&mut md, &button(1, "a", true));
        apply_input_event(&mut md, &button(1, "left", true));
        apply_input_event(&mut md, &button(1, "a", false));
        assert!(md.ports()[0].buttons.left);
        assert!(!md.ports()[0].buttons.a);
    }

    #[test]
    fn keys_go_to_port_1_and_unknown_names_and_ports_are_ignored() {
        let mut md = machine();
        apply_input_event(
            &mut md,
            &InputEvent::Key {
                name: "ArrowDown".to_owned().into(),
                pressed: true,
            },
        );
        apply_input_event(&mut md, &button(1, "turbo", true));
        apply_input_event(&mut md, &button(3, "a", true));
        apply_input_event(&mut md, &button(0, "a", true));
        assert_eq!(
            md.ports()[0].buttons,
            Buttons {
                down: true,
                ..Buttons::default()
            }
        );
        assert_eq!(md.ports()[1].buttons, Buttons::default());
    }
}
