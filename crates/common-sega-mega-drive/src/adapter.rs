//! Adapters that give the console more than two pads.
//!
//! # Team Player
//!
//! Sega's adapter (also sold as the Sega Tap) has four sockets, A to D, and
//! plugs into one port. This models its switch at MULTI; at A to D it only
//! passes that socket through. The console drives TH and TR, and the adapter
//! answers with a nibble on the four direction lines, and with TL, which
//! follows TR to say the nibble is there:
//!
//! - TH high: idle. Right and Left read low, Down and Up high, which with the
//!   next step gives the identity a game looks for (7). TL follows TR here
//!   too: *Gauntlet IV* waits for that as it starts.
//! - TH low: all four lines read high. Then each change of TR brings the next
//!   nibble.
//! - The nibbles are two zeros; what is in A, B, C and D (0 a three-button
//!   pad, 1 a six-button pad, 2 a mouse, 15 nothing); then each pad's buttons
//!   in turn, active low: `Right Left Down Up`, `Start A C B` and, for six
//!   buttons, `Mode X Y Z`. An empty socket sends none.
//!
//! The handshake, the socket codes and the switch are in Sega's patent US
//! 5607157 (Nagashima, filed 1994). The identity, the button order and the
//! levels while idle come from the drivers in *Columns III* (1993) and
//! *Gauntlet IV* (1993). No game checked cares about the two zeros or what
//! follows the last button, which reads 15 here; neither is confirmed.
//!
//! # 4 Way Play
//!
//! Electronic Arts' adapter plugs into both ports. Port 2's TH, TR and TL
//! lines, bits 6 to 4, pick a pad, 0 to 3, which then answers on port 1 as if
//! plugged in there. A game finds the adapter by picking 7: Down and Up on
//! port 1 then read low together. This comes from the drivers in *NHL '94*,
//! *General Chaos* (both 1993) and *Mega Bomberman* (1994). What the other
//! lines read at 7, and anything at 4 to 6, is not known; they read high here.

use serde::{Deserialize, Serialize};

use crate::io::{Buttons, Device, Port};

/// What is plugged into the controller ports.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum InputDevices {
    /// A pad in each port.
    #[default]
    Controllers,
    /// A pad in port 1, and a Team Player with four pads in port 2, where
    /// Sega's patent has it and *Columns III* and *Mega Q* look for it.
    TeamPlayer,
    /// A Team Player with four pads in port 1, and a pad in port 2.
    TeamPlayerPort1,
    /// A 4 Way Play with four pads.
    FourWayPlay,
}

/// An adapter and the four pads in it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Adapter {
    kind: Kind,
    pub pads: [Port; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Kind {
    /// `port` is 0 or 1. `step` counts the changes of TR since TH fell.
    TeamPlayer {
        port: u8,
        step: u8,
        th: bool,
        tr: bool,
    },
    FourWayPlay {
        selected: u8,
    },
}

const TH: u8 = 0x40;
const TR: u8 = 0x20;
const TL: u8 = 0x10;

impl Adapter {
    /// The adapter `devices` names, with four six-button pads in it.
    #[must_use]
    pub fn new(devices: InputDevices) -> Option<Self> {
        let team_player = |port| Kind::TeamPlayer {
            port,
            step: 0,
            th: true,
            tr: true,
        };
        let kind = match devices {
            InputDevices::Controllers => return None,
            InputDevices::TeamPlayerPort1 => team_player(0),
            InputDevices::TeamPlayer => team_player(1),
            InputDevices::FourWayPlay => Kind::FourWayPlay { selected: 7 },
        };
        Some(Self {
            kind,
            pads: std::array::from_fn(|_| Port::new(Device::SixButton)),
        })
    }

    #[must_use]
    pub fn devices(&self) -> InputDevices {
        match self.kind {
            Kind::TeamPlayer { port: 0, .. } => InputDevices::TeamPlayerPort1,
            Kind::TeamPlayer { .. } => InputDevices::TeamPlayer,
            Kind::FourWayPlay { .. } => InputDevices::FourWayPlay,
        }
    }

    /// The pad a player holds, or the console port it is in.
    pub(crate) fn player(&self, player: usize) -> Player {
        match (self.kind, player) {
            (Kind::TeamPlayer { port: 1, .. }, 0) => Player::Port(0),
            (Kind::TeamPlayer { port: 1, .. }, 1..=4) => Player::Pad(player - 1),
            (_, 0..=3) => Player::Pad(player),
            (Kind::TeamPlayer { .. }, 4) => Player::Port(1),
            _ => Player::Nobody,
        }
    }

    pub(crate) fn power_up(&mut self) {
        for pad in &mut self.pads {
            pad.power_up();
        }
    }

    pub(crate) fn tick(&mut self, mclks: u32) {
        if let Kind::FourWayPlay { .. } = self.kind {
            for pad in &mut self.pads {
                pad.tick(mclks);
            }
        }
    }

    /// The console changed a data or control register.
    pub(crate) fn ports_written(&mut self, ports: &[Port; 3]) {
        match &mut self.kind {
            Kind::TeamPlayer { port, step, th, tr } => {
                let lines = ports[usize::from(*port)].driven_lines();
                let (new_th, new_tr) = (lines & TH != 0, lines & TR != 0);
                if new_th || *th {
                    *step = 0;
                } else if new_tr != *tr {
                    *step = step.saturating_add(1);
                }
                (*th, *tr) = (new_th, new_tr);
            }
            Kind::FourWayPlay { selected } => {
                let now = ports[1].driven_lines() >> 4 & 7;
                if now != *selected {
                    if let Some(pad) = self.pads.get_mut(usize::from(*selected)) {
                        // Its TH line goes back to the pull-up.
                        pad.write_control(0);
                    }
                    *selected = now;
                }
                if let Some(pad) = self.pads.get_mut(usize::from(now)) {
                    pad.follow(&ports[0]);
                }
            }
        }
    }

    /// What the adapter puts on console port `port`'s lines, or `None` if a
    /// pad is plugged in there directly.
    pub(crate) fn lines(&self, port: usize) -> Option<u8> {
        match self.kind {
            Kind::TeamPlayer {
                port: own,
                step,
                th,
                tr,
            } => {
                if usize::from(own) != port {
                    return None;
                }
                let acknowledge = if tr { TL } else { 0 };
                let nibble = match (th, step) {
                    (true, _) => 0x3,
                    (false, 0) => 0xF,
                    (false, _) => self.nibble(usize::from(step) - 1),
                };
                Some(TH | TR | acknowledge | nibble)
            }
            Kind::FourWayPlay { selected } => match port {
                0 => Some(match self.pads.get(usize::from(selected)) {
                    Some(pad) => pad.pad_lines(),
                    None if selected == 7 => 0x7C,
                    None => 0x7F,
                }),
                1 => Some(0x7F),
                _ => None,
            },
        }
    }

    /// The Team Player's `index`th nibble after TH falls.
    fn nibble(&self, index: usize) -> u8 {
        let codes = self.pads.iter().map(|pad| match pad.device {
            Device::ThreeButton => 0,
            Device::SixButton => 1,
            Device::None => 0xF,
        });
        let buttons = self.pads.iter().flat_map(|pad| {
            let sent = match pad.device {
                Device::None => 0,
                Device::ThreeButton => 2,
                Device::SixButton => 3,
            };
            nibbles(pad.buttons).into_iter().take(sent)
        });
        [0, 0]
            .into_iter()
            .chain(codes)
            .chain(buttons)
            .nth(index)
            .unwrap_or(0xF)
    }
}

/// Where a player's pad is.
pub(crate) enum Player {
    Port(usize),
    Pad(usize),
    Nobody,
}

/// A pad's buttons as the Team Player sends them, active low.
fn nibbles(b: Buttons) -> [u8; 3] {
    [
        [b.right, b.left, b.down, b.up],
        [b.start, b.a, b.c, b.b],
        [b.mode, b.x, b.y, b.z],
    ]
    .map(|bits| {
        bits.into_iter()
            .fold(0, |nibble, pressed| nibble << 1 | u8::from(!pressed))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A console with an adapter in, driven through its port registers.
    struct Console {
        ports: [Port; 3],
        adapter: Adapter,
    }

    impl Console {
        fn new(devices: InputDevices) -> Self {
            Self {
                ports: std::array::from_fn(|_| Port::new(Device::None)),
                adapter: Adapter::new(devices).expect("an adapter"),
            }
        }

        fn data(&mut self, port: usize, value: u8) {
            self.ports[port].write_data(value);
            self.adapter.ports_written(&self.ports);
        }

        fn control(&mut self, port: usize, value: u8) {
            self.ports[port].write_control(value);
            self.adapter.ports_written(&self.ports);
        }

        fn read(&self, port: usize) -> u8 {
            self.ports[port].read_lines(self.adapter.lines(port).expect("the adapter's port"))
        }

        /// Read `count` nibbles as the games do, checking each acknowledge.
        fn nibbles(&mut self, port: usize, count: usize) -> Vec<u8> {
            self.data(port, TR);
            self.control(port, TH | TR);
            assert_eq!(self.read(port) & TL, TL, "ready to start");
            let read = (0..count)
                .map(|i| {
                    let tr = if i % 2 == 0 { 0 } else { TR };
                    self.data(port, tr);
                    let lines = self.read(port);
                    assert_eq!(lines & TL != 0, tr != 0, "TL follows TR");
                    lines & 0xF
                })
                .collect();
            self.data(port, TH | TR);
            read
        }
    }

    #[test]
    fn a_team_player_gives_its_identity_in_the_port_it_is_in() {
        for (devices, port) in [
            (InputDevices::TeamPlayerPort1, 0),
            (InputDevices::TeamPlayer, 1),
        ] {
            let mut console = Console::new(devices);
            console.control(port, TH);
            let mut identity = 0;
            for data in [0x70, 0x30] {
                console.data(port, data);
                let lines = console.read(port);
                identity =
                    identity << 2 | u8::from(lines & 0xC != 0) << 1 | u8::from(lines & 0x3 != 0);
            }
            assert_eq!(identity, 7);
            assert!(console.adapter.lines(1 - port).is_none(), "a pad's port");
        }
    }

    #[test]
    fn a_team_player_acknowledges_while_idle() {
        let mut console = Console::new(InputDevices::TeamPlayer);
        console.data(1, TH);
        console.control(1, TH | TR);
        assert_eq!(console.read(1) & TL, 0);
        console.data(1, TH | TR);
        assert_eq!(console.read(1) & TL, TL);
    }

    #[test]
    fn a_team_player_sends_what_is_plugged_in_then_the_buttons() {
        let mut console = Console::new(InputDevices::TeamPlayer);
        let pads = &mut console.adapter.pads;
        pads[0].buttons.up = true;
        pads[0].buttons.start = true;
        pads[0].buttons.mode = true;
        pads[1].device = Device::ThreeButton;
        pads[1].buttons.right = true;
        pads[1].buttons.b = true;
        pads[2].device = Device::None;
        pads[2].buttons.a = true;
        pads[3].buttons.z = true;
        let expected = [
            0, 0, 1, 0, 0xF, 1, // the header, then A to D
            0b1110, 0b0111, 0b0111, // A
            0b0111, 0b1110, // B
            0b1111, 0b1111, 0b1110, // D
            0b1111, // nothing more
        ];
        assert_eq!(console.nibbles(1, expected.len()), expected);
        assert_eq!(console.nibbles(1, 6), expected[..6], "TH high starts again");
    }

    #[test]
    fn a_4_way_play_is_found_by_picking_pad_7() {
        let mut console = Console::new(InputDevices::FourWayPlay);
        console.control(1, 0x7F);
        console.data(1, 0x7C);
        assert_eq!(console.read(0) & 0x3, 0);
    }

    #[test]
    fn a_4_way_play_puts_the_picked_pad_on_port_1() {
        let mut console = Console::new(InputDevices::FourWayPlay);
        for (pad, set) in [
            (|b: &mut Buttons| b.up = true) as fn(&mut Buttons),
            |b| b.down = true,
            |b| b.left = true,
            |b| b.right = true,
        ]
        .into_iter()
        .enumerate()
        {
            set(&mut console.adapter.pads[pad].buttons);
        }
        console.control(1, 0x7F);
        console.data(0, TH);
        console.control(0, TH);
        for (pad, lines) in [0b1110, 0b1101, 0b1011, 0b0111].into_iter().enumerate() {
            console.data(1, (pad as u8) << 4 | 0xC);
            assert_eq!(console.read(0) & 0xF, lines, "pad {pad}");
        }
    }

    #[test]
    fn a_4_way_play_passes_on_a_six_button_pads_extra_buttons() {
        let mut console = Console::new(InputDevices::FourWayPlay);
        console.adapter.pads[2].buttons.x = true;
        console.control(1, 0x7F);
        console.data(0, TH);
        console.control(0, TH);
        console.data(1, 0x2C);
        for _ in 0..3 {
            console.data(0, 0);
            console.data(0, TH);
        }
        assert_eq!(console.read(0) & 0xF, 0b1011, "X");
        console.data(1, 0x3C);
        assert_eq!(console.read(0) & 0xF, 0xF, "another pad starts afresh");
    }
}
