//! Atari GTIA (George's Television Interface Adapter) emulator.
//!
//! Adapted from `Emu198x-Oldest/crates/atari-gtia` (port 2026-06-01) for
//! the Atari 5200 / 800XL / 130XE / XEGS family. Self-contained, no
//! external chip dependencies.
//!
//! The GTIA receives playfield pixel data from ANTIC and overlays
//! player/missile graphics to produce final ARGB32 video output.
//! Used in the Atari 5200 and 8-bit computer line (400/800/XL/XE).

pub mod palette;

use palette::{NTSC_PALETTE, PAL_PALETTE};
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// The **normal** playfield: 160 colour clocks, 320 pixels at hires.
///
/// Not the width GTIA composites. A narrow playfield is smaller than this and
/// a wide one is larger, and players and missiles reach either side of all
/// three — the line runs the width of the window, and this is one span within
/// it. Sizing the compositor to this constant is what clipped a wide playfield
/// (#1086); it survives because the window is still defined as this plus a
/// border either side.
pub const ACTIVE_WIDTH: u32 = 320;

/// Pixel clock of the NTSC part: twice the 3.579545 MHz colour clock, because
/// the hires modes put two pixels in each. Gives 6:7 pixels — taller than
/// they are wide, the Atari 8-bit's published ratio.
pub const NTSC_PIXEL_CLOCK_HZ: f64 = 7_159_090.0;

/// The same on PAL, from the 3.546894 MHz colour clock.
pub const PAL_PIXEL_CLOCK_HZ: f64 = 7_093_788.0;

/// Active playfield height in scan lines — ANTIC's maximum, the same on both
/// regions. What differs is how much field is left around it.
pub const ACTIVE_HEIGHT: u32 = 240;

/// Which television standard the chip is feeding.
///
/// GTIA renders the same 240 active lines either way; the region decides how
/// tall the field around them is, and so where the active window sits in it.
/// A single height cannot serve both — 288 lines on NTSC is a fifth more
/// raster than a set displays, and 240 on PAL is a sixth less.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GtiaRegion {
    /// 240 visible scan lines. ANTIC's 240 fill the field, leaving no border.
    Ntsc,
    /// 288 visible scan lines, so 48 of border around the active 240.
    Pal,
}

impl GtiaRegion {
    /// Scan lines a set displays, which is what the framebuffer holds.
    ///
    /// Per `knowledge/decisions/the-framebuffer-is-the-sets-window.md`.
    #[must_use]
    pub const fn framebuffer_height(self) -> u32 {
        match self {
            Self::Ntsc => 240,
            Self::Pal => 288,
        }
    }

    /// Scan lines of border above the active playfield.
    ///
    /// Halving what the field has left over is right on NTSC and a line or two
    /// out on PAL, and the difference is where vertical sync falls. The
    /// Altirra Hardware Reference Manual (ch. 6, "Vertical sync occurs over
    /// three scan lines. In NTSC, it occupies lines 251-253, and in PAL,
    /// 275-277") pins it, with ANTIC's display fixed at scan lines 8-247 in
    /// both regions.
    ///
    /// On NTSC that leaves exactly 22 lines outside the display — 251 to 261
    /// and 0 to 7 — and 262 less the 240 a set shows is exactly 22. The
    /// Atari's display *is* the NTSC field, so there is no border to place and
    /// nothing to get wrong.
    ///
    /// PAL moves sync 24 lines later and adds 50 to the frame, so 72 lines sit
    /// outside the display and a set hides only 24 of them. Blanking runs from
    /// about two and a half lines before the broad pulses to line 23 of the
    /// field, which puts the display 23 lines below the top of what a set
    /// shows. The same arithmetic on NTSC lands within a line of the zero that
    /// case reaches exactly, which is the check on it.
    #[must_use]
    pub const fn border_top(self) -> u32 {
        match self {
            Self::Ntsc => 0,
            Self::Pal => 23,
        }
    }

    /// Full GTIA picture between horizontal blanking edges, in hires pixels.
    ///
    /// Altirra's GTIA Render processes colour clocks [34, 222), in both
    /// television standards. Preserve this entire overscan range: a nominal
    /// television crop also discards pixels that participate in collisions.
    #[must_use]
    pub const fn framebuffer_width(self) -> u32 {
        376
    }

    /// Pixels between the hardware picture edge and the normal playfield.
    #[must_use]
    pub const fn border_left(self) -> u32 {
        (PF_LEFT_CC as u32) * 2 - 68
    }

    /// First picture pixel: colour clock 34, before the playfield at 48.
    #[must_use]
    pub const fn first_half_clock(self) -> u16 {
        68
    }
}

/// First visible colour clock in the normal playfield (160 clocks wide).
const PF_LEFT_CC: u16 = 48;

/// The colour clock every playfield width is centred on.
///
/// Altirra: "The first color clock just to the right of the center is at
/// `$80`." All three widths share it, so a wider playfield reaches further out
/// on both sides rather than starting further left.
const PF_CENTRE_CC: u16 = 128;

/// The colour clock a playfield of `width_cc` maps its first data pixel to.
const fn playfield_origin_cc(width_cc: u16) -> u16 {
    PF_CENTRE_CC - width_cc / 2
}

/// The colour clocks a playfield of `width_cc` actually reaches the screen at,
/// as a half-open range.
///
/// Not the same as where ANTIC maps it, and that is the whole point. Altirra's
/// GTIA chapter: narrow playfields "are displayed at color clocks `$40`-`$BF`",
/// normal "at `$30`-`$CF`", and wide are "mapped to positions `$20`-`$DF` (192
/// color clocks), but clipped to display only within `$2C`-`$DD` (178 color
/// clocks). The left edge is clipped by ANTIC by 10 color clocks, and displays
/// background color even in hires modes."
///
/// So a wide playfield loses 12 colour clocks off its left edge to ANTIC and
/// two off its right to horizontal blank — but the 178 that remain are 356
/// pixels, and the window holds 376. Clipping it to the normal playfield's 320
/// lost 36 more and shifted what was left, because the leftmost 320 data
/// pixels are not the 320 the hardware shows.
const fn playfield_display_cc(width_cc: u16) -> (u16, u16) {
    match width_cc {
        128 => (64, 192),
        192 => (44, 222),
        _ => (48, 208),
    }
}

/// Number of players.
const NUM_PLAYERS: usize = 4;

/// Number of missiles.
const NUM_MISSILES: usize = 4;

// ---------------------------------------------------------------------------
// ANTIC mode enum
// ---------------------------------------------------------------------------

/// ANTIC display mode, passed to GTIA so it knows how to interpret playfield
/// pixel data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AnticMode {
    /// Blank scan line (no playfield data).
    Blank,
    /// Mode 2 — 40-column text, 1.5 colour.
    Mode2,
    /// Mode 3 — 40-column text (descenders).
    Mode3,
    /// Mode 4 — 40-column multi-colour text.
    Mode4,
    /// Mode 5 — 40-column multi-colour text (double height).
    Mode5,
    /// Mode 6 — 20-column text, 5 colours.
    Mode6,
    /// Mode 7 — 20-column text, 5 colours (double height).
    Mode7,
    /// Mode 8 — 40-pixel wide, 4-colour graphics.
    Mode8,
    /// Mode 9 — 80-pixel wide, 2-colour graphics.
    Mode9,
    /// Mode A — 80-pixel wide, 4-colour graphics.
    ModeA,
    /// Mode B — 160-pixel wide, 2-colour graphics.
    ModeB,
    /// Mode C — 160-pixel wide, 2-colour (single scan-line height).
    ModeC,
    /// Mode D — 160-pixel wide, 4-colour (Graphics 7).
    ModeD,
    /// Mode E — 160-pixel wide, 4-colour (single height, Graphics 15).
    ModeE,
    /// Mode F — 320-pixel wide, 2-colour (Graphics 8, hires).
    ModeF,
}

impl AnticMode {
    /// Whether the mode sends two pixels per colour clock: modes 2, 3 and F.
    #[must_use]
    pub const fn is_hires(self) -> bool {
        matches!(self, Self::Mode2 | Self::Mode3 | Self::ModeF)
    }
}

// ---------------------------------------------------------------------------
// GTIA chip
// ---------------------------------------------------------------------------

/// Atari GTIA graphics chip.
#[derive(Serialize, Deserialize)]
pub struct Gtia {
    /// PAL register, read-only at `$D014`/`$C014`. Software reads it to
    /// find out which television standard it is running on: `$0F` for
    /// NTSC, `$01` for PAL (MAME `src/mame/atari/gtia.cpp:270`,
    /// `m_r.pal = is_ntsc() ? 0x0f : 0x01`).
    ///
    /// It is not decoration. Joust reads `$C014`, compares against `$0F`,
    /// and picks an all-zero palette when it does not match — a machine
    /// that answers neither value renders the whole game black.
    pal: u8,

    // -- Colour registers --
    #[serde(deserialize_with = "deserialize_colours")]
    colpm: [u8; 4], // COLPM0-3: player/missile colours
    #[serde(deserialize_with = "deserialize_colours")]
    colpf: [u8; 4], // COLPF0-3: playfield colours
    #[serde(deserialize_with = "deserialize_colour")]
    colbk: u8, // COLBK: background

    // -- Player/missile position --
    hposp: [u8; 4], // HPOSPx: horizontal position of players
    hposm: [u8; 4], // HPOSMx: horizontal position of missiles

    // -- Player/missile size --
    sizep: [u8; 4], // SIZEPx: player size (bits 0-1)
    sizem: u8,      // SIZEM: missile sizes (2 bits each)

    // -- Player/missile graphics --
    grafp: [u8; 4], // GRAFPx: 8-bit player graphic patterns
    /// Last DMA bytes held back for objects whose VDELAY bit is set. In the
    /// two-line display GTIA latches a delayed object one line later, so the
    /// previous byte stays on screen for the extra line.
    #[serde(default)]
    vdelay_pending_grafp: [u8; 4],
    #[serde(default)]
    vdelay_pending_grafm: u8,
    grafm: u8, // GRAFM: 2-bit missile graphic patterns

    // Shift registers and divider phase persist independently of the graphics
    // latch, including across horizontal boundaries.
    sprite_position: [u8; 8],
    sprite_pattern: [u8; 8],
    sprite_size: [u8; 8],
    // (remaining colour clocks, register, value), in write order.
    register_writes: Vec<(u8, u8, u8)>,
    sprite_shift: [u8; 8],
    sprite_phase: [u8; 8],
    sprite_next_cc: u16,
    sprite_output: u8,

    // -- Control --
    prior: u8,  // PRIOR: priority and GTIA mode select
    vdelay: u8, // VDELAY: vertical delay
    gractl: u8, // GRACTL: graphics control

    // -- Collision registers (active-high bit flags) --
    m_pf: [u8; NUM_MISSILES], // M0PF-M3PF: missile-to-playfield
    p_pf: [u8; 4],            // P0PF-P3PF: player-to-playfield
    m_pl: [u8; NUM_MISSILES], // M0PL-M3PL: missile-to-player
    p_pl: [u8; 4],            // P0PL-P3PL: player-to-player

    // -- Trigger inputs --
    trig: [u8; 4], // TRIG0-TRIG3: 1=released, 0=pressed
    /// Triggers held at "pressed" by GRACTL bit 2. Latching is all-or-nothing
    /// across the four inputs and is released only by clearing that bit.
    #[serde(default)]
    trig_latched: [bool; 4],

    // -- Console --
    // CONSOL is split: writes drive an output latch (bit 3 = speaker), while
    // reads return the switch inputs. The OS pulses the speaker bit every VBI,
    // so a single shared byte would corrupt the switch read (and, on the XL,
    // make the OPTION switch look held — disabling BASIC).
    consol_out: u8,       // CONSOL write latch (output; bit 3 = speaker)
    console_switches: u8, // START/SELECT/OPTION inputs (active low, bits 0-2)

    // -- Per-scanline beam-compositing state --
    // The beam composites the active line left-to-right. `begin_scanline`
    // resets the line and `set_playfield` fills the playfield colour-register
    // *index* buffer once ANTIC has fetched the line, ahead of the beam
    // reaching it; `composite_playfield` then resolves those indices to
    // colours using the *live* colour registers as the beam reaches each
    // pixel, so a mid-line COLBK/COLPF write changes only the pixels drawn
    // after it.
    sl_vblank_line: bool, // normal vertical-blank region, even if AN2 overrides it
    sl_blanked: bool,     // ANTIC blanking, independent of framebuffer coverage
    sl_visible: bool,     // false when the line is off-screen
    sl_fb_offset: usize,  // framebuffer index of this line's first active pixel
    // Hires admission is latched at ANTIC cycle 16 and cleared by any later
    // GTIA-mode enable. PRIOR reaches this latch after two colour clocks;
    // this is separate from the colour/priority renderer's register path.
    hires_disabled: bool,
    hires_prior: u8,
    sl_mode: AnticMode,         // ANTIC mode for the line
    sl_pf_span: (usize, usize), // active-x [start, end) the playfield occupies
    sl_line_buf: Vec<u8>,       // per-pixel playfield colour-register indices, one per window pixel
    sl_x: usize,                // compositing cursor: next active-x to draw

    // -- Framebuffer --
    framebuffer: Vec<u32>,
    /// Width of that framebuffer, which the region decides.
    fb_width: u32,
    /// Scan lines of border above the active playfield, which the region also
    /// decides. Carried rather than re-derived from the height: the two
    /// borders are not equal on PAL, so halving the leftover would move the
    /// picture a line.
    fb_border_top: u32,
    /// The half colour clock framebuffer pixel 0 sits on, so a line position
    /// in the chip's own coordinates can be turned into a pixel.
    fb_first_half_clock: u16,
}

// Preserve the snapshot wire layout while normalizing colours saved by
// versions that retained bit zero. Mode 9's odd luminance is generated later.
fn deserialize_colours<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<[u8; 4], D::Error> {
    Ok(<[u8; 4]>::deserialize(deserializer)?.map(|colour| colour & 0xfe))
}

fn deserialize_colour<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u8, D::Error> {
    Ok(u8::deserialize(deserializer)? & 0xfe)
}

impl Gtia {
    /// Create a new GTIA in its power-on state, feeding `region`'s field.
    #[must_use]
    pub fn new(region: GtiaRegion) -> Self {
        Self {
            pal: match region {
                GtiaRegion::Ntsc => 0x0F,
                GtiaRegion::Pal => 0x01,
            },
            colpm: [0; 4],
            colpf: [0; 4],
            colbk: 0,
            hposp: [0; 4],
            hposm: [0; 4],
            sizep: [0; 4],
            sizem: 0,
            grafp: [0; 4],
            vdelay_pending_grafp: [0; 4],
            vdelay_pending_grafm: 0,
            grafm: 0,
            sprite_position: [0; 8],
            sprite_pattern: [0; 8],
            sprite_size: [0; 8],
            register_writes: Vec::new(),
            sprite_shift: [0; 8],
            sprite_phase: [0; 8],
            sprite_next_cc: 0,
            sprite_output: 0,
            prior: 0,
            vdelay: 0,
            gractl: 0,
            m_pf: [0; 4],
            p_pf: [0; 4],
            m_pl: [0; 4],
            p_pl: [0; 4],
            trig: [1; 4], // all released
            trig_latched: [false; 4],
            consol_out: 0x00,
            console_switches: 0x07, // all buttons released (active low)
            sl_vblank_line: true,
            sl_blanked: true,
            sl_visible: false,
            sl_fb_offset: 0,
            hires_disabled: false,
            hires_prior: 0,
            sl_mode: AnticMode::Blank,
            sl_pf_span: (0, 0),
            sl_line_buf: vec![0; region.framebuffer_width() as usize],
            sl_x: 0,
            framebuffer: vec![
                0xFF00_0000;
                (region.framebuffer_width() * region.framebuffer_height()) as usize
            ],
            fb_width: region.framebuffer_width(),
            fb_border_top: region.border_top(),
            fb_first_half_clock: region.first_half_clock(),
        }
    }

    // -----------------------------------------------------------------------
    // Register access
    // -----------------------------------------------------------------------

    /// Write a GTIA register. `addr` is masked to 5 bits ($00-$1F).
    pub fn write(&mut self, addr: u8, value: u8) {
        let reg = addr & 0x1F;
        if reg <= 0x11 {
            self.register_writes
                .push((if reg < 8 { 5 } else { 3 }, reg, value));
        }
        if reg == 0x1b {
            self.register_writes.push((2, reg, value));
        }
        match reg {
            0x00..=0x03 => self.hposp[(reg) as usize] = value,
            0x04..=0x07 => self.hposm[(reg - 0x04) as usize] = value,
            0x08..=0x0B => self.sizep[(reg - 0x08) as usize] = value,
            0x0C => self.sizem = value,
            0x0D..=0x10 => self.grafp[(reg - 0x0D) as usize] = value,
            0x11 => self.grafm = value,
            0x12..=0x15 => self.colpm[(reg - 0x12) as usize] = value & 0xfe,
            0x16..=0x19 => self.colpf[(reg - 0x16) as usize] = value & 0xfe,
            0x1A => self.colbk = value & 0xfe,
            0x1B => self.prior = value,
            0x1C => self.vdelay = value,
            0x1D => {
                self.gractl = value;
                // "all TRIG BITs 0 are latched when the button is pressed and
                // are only reset to one when BIT 2 of GRACTL is reset to zero"
                // — Mapping the Atari, TRIG0. Latching is all-or-nothing: the
                // book notes you cannot set it for individual triggers.
                if self.trigger_latching() {
                    for i in 0..NUM_PLAYERS {
                        if self.trig[i] == 0 {
                            self.trig_latched[i] = true;
                        }
                    }
                } else {
                    self.trig_latched = [false; 4];
                }
            }
            0x1E => {
                // HITCLR — clear all collision registers
                self.m_pf = [0; 4];
                self.p_pf = [0; 4];
                self.m_pl = [0; 4];
                self.p_pl = [0; 4];
            }
            0x1F => {
                // CONSOL output latch: asserted bits pull the read inputs
                // low. Bit 3 drives the speaker; the OS pulses it every VBI.
                self.consol_out = value & 0x0F;
            }
            _ => {}
        }
    }

    /// Accept a CPU write at the end of its two-colour-clock bus slot.
    /// Altirra's GTIAGetXClock/WriteByte delays use the slot's starting clock;
    /// both Atari machine loops have already composited those two clocks.
    /// Chip-level callers of `write` instead supply the current beam instant.
    pub fn write_from_cpu(&mut self, addr: u8, value: u8) {
        self.write(addr, value);
        if (addr & 0x1f <= 0x11 || addr & 0x1f == 0x1b)
            && let Some(write) = self.register_writes.last_mut()
        {
            write.0 = write.0.saturating_sub(2);
        }
    }

    /// Read a GTIA register. `addr` is masked to 5 bits ($00-$1F).
    #[must_use]
    pub fn read(&self, addr: u8) -> u8 {
        let reg = addr & 0x1F;
        match reg {
            // Collision registers
            0x00..=0x03 => self.m_pf[reg as usize],
            0x04..=0x07 => self.p_pf[(reg - 0x04) as usize],
            0x08..=0x0B => self.m_pl[(reg - 0x08) as usize],
            0x0C..=0x0F => self.p_pl[(reg - 0x0C) as usize],
            // Triggers
            0x10..=0x13 => {
                let i = (reg - 0x10) as usize;
                if self.trig_latched[i] {
                    0
                } else {
                    self.trig[i]
                }
            }
            // PAL register — which television standard this chip feeds.
            0x14 => self.pal,
            // Outputs pull the corresponding inputs low, including the
            // speaker line. Altirra ReadConsoleSwitches uses input & !output.
            0x1F => ((self.console_switches & 7) | 8) & !self.consol_out,
            // Unused register addresses drive $0F (Altirra ReadByte).
            _ => 0x0F,
        }
    }

    /// Current COLBK value (write-only register; debug accessor for
    /// tests and MCP-style chip inspection).
    #[must_use]
    pub const fn colbk_value(&self) -> u8 {
        self.colbk
    }
    /// Current COLPF[0..4] values (write-only; debug accessor).
    #[must_use]
    pub const fn colpf_values(&self) -> [u8; 4] {
        self.colpf
    }
    /// Current PRIOR value (write-only; debug accessor).
    #[must_use]
    pub const fn prior_value(&self) -> u8 {
        self.prior
    }
    /// Current COLPM[0..4] player/missile colours (write-only; debug accessor).
    #[must_use]
    pub const fn colpm_values(&self) -> [u8; 4] {
        self.colpm
    }
    /// Accept one line of player/missile DMA from ANTIC.
    ///
    /// GRACTL decides whether the DMA data reaches the graphics registers at
    /// all: bit 0 admits missiles, bit 1 admits players. With a bit clear the
    /// register keeps whatever the CPU last wrote, which is how software drives
    /// players with DMA switched off. Source: Master Memory Map (1982), GRACTL
    /// — "For Missile DMA, add 1. For Player DMA, add 2."
    ///
    /// VDELAY then shifts an object down one TV line, but only in the two-line
    /// display: "Used to give one-line resolution movement capability in the
    /// vertical positioning of an object when the two line resolution display
    /// is enabled" (Mapping the Atari, $D01C). Bits 4-7 are players 0-3, bits
    /// 0-3 missiles 0-3. A delayed object latches the previous line's byte and
    /// holds this one back, which is the shift.
    pub fn accept_pm_dma(&mut self, players: [u8; 4], missiles: u8, single_line: bool) {
        for (player, byte) in players.into_iter().enumerate() {
            self.accept_player_dma(player, byte, single_line);
        }
        self.accept_missile_dma(missiles, single_line);
    }

    /// Accept one player transfer without modifying the other player latches.
    pub fn accept_player_dma(&mut self, player: usize, incoming: u8, single_line: bool) {
        if player < NUM_PLAYERS && self.gractl & 2 != 0 {
            let delayed = !single_line && self.vdelay & (0x10 << player) != 0;
            self.grafp[player] = if delayed {
                self.vdelay_pending_grafp[player]
            } else {
                incoming
            };
            self.vdelay_pending_grafp[player] = incoming;
            self.register_writes
                .push((3, 0x0d + player as u8, self.grafp[player]));
        }
    }

    /// Accept a missile transfer without modifying player latches.
    pub fn accept_missile_dma(&mut self, missiles: u8, single_line: bool) {
        let delay = !single_line;
        if self.gractl & 0x01 != 0 {
            // GRAFM packs all four missiles, two bits each, so a delayed
            // missile takes its own pair from the held byte.
            let mut out = 0u8;
            for m in 0..4 {
                let mask = 0x03 << (m * 2);
                let delayed = delay && (self.vdelay & (1 << m)) != 0;
                let source = if delayed {
                    self.vdelay_pending_grafm
                } else {
                    missiles
                };
                out |= source & mask;
            }
            self.grafm = out;
            self.register_writes.push((3, 0x11, out));
            self.vdelay_pending_grafm = missiles;
        }
    }

    /// Current GRAFPx pattern (write-only; debug accessor).
    #[must_use]
    pub const fn grafp_value(&self, player: usize) -> u8 {
        self.grafp[player]
    }

    /// Current GRACTL value (write-only; debug accessor).
    #[must_use]
    pub const fn gractl_value(&self) -> u8 {
        self.gractl
    }
    /// Output latch driving external board wiring (distinct from CONSOL reads).
    #[must_use]
    pub const fn console_output(&self) -> u8 {
        self.consol_out
    }

    /// Current console-switch state (CONSOL read: START/SELECT/OPTION in bits
    /// 0-2, active low). Debug accessor.
    #[must_use]
    pub const fn console_switches(&self) -> u8 {
        self.console_switches
    }

    // -----------------------------------------------------------------------
    // Trigger inputs
    // -----------------------------------------------------------------------

    /// Set trigger input state. `index` 0-3, `pressed` true = button down.
    pub fn set_trigger(&mut self, index: u8, pressed: bool) {
        if (index as usize) < NUM_PLAYERS {
            self.trig[index as usize] = u8::from(!pressed);
            if pressed && self.trigger_latching() {
                self.trig_latched[index as usize] = true;
            }
        }
    }

    /// Whether GRACTL bit 2 is holding pressed triggers.
    const fn trigger_latching(&self) -> bool {
        self.gractl & 0x04 != 0
    }

    /// Set the console-switch inputs read via CONSOL ($D01F), bits 0-2 =
    /// START / SELECT / OPTION (active low: a clear bit means pressed). This
    /// is the read path; CPU writes to CONSOL drive the speaker latch only.
    pub fn set_console_switches(&mut self, switches: u8) {
        self.console_switches = switches & 0x07;
    }

    // -----------------------------------------------------------------------
    // Framebuffer access
    // -----------------------------------------------------------------------

    /// The ARGB32 framebuffer.
    #[must_use]
    pub fn framebuffer(&self) -> &[u32] {
        &self.framebuffer
    }

    /// Framebuffer width in pixels.
    #[must_use]
    pub const fn framebuffer_width(&self) -> u32 {
        self.fb_width
    }

    /// Framebuffer height in pixels.
    ///
    /// Read back off the buffer rather than stated a second time, so the
    /// height a caller sees is always the height that was allocated.
    #[must_use]
    pub fn framebuffer_height(&self) -> u32 {
        (self.framebuffer.len() / self.fb_width as usize) as u32
    }

    /// Scan lines of border above the active playfield, as the region placed
    /// it.
    #[must_use]
    pub const fn border_top(&self) -> u32 {
        self.fb_border_top
    }

    /// Pixels between the window's left edge and the **normal** playfield's,
    /// from the line width.
    ///
    /// A position, not a boundary: narrow playfields start to the right of it,
    /// wide ones and player/missile objects to the left. Compositing runs the
    /// full width of the window, so nothing is clipped to it.
    #[must_use]
    pub const fn border_left(&self) -> u32 {
        (self.fb_width - ACTIVE_WIDTH) / 2
    }

    // -----------------------------------------------------------------------
    // Rendering
    // -----------------------------------------------------------------------

    /// Fill the entire framebuffer with the current backdrop colour
    /// (COLBK / colour register 0). Called by the machine at frame start.
    ///
    /// This now only has to cover the scan lines GTIA never composites — the
    /// ones outside ANTIC's 240, which is PAL's vertical border. Within those
    /// 240 the beam composites the whole width of the window, side borders
    /// included, so a mid-line COLBK write splits the border on the same frame
    /// rather than the next. That is what an Atari raster bar in the border
    /// does, and it was not possible while compositing stopped at the normal
    /// playfield's edge (#1086).
    pub fn fill_border(&mut self) {
        let argb = self.colour_to_argb32(self.colbk);
        self.framebuffer.fill(argb);
    }

    /// Render one scan line from ANTIC playfield data.
    ///
    /// - `line`: scan line number (0-239 within the visible region)
    /// - `playfield`: pixel index values from ANTIC
    /// - `pf_width`: playfield width in colour clocks (128, 160, or 192)
    /// - `mode`: the ANTIC display mode, controls colour interpretation
    pub fn render_line(&mut self, line: u16, playfield: &[u8], pf_width: u16, mode: AnticMode) {
        self.begin_scanline(line);
        self.set_playfield(playfield, pf_width, mode);
        self.finish_scanline();
    }

    /// Start a new active scan line with no playfield: reset the compositing
    /// cursor and clear the line. Until [`set_playfield`](Self::set_playfield)
    /// arrives the line composites as border, which depends on nothing ANTIC
    /// fetches, so compositing can run from the line's left edge while ANTIC
    /// is still reading the playfield.
    pub fn begin_scanline(&mut self, line: u16) {
        self.expand_legacy_picture();
        self.sprite_next_cc = 0;
        self.sl_x = 0;
        self.sl_mode = AnticMode::Blank;
        self.sl_pf_span = (0, 0);
        self.sl_line_buf.fill(0);
        self.sl_vblank_line = line >= ACTIVE_HEIGHT as u16;
        self.sl_blanked = self.sl_vblank_line;
        let frame_lines = if self.fb_border_top == 0 { 262 } else { 312 };
        let row =
            (i32::from(line as i16) + self.border_top() as i32).rem_euclid(frame_lines) as usize;
        self.sl_visible = row < self.framebuffer.len() / self.fb_width as usize;
        self.sl_fb_offset = row * self.fb_width as usize;
    }

    /// ANTIC's blanking signal gates pixel and collision processing, independently
    /// of whether this scanline falls inside the selected framebuffer window.
    pub fn set_vertical_blank(&mut self, blanked: bool) {
        self.sl_blanked = blanked;
    }

    /// Give the current line its playfield: precompute the colour-register
    /// *index* buffer for the pixels the beam has yet to reach. The colours
    /// themselves are resolved later, per pixel, from the live registers (see
    /// `composite_playfield`) so mid-line register writes land at the beam.
    /// The cursor is left where it is, so this can be called partway through
    /// the line once ANTIC has fetched the data.
    pub fn set_playfield(&mut self, playfield: &[u8], pf_width: u16, mode: AnticMode) {
        self.sl_mode = mode;

        // Build the window-wide line of playfield colour-register indices.
        let mut line_buf = std::mem::take(&mut self.sl_line_buf);
        line_buf.fill(0);
        self.sl_pf_span = if mode == AnticMode::Blank {
            (0, 0)
        } else {
            self.fill_playfield_line(&mut line_buf, playfield, pf_width, mode)
        };
        self.sl_line_buf = line_buf;
    }

    /// Set the live ANTIC display gate without replacing already fetched pixels.
    pub fn set_playfield_window(&mut self, width: u16, mode: AnticMode) {
        self.sl_mode = mode;
        let (start, end) = playfield_display_cc(width);
        let first = self.fb_first_half_clock;
        self.sl_pf_span = (
            usize::from((start * 2).saturating_sub(first)).min(self.sl_line_buf.len()),
            usize::from((end * 2).saturating_sub(first)).min(self.sl_line_buf.len()),
        );
    }

    /// Accept a fetched pixel group ahead of the beam at its physical position.
    pub fn accept_playfield_sample(&mut self, clock: u16, pixels: &[u8], mode: AnticMode) {
        let scale = if mode.is_hires() { 1 } else { 2 };
        for (i, &pixel) in pixels.iter().enumerate() {
            for sub in 0..scale {
                let half_clock = usize::from(clock) * 2 + i * scale + sub;
                if let Some(x) = half_clock.checked_sub(usize::from(self.fb_first_half_clock))
                    && let Some(slot) = self.sl_line_buf.get_mut(x)
                {
                    *slot = pixel;
                }
            }
        }
    }

    /// Composite pixels from the cursor up to (but not including) active-x
    /// `end`, and advance the cursor. Each pixel resolves the playfield index
    /// and the player/missile coverage from the *live* registers at that pixel's
    /// beam colour-clock, applies the live PRIOR scheme, and records collisions
    /// — so mid-line colour, priority, HPOS/GRAFP and HITCLR writes all land at
    /// the beam. Calling with `end == ACTIVE_WIDTH` finishes the line; the
    /// beam-driven path calls it repeatedly with the beam position.
    pub fn composite_playfield(&mut self, end: usize) {
        self.expand_legacy_picture();
        let end = end.min(self.fb_width as usize);
        if self.sl_blanked {
            self.sl_x = end;
            return;
        }

        // Hi-res 1.5-colour modes (2, 3, and F): the playfield background is
        // COLPF2 and lit pixels take COLPF2's hue with COLPF1's luminance.
        // Anything outside the playfield is COLBK border.

        while self.sl_x < end {
            let x = self.sl_x;
            if self.sl_vblank_line && !(self.sl_pf_span.0..self.sl_pf_span.1).contains(&x) {
                self.sl_x += 1;
                continue;
            }
            let mut pf_col_idx = if (self.sl_pf_span.0..self.sl_pf_span.1).contains(&x) {
                self.sl_line_buf[x]
            } else {
                0
            };

            // Players/missiles at this pixel's beam colour-clock, from the
            // propagated sprite registers. Mid-line HPOS/GRAFP writes enter
            // the shifter only after their register delay has elapsed.
            let cc = (self.fb_first_half_clock + x as u16) / 2;
            let pm_bits = self.pm_bits_at_cc(cc);

            let hires = self.sl_mode.is_hires() && !self.hires_disabled;
            if self.sl_mode.is_hires()
                && self.hires_disabled
                && x >= self.sl_pf_span.0
                && x < self.sl_pf_span.1
            {
                pf_col_idx = self.an_at(cc) + 1;
            }
            let colour = match (self.prior >> 6) & 0x03 {
                0 => {
                    let in_pf = x >= self.sl_pf_span.0 && x < self.sl_pf_span.1;
                    let hires_pixel = hires && in_pf;
                    // PF2C is independent of PF2 priority: it is asserted if
                    // either serialized bit in this colour clock is lit.
                    let collision_field = if hires_pixel {
                        if self.an_at(cc) != 0 { 3 } else { 0 }
                    } else {
                        pf_col_idx
                    };
                    if pm_bits != 0 {
                        self.record_collisions(pm_bits, collision_field);
                    }

                    let playfield_colour = if hires_pixel {
                        Some(self.colpf[2])
                    } else if pf_col_idx != 0 {
                        Some(self.playfield_register(pf_col_idx))
                    } else {
                        None
                    };
                    let priority_field = if hires_pixel { 3 } else { pf_col_idx };
                    let colour = self
                        .priority_colour(pm_bits, priority_field, playfield_colour)
                        .unwrap_or(self.colbk);
                    // The hires bit bypasses priority, replacing luminance
                    // even when a player, missile or black conflict wins.
                    // Altirra RenderMode8 performs this after palette lookup.
                    if hires_pixel && pf_col_idx != 0 {
                        (colour & 0xf0) | (self.colpf[1] & 0x0f)
                    } else {
                        colour
                    }
                }
                gtia_mode => self.gtia_mode_colour(gtia_mode, cc, pm_bits),
            };

            if self.sl_visible {
                self.framebuffer[self.sl_fb_offset + x] = self.colour_to_argb32(colour);
            }
            self.sl_x += 1;
        }
    }

    /// The colour at colour clock `cc` in GTIA mode 9, 10 or 11 (`gtia_mode`
    /// 1, 2 or 3: PRIOR bits 6-7), with `pm_bits` the objects covering it.
    ///
    /// These modes read ANTIC's output two colour clocks at a time: the two
    /// AN values form a nibble, and the nibble is the pixel. The pairing is
    /// fixed to the line, not to the playfield, so a pixel is the two colour
    /// clocks from an even one — and it runs through the border and blank
    /// lines too, where AN is zero and the nibble is 0. Atari800 `antic.c`
    /// (`draw_an_gtia9`, `draw_an_gtia10`, `draw_an_gtia11`) and Altirra
    /// `gtiarenderer.cpp` (`RenderMode9`, `RenderMode10`, `RenderMode11`)
    /// agree on what each mode makes of the nibble:
    ///
    /// - Mode 9 turns the playfield off and ORs the nibble into COLBK as
    ///   luminance.
    /// - Mode 10 pairs one colour clock later than the others, so its
    ///   picture sits one clock to the right. Nibbles 0-3 put COLPM0-3 on
    ///   screen as if that player were there, so a real player in front of
    ///   it wins or overlaps by the usual rules but no collision registers;
    ///   4-7 and 12-15 are the playfield colours COLPF0-3 and collide as
    ///   playfield; 8-11 are COLBK.
    /// - Mode 11 turns the playfield off and ORs the nibble into COLBK as
    ///   hue; nibble 0 has no luminance at all, whatever COLBK says.
    ///
    /// Where the fifth player shows over a mode 9 or 11 pixel, the nibble is
    /// ORed into COLPF3 the same way; over a real player it is not.
    fn gtia_mode_colour(&mut self, gtia_mode: u8, cc: u16, pm_bits: u8) -> u8 {
        let pair = if gtia_mode == 2 {
            cc.wrapping_sub(1) & !1
        } else {
            cc & !1
        };
        let nibble = (self.an_at(pair) << 2) | self.an_at(pair.wrapping_add(1));

        if gtia_mode == 2 {
            let (pf_col_idx, base, as_player) = match nibble {
                0..=3 => (0, self.colpm[usize::from(nibble)], 1u8 << nibble),
                4..=7 | 12..=15 => {
                    let pf = nibble & 3;
                    (pf + 1, self.colpf[usize::from(pf)], 0)
                }
                _ => (0, self.colbk, 0),
            };
            if pm_bits != 0 {
                self.record_collisions(pm_bits, pf_col_idx);
            }
            let playfield_colour = (pf_col_idx != 0).then_some(base);
            return self
                .priority_colour(pm_bits | as_player, pf_col_idx, playfield_colour)
                .unwrap_or(base);
        }

        // Modes 9 and 11: no playfield, so only object collisions register,
        // and the nibble colours whatever the objects leave uncovered.
        if pm_bits != 0 {
            self.record_collisions(pm_bits, 0);
        }
        let shade = |register: u8| {
            if gtia_mode == 1 {
                register | nibble
            } else if nibble == 0 {
                register & 0xF0
            } else {
                register | (nibble << 4)
            }
        };
        let colour = self.priority_colour(pm_bits, 0, None).unwrap_or(self.colbk);
        // Altirra RenderMode9/11 gates nibble substitution on input player
        // signals, even if priority hides that player behind the fifth one.
        let players = if self.prior & 0x10 == 0 {
            (pm_bits & 15) | (pm_bits >> 4)
        } else {
            pm_bits & 15
        };
        if players == 0 { shade(colour) } else { colour }
    }

    /// ANTIC's AN0-1 output at colour clock `cc` for the current line, as
    /// GTIA's nibble logic sees it: the two hi-res bits of a hi-res mode,
    /// or the playfield number (PF0-3 as 0-3, background as 0) of any other.
    /// Zero outside the picture.
    fn an_at(&self, cc: u16) -> u8 {
        let Some(x) = (cc * 2).checked_sub(self.fb_first_half_clock) else {
            return 0;
        };
        let x = usize::from(x);
        if self.sl_mode.is_hires() {
            let bit = |x: usize| self.sl_line_buf.get(x).copied().unwrap_or(0) & 1;
            (bit(x) << 1) | bit(x + 1)
        } else {
            self.sl_line_buf
                .get(x)
                .copied()
                .unwrap_or(0)
                .saturating_sub(1)
        }
    }

    /// Object-bit mask for every player and missile covering colour-clock `cc`.
    fn pm_bits_at_cc(&mut self, cc: u16) -> u8 {
        self.advance_sprites_to(cc + 1);
        self.sprite_output
    }

    /// Advance the hardware shift registers once per colour clock. Output is
    /// sampled before the divider advances. Altirra SpriteState::Advance and
    /// GenerateSpriteImages provide the reference for phase-preserving size
    /// changes and retriggers; no image cache or host pixel coordinates enter it.
    fn advance_sprites_to(&mut self, end: u16) {
        while self.sprite_next_cc < end {
            let cc = self.sprite_next_cc;
            // ANTIC calls BeginScanline at cycle 16; Altirra GTIA Sync(-1)
            // flushes through X*2+2 before sampling PRIOR for hires admission.
            // Writes arriving at clock 34 follow that sample. Switching a
            // GTIA mode off later cannot restore hires until the next line.
            if cc == 34 {
                self.hires_disabled = self.hires_prior & 0xc0 != 0;
            }
            let mut pending = 0;
            while pending < self.register_writes.len() {
                let (delay, register, value) = self.register_writes[pending];
                if delay == 0 {
                    self.register_writes.remove(pending);
                    self.apply_delayed_register(register, value);
                } else {
                    self.register_writes[pending].0 -= 1;
                    pending += 1;
                }
            }
            self.sprite_output = 0;
            for i in 0..8 {
                let position = self.sprite_position[i];
                let pattern = self.sprite_pattern[i];
                let size = self.sprite_size[i];
                let mask = 1 << i;
                let shift = &mut self.sprite_shift[i];
                let phase = &mut self.sprite_phase[i];
                if cc == u16::from(position) {
                    if *phase != 0 {
                        *shift <<= 1;
                        *phase = 0;
                    }
                    *shift |= pattern;
                }
                if *shift & 0x80 != 0 {
                    self.sprite_output |= mask;
                }
                *phase = match size {
                    0 => 0,
                    1 => (*phase ^ 1) & 1,
                    2 => {
                        if matches!(*phase, 1 | 2) {
                            2
                        } else {
                            0
                        }
                    }
                    _ => phase.wrapping_add(1) & 3,
                };
                if *phase == 0 {
                    *shift <<= 1;
                }
            }
            self.sprite_next_cc += 1;
        }
    }

    fn apply_delayed_register(&mut self, register: u8, value: u8) {
        match register {
            0x1b => {
                self.hires_prior = value;
                if value & 0xc0 != 0 {
                    self.hires_disabled = true;
                }
            }
            0..=7 => self.sprite_position[usize::from(register)] = value,
            8..=11 => self.sprite_size[usize::from(register - 8)] = value & 3,
            12 => {
                for missile in 0..4 {
                    self.sprite_size[missile + 4] = (value >> (missile * 2)) & 3;
                }
            }
            13..=16 => self.sprite_pattern[usize::from(register - 13)] = value,
            17 => {
                for missile in 0..4 {
                    self.sprite_pattern[missile + 4] = ((value >> (missile * 2)) & 3) << 6;
                }
            }
            _ => {}
        }
    }

    /// Resolve GTIA's colour-enable signals, then OR the selected colours.
    ///
    /// PRIOR is a logic network, not a sort order: zero and combined settings
    /// can select several registers or none (black). Equations: Avery Lee,
    /// "Reverse engineering Atari 8-bit video", and Altirra's
    /// ATInitGTIAPriorityTables. Coverage is independent of colour values.
    fn priority_colour(
        &self,
        pm_bits: u8,
        pf_col_idx: u8,
        playfield_colour: Option<u8>,
    ) -> Option<u8> {
        let fifth = self.prior & 0x10 != 0 && pm_bits & 0xf0 != 0;
        let players = if self.prior & 0x10 == 0 {
            (pm_bits & 15) | (pm_bits >> 4)
        } else {
            pm_bits & 15
        };
        if players == 0 && !fifth && playfield_colour.is_none() {
            return None;
        }
        let p01 = players & 3 != 0;
        let p23 = players & 12 != 0;
        let pf01 = matches!(pf_col_idx, 1 | 2) && playfield_colour.is_some();
        let pf23 = matches!(pf_col_idx, 3 | 4) && playfield_colour.is_some() || fifth;
        let multi = self.prior & 0x20 != 0;

        let show01 = !(pf01 && self.prior & 0x0c != 0 || pf23 && self.prior & 0x04 != 0);
        let show23 = !(p01 || pf23 && self.prior & 0x06 != 0 || pf01 && self.prior & 0x01 == 0);
        let selected_players = [
            show01 && players & 1 != 0,
            show01 && players & 2 != 0 && (players & 1 == 0 || multi),
            show23 && players & 4 != 0,
            show23 && players & 8 != 0 && (players & 4 == 0 || multi),
        ];
        let show_pf23 = !(p23 && self.prior & 0x09 != 0 || p01 && self.prior & 0x04 == 0);
        let show_pf3 = (fifth || pf_col_idx == 4 && playfield_colour.is_some()) && show_pf23;
        let show_field = !show_pf3
            && if pf01 {
                !(p23 && self.prior & 1 != 0 || p01 && self.prior & 3 != 0)
            } else {
                pf_col_idx == 3 && show_pf23
            };

        let mut colour = if show_pf3 {
            if fifth {
                self.colpf[3]
            } else {
                playfield_colour.unwrap_or(0)
            }
        } else if show_field {
            playfield_colour.unwrap_or(0)
        } else {
            0
        };
        for (selected, value) in selected_players.into_iter().zip(self.colpm) {
            if selected {
                colour |= value;
            }
        }
        Some(colour)
    }

    /// Older snapshots carry their cropped geometry. Keep the serialized
    /// fields unchanged and expand that geometry on the first beam advance.
    /// Already-rendered pixels and the beam cursor retain their chip positions;
    /// absent historical pixels cannot be reconstructed from a snapshot.
    fn expand_legacy_picture(&mut self) {
        if !matches!(
            (self.fb_width, self.fb_first_half_clock),
            (374, 69) | (368, 72)
        ) {
            return;
        }
        let old_width = self.fb_width as usize;
        let width = GtiaRegion::Ntsc.framebuffer_width() as usize;
        let shift = usize::from(self.fb_first_half_clock - 68);
        let rows = self.framebuffer.len() / old_width;
        let mut picture = vec![self.colour_to_argb32(self.colbk); rows * width];
        for (old, new) in self
            .framebuffer
            .chunks_exact(old_width)
            .zip(picture.chunks_exact_mut(width))
        {
            new[shift..shift + old_width].copy_from_slice(old);
        }
        self.framebuffer = picture;
        let mut line = vec![0; width];
        line[shift..shift + old_width].copy_from_slice(&self.sl_line_buf);
        self.sl_line_buf = line;
        if self.sl_x != 0 {
            self.sl_x += shift;
        }
        if self.sl_pf_span != (0, 0) {
            self.sl_pf_span.0 += shift;
            self.sl_pf_span.1 += shift;
        }
        self.sl_fb_offset = self.sl_fb_offset / old_width * width;
        self.fb_width = width as u32;
        self.fb_first_half_clock = 68;
    }

    /// Composite the playfield up to the beam's current line colour-clock.
    ///
    /// `line_cc` is the beam position within the 228-colour-clock scan line
    /// (0 at the line's left edge). It is mapped to an active-x through the
    /// playfield's left margin (`PF_LEFT_CC`) — the same origin players use —
    /// so a colour-register write at a given beam cc recolours exactly the
    /// pixels from that cc onward. Left of the active window it draws nothing;
    /// past the right edge it finishes the line. The machine calls this every
    /// colour clock to drive beam-ordered compositing.
    pub fn composite_to_beam(&mut self, line_cc: u16) {
        self.expand_legacy_picture();
        let target = usize::from((line_cc * 2).saturating_sub(self.fb_first_half_clock))
            .min(self.fb_width as usize);
        self.composite_playfield(target);
        self.advance_sprites_to(if line_cc == 0 { 228 } else { line_cc });
    }

    /// Finish the scan line by compositing any remaining pixels to the right
    /// edge. Players/missiles and collisions are folded into
    /// `composite_playfield` at beam time (see `pm_at_cc`), so this just
    /// flushes the cursor — the machine calls it once the line completes.
    pub fn finish_scanline(&mut self) {
        self.expand_legacy_picture();
        self.composite_playfield(self.fb_width as usize);
        self.advance_sprites_to(228);
    }

    /// Fill the window-wide line buffer with playfield colour register indices.
    ///
    /// Returns the `[start, end)` framebuffer-x span that the playfield
    /// occupies, so the caller can tell in-playfield background from border.
    ///
    /// The span comes from the chip's line, not from the buffer's middle. Each
    /// width is centred on colour clock [`PF_CENTRE_CC`] and displayed over
    /// the range [`playfield_display_cc`] gives it; the window keeps whatever
    /// part of that it reaches. Centring the data in a fixed 320-pixel active
    /// area is what clipped a wide playfield to the normal one's width and
    /// shifted the part that survived (#1086).
    fn fill_playfield_line(
        &self,
        line_buf: &mut [u8],
        playfield: &[u8],
        pf_width: u16,
        mode: AnticMode,
    ) -> (usize, usize) {
        // Hi-res modes carry one data entry per half colour clock; the rest
        // carry one per colour clock and each covers two pixels.
        let hires = mode.is_hires();

        let first = self.fb_first_half_clock;
        let (display_start_cc, display_end_cc) = playfield_display_cc(pf_width);
        let origin_h = playfield_origin_cc(pf_width) * 2;

        let end = usize::from((display_end_cc * 2).saturating_sub(first)).min(line_buf.len());
        let start = usize::from((display_start_cc * 2).saturating_sub(first)).min(end);

        for (x, slot) in line_buf.iter_mut().enumerate().take(end).skip(start) {
            let offset = usize::from((first + x as u16).saturating_sub(origin_h));
            let index = if hires { offset } else { offset / 2 };
            if let Some(&pixel) = playfield.get(index) {
                *slot = pixel;
            }
        }

        (start, end)
    }

    /// Record collisions for a pixel covered by the players/missiles in
    /// `pm_bits`. `pf_idx` is the playfield colour-register index there (0 =
    /// background / no playfield). PM-to-playfield collisions only register
    /// where a playfield colour (1-4) is present; PM-to-PM collisions register
    /// wherever the objects overlap, **independent of the playfield** — the
    /// hardware compares the object signals directly, so two players collide
    /// over bare background too.
    fn record_collisions(&mut self, pm_bits: u8, pf_idx: u8) {
        // PM vs playfield — only where a playfield colour is present.
        if (1..=4).contains(&pf_idx) {
            let pf_bit = 1u8 << (pf_idx - 1);
            for (p, collisions) in self.p_pf.iter_mut().enumerate() {
                if pm_bits & (1 << p) != 0 {
                    *collisions |= pf_bit;
                }
            }
            for (m, collisions) in self.m_pf.iter_mut().enumerate() {
                if pm_bits & (1 << (m + 4)) != 0 {
                    *collisions |= pf_bit;
                }
            }
        }

        // Player-to-player collisions (independent of the playfield).
        for (p, collisions) in self.p_pl.iter_mut().enumerate() {
            if pm_bits & (1 << p) == 0 {
                continue;
            }
            for q in 0..NUM_PLAYERS {
                if p != q && pm_bits & (1 << q) != 0 {
                    *collisions |= 1 << q;
                }
            }
        }

        // Missile-to-player collisions (independent of the playfield).
        for (m, collisions) in self.m_pl.iter_mut().enumerate() {
            if pm_bits & (1 << (m + 4)) == 0 {
                continue;
            }
            for p in 0..NUM_PLAYERS {
                if pm_bits & (1 << p) != 0 {
                    *collisions |= 1 << p;
                }
            }
        }
    }

    /// The colour register a playfield index names: 1-4 are COLPF0-3,
    /// anything else the background.
    fn playfield_register(&self, pf_idx: u8) -> u8 {
        match pf_idx {
            1..=4 => self.colpf[usize::from(pf_idx - 1)],
            _ => self.colbk,
        }
    }
}

impl Gtia {
    /// Serialize the compact register-only state. This omits live beam and
    /// sprite-shifter state; machine snapshots use the full Serde representation.
    #[must_use]
    pub fn save_state(&self) -> Vec<u8> {
        let mut data = Vec::with_capacity(64);
        data.extend_from_slice(&self.colpm);
        data.extend_from_slice(&self.colpf);
        data.push(self.colbk);
        data.extend_from_slice(&self.hposp);
        data.extend_from_slice(&self.hposm);
        data.extend_from_slice(&self.sizep);
        data.push(self.sizem);
        data.extend_from_slice(&self.grafp);
        data.extend_from_slice(&self.vdelay_pending_grafp);
        data.push(self.vdelay_pending_grafm);
        data.push(self.grafm);
        data.push(self.prior);
        data.push(self.vdelay);
        data.push(self.gractl);
        data.extend_from_slice(&self.m_pf);
        data.extend_from_slice(&self.p_pf);
        data.extend_from_slice(&self.m_pl);
        data.extend_from_slice(&self.p_pl);
        data.extend_from_slice(&self.trig);
        for latched in self.trig_latched {
            data.push(u8::from(latched));
        }
        data.push(self.consol_out);
        data.push(self.console_switches);
        data
    }

    /// Restore compact registers immediately, discarding pending register writes.
    /// Live beam and shift-register state remain untouched.
    ///
    /// # Errors
    ///
    /// Returns an error if the data is too short.
    pub fn load_state(&mut self, data: &[u8]) -> Result<usize, String> {
        if data.len() < 61 {
            return Err("GTIA state truncated".into());
        }
        let mut p = 0;
        self.colpm.copy_from_slice(&data[p..p + 4]);
        p += 4;
        self.colpf.copy_from_slice(&data[p..p + 4]);
        p += 4;
        self.colbk = data[p] & 0xfe;
        for colour in self.colpm.iter_mut().chain(self.colpf.iter_mut()) {
            *colour &= 0xfe;
        }
        p += 1;
        self.hposp.copy_from_slice(&data[p..p + 4]);
        p += 4;
        self.hposm.copy_from_slice(&data[p..p + 4]);
        p += 4;
        self.sizep.copy_from_slice(&data[p..p + 4]);
        p += 4;
        self.sizem = data[p];
        p += 1;
        self.grafp.copy_from_slice(&data[p..p + 4]);
        p += 4;
        self.vdelay_pending_grafp.copy_from_slice(&data[p..p + 4]);
        p += 4;
        self.vdelay_pending_grafm = data[p];
        p += 1;
        self.grafm = data[p];
        p += 1;
        self.prior = data[p];
        p += 1;
        self.vdelay = data[p];
        p += 1;
        self.gractl = data[p];
        p += 1;
        self.m_pf.copy_from_slice(&data[p..p + 4]);
        p += 4;
        self.p_pf.copy_from_slice(&data[p..p + 4]);
        p += 4;
        self.m_pl.copy_from_slice(&data[p..p + 4]);
        p += 4;
        self.p_pl.copy_from_slice(&data[p..p + 4]);
        p += 4;
        self.trig.copy_from_slice(&data[p..p + 4]);
        p += 4;
        for i in 0..NUM_PLAYERS {
            self.trig_latched[i] = data[p + i] != 0;
        }
        p += 4;
        self.consol_out = data[p];
        p += 1;
        self.console_switches = data[p];
        p += 1;
        self.register_writes.clear();
        self.hires_prior = self.prior;
        self.hires_disabled = self.prior & 0xc0 != 0;
        for i in 0..4 {
            self.apply_delayed_register(i as u8, self.hposp[i]);
            self.apply_delayed_register(4 + i as u8, self.hposm[i]);
            self.apply_delayed_register(8 + i as u8, self.sizep[i]);
            self.apply_delayed_register(13 + i as u8, self.grafp[i]);
        }
        self.apply_delayed_register(12, self.sizem);
        self.apply_delayed_register(17, self.grafm);
        Ok(p)
    }
}

// No `Default`. There is no default television standard, and a chip that
// guessed one would size its framebuffer wrong for half the machines that use
// it — which is the bug this region parameter exists to fix.

impl Gtia {
    /// Convert an Atari colour register value to ARGB32 using the palette for
    /// the television standard reported by PAL ($D014).
    #[must_use]
    pub fn colour_to_argb32(&self, colour: u8) -> u32 {
        let palette = if self.pal == 0x01 {
            &PAL_PALETTE
        } else {
            &NTSC_PALETTE
        };
        palette[usize::from(colour)]
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    /// Software reads `$D014`/`$C014` to find out which television
    /// standard it is on. MAME: `m_r.pal = is_ntsc() ? 0x0f : 0x01`
    /// (`src/mame/atari/gtia.cpp:270`).
    ///
    /// Answering `$00` — neither value — made Joust load an all-zero
    /// palette and render the whole game black on an NTSC machine.
    #[test]
    fn opened_vertical_blank_collides_even_outside_framebuffer() {
        for region in [GtiaRegion::Ntsc, GtiaRegion::Pal] {
            for (open, position, expected) in [(false, 128, 0), (true, 128, 2), (true, 40, 0)] {
                let mut gtia = Gtia::new(region);
                gtia.write(0, position);
                gtia.write(1, position);
                gtia.write(13, 0xff);
                gtia.write(14, 0xff);
                let before = gtia.framebuffer.clone();
                gtia.begin_scanline(240);
                gtia.set_vertical_blank(!open);
                gtia.set_playfield(&[1; 320], 160, AnticMode::ModeF);
                gtia.composite_to_beam(100);
                let bytes = postcard::to_allocvec(&gtia).expect("opened blank snapshot");
                let mut restored: Gtia = postcard::from_bytes(&bytes).expect("restore");
                gtia.finish_scanline();
                restored.finish_scanline();
                assert_eq!(
                    postcard::to_allocvec(&gtia).expect("state"),
                    postcard::to_allocvec(&restored).expect("state")
                );
                assert_eq!(gtia.read(12) & 2, expected);
                if region == GtiaRegion::Ntsc {
                    assert_eq!(
                        gtia.framebuffer, before,
                        "off-window collisions must not overwrite another row"
                    );
                }
            }
        }
    }

    #[test]
    fn pal_register_reports_the_television_standard() {
        assert_eq!(Gtia::new(GtiaRegion::Ntsc).read(0x14), 0x0F, "NTSC");
        assert_eq!(Gtia::new(GtiaRegion::Pal).read(0x14), 0x01, "PAL");
    }

    #[test]
    fn colour_conversion_uses_the_television_standard_palette() {
        let ntsc = Gtia::new(GtiaRegion::Ntsc);
        let pal = Gtia::new(GtiaRegion::Pal);

        assert_eq!(ntsc.colour_to_argb32(0x20), 0xFF1C_0800);
        assert_eq!(pal.colour_to_argb32(0x20), 0xFF38_0000);
        assert_ne!(
            ntsc.colour_to_argb32(0x20),
            pal.colour_to_argb32(0x20),
            "PAL must not silently render through the NTSC table"
        );
    }

    /// GTIA has sixteen luminances, not the TIA's eight: the odd values
    /// mode 9 produces must each be their own shade.
    #[test]
    fn every_luminance_is_a_distinct_shade() {
        for gtia in [Gtia::new(GtiaRegion::Ntsc), Gtia::new(GtiaRegion::Pal)] {
            let shades: Vec<u32> = (0x20..0x30).map(|c| gtia.colour_to_argb32(c)).collect();
            let mut distinct = shades.clone();
            distinct.dedup();
            assert_eq!(distinct.len(), 16, "hue 2 luminances: {shades:08X?}");
            assert!(
                shades.windows(2).all(|w| w[0] < w[1]),
                "luminance climbs: {shades:08X?}"
            );
        }
    }

    /// The register is mirrored across GTIA's address space like every
    /// other one, so a read of `$C034` must answer too.
    #[test]
    fn pal_register_is_mirrored() {
        let gtia = Gtia::new(GtiaRegion::Ntsc);
        assert_eq!(gtia.read(0x34), 0x0F);
    }

    #[test]
    fn old_cropped_snapshots_expand_without_moving_the_beam() {
        for (region, old_width, old_first) in
            [(GtiaRegion::Ntsc, 374, 69), (GtiaRegion::Pal, 368, 72)]
        {
            let mut old = Gtia::new(region);
            old.fb_width = old_width;
            old.fb_first_half_clock = old_first;
            old.framebuffer = vec![0x12345678; (old_width * region.framebuffer_height()) as usize];
            old.sl_line_buf = vec![1; old_width as usize];
            old.sl_visible = true;
            old.sl_x = usize::from(200 - old_first);
            old.sl_pf_span = (30, 100);
            old.sl_fb_offset = old_width as usize * 10;
            let bytes = postcard::to_allocvec(&old).expect("old snapshot");
            let mut restored: Gtia = postcard::from_bytes(&bytes).expect("restore old layout");
            restored.composite_to_beam(100);
            assert_eq!(restored.framebuffer_width(), 376);
            assert_eq!(restored.fb_first_half_clock + restored.sl_x as u16, 200);
            assert_eq!(restored.sl_fb_offset, 3760);
            let shift = usize::from(old_first - 68);
            assert_eq!(restored.sl_pf_span, (30 + shift, 100 + shift));
            assert_eq!(restored.framebuffer[shift], 0x12345678);
            assert_eq!(restored.sl_line_buf[shift], 1);
            restored.begin_scanline(0);
            restored.write(0, 34);
            restored.write(1, 34);
            restored.write(0x0d, 0x80);
            restored.write(0x0e, 0x80);
            restored.composite_to_beam(35);
            assert_eq!(
                restored.read(12),
                2,
                "restored picture includes the left edge"
            );
        }
    }

    #[test]
    fn horizontal_blanking_does_not_record_collisions() {
        for region in [GtiaRegion::Ntsc, GtiaRegion::Pal] {
            for cc in [33, 222] {
                let mut gtia = Gtia::new(region);
                gtia.write(0, cc);
                gtia.write(1, cc);
                gtia.write(0x0d, 0x80);
                gtia.write(0x0e, 0x80);
                gtia.render_line(0, &[], 0, AnticMode::Blank);
                assert_eq!(gtia.read(12), 0, "{region:?} blanking cc={cc}");
            }
        }
    }

    #[test]
    fn missile_graphics_are_latched_until_shifted_out() {
        let mut gtia = Gtia::new(GtiaRegion::Ntsc);
        gtia.write(4, 60);
        gtia.write(0x11, 3);
        assert_eq!(gtia.pm_bits_at_cc(60), 0x10);
        gtia.write(0x11, 0);
        assert_eq!(gtia.pm_bits_at_cc(61), 0x10);
        assert_eq!(gtia.pm_bits_at_cc(62), 0);
    }

    #[test]
    fn size_two_holds_an_active_divider_until_size_changes() {
        let mut gtia = Gtia::new(GtiaRegion::Ntsc);
        gtia.write(0, 60);
        gtia.write(8, 3);
        gtia.write(0x0d, 0x80);
        gtia.pm_bits_at_cc(57);
        gtia.write(8, 2); // reaches SIZEP at 61, while the divider is at phase 1
        assert_eq!(gtia.pm_bits_at_cc(60), 1);
        for cc in 61..100 {
            assert_eq!(gtia.pm_bits_at_cc(cc), 1, "cc={cc}");
        }
        gtia.write(8, 0);
        for cc in 100..104 {
            assert_eq!(gtia.pm_bits_at_cc(cc), 1);
        }
        assert_eq!(gtia.pm_bits_at_cc(104), 0);
    }

    #[test]
    fn active_shifts_survive_a_blank_scanline_boundary() {
        let mut gtia = Gtia::new(GtiaRegion::Ntsc);
        gtia.write(0, 226);
        gtia.write(0x0d, 0xff);
        gtia.begin_scanline(u16::MAX); // outside the picture, still clocked
        gtia.finish_scanline();
        gtia.write(0x0d, 0);
        gtia.begin_scanline(0);
        for cc in 0..6 {
            assert_eq!(gtia.pm_bits_at_cc(cc), 1, "cc={cc}");
        }
        assert_eq!(gtia.pm_bits_at_cc(6), 0);
    }

    #[test]
    fn cpu_slot_and_beam_writes_share_the_hpos_deadline() {
        for position in [64, 65, 66] {
            let mut beam = Gtia::new(GtiaRegion::Ntsc);
            beam.write(0x0d, 0x80);
            beam.advance_sprites_to(60);
            let mut cpu = Gtia::new(GtiaRegion::Ntsc);
            cpu.write(0x0d, 0x80);
            cpu.advance_sprites_to(60);
            beam.write(0, position); // slot begins at 60: HPOS applies at 65
            cpu.advance_sprites_to(62);
            cpu.write_from_cpu(0, position); // same slot, completed
            for cc in 62..75 {
                let expected = u8::from(position >= 65 && cc == u16::from(position));
                assert_eq!(beam.pm_bits_at_cc(cc), expected, "beam cc={cc}");
                assert_eq!(cpu.pm_bits_at_cc(cc), expected, "CPU cc={cc}");
            }
        }
    }

    #[test]
    fn compact_register_restore_discards_pending_register_writes() {
        let mut gtia = Gtia::new(GtiaRegion::Ntsc);
        gtia.write(0, 60);
        gtia.write(0x0d, 0x80);
        let saved = gtia.save_state();
        gtia.write(0x0d, 0);
        gtia.load_state(&saved).expect("register state");
        assert!(gtia.register_writes.is_empty());
        assert_eq!(gtia.pm_bits_at_cc(60), 1);
    }

    #[test]
    fn snapshot_resumes_an_active_retriggered_player() {
        let mut original = Gtia::new(GtiaRegion::Ntsc);
        original.write(0, 60);
        original.write(0x08, 3);
        original.write(0x0d, 0x81);
        original.write(0x12, 0x0e);
        original.begin_scanline(0);
        original.composite_to_beam(63);
        original.write(0, 70);
        original.write(0x08, 1);
        let bytes = postcard::to_allocvec(&original).expect("active sprite snapshot");
        let mut restored: Gtia = postcard::from_bytes(&bytes).expect("restore active sprite");
        original.finish_scanline();
        restored.finish_scanline();
        assert_eq!(original.framebuffer(), restored.framebuffer());
        assert_eq!(
            postcard::to_allocvec(&original).expect("state"),
            postcard::to_allocvec(&restored).expect("state")
        );
    }

    #[test]
    fn changing_the_graphics_latch_does_not_erase_an_active_player() {
        let mut gtia = Gtia::new(GtiaRegion::Ntsc);
        gtia.write(0, 60);
        gtia.write(0x0d, 0xff);
        gtia.write(0x12, 0x0e);
        gtia.begin_scanline(0);
        gtia.composite_to_beam(62);
        gtia.write(0x0d, 0);
        gtia.composite_to_beam(68);
        for cc in 60..68 {
            let x = (cc * 2 - 68) as usize;
            assert_eq!(
                gtia.framebuffer()[x],
                gtia.colour_to_argb32(0x0e),
                "cc={cc}"
            );
        }
    }

    #[test]
    fn collisions_cover_both_hardware_edges_at_beam_time() {
        for region in [GtiaRegion::Ntsc, GtiaRegion::Pal] {
            for cc in [34, 221] {
                let mut gtia = Gtia::new(region);
                for player in 0..4 {
                    gtia.write(player, cc);
                    gtia.write(0x0d + player, 0x80);
                    gtia.write(4 + player, cc);
                }
                gtia.write(0x11, 0xaa);
                gtia.begin_scanline(0);
                gtia.composite_to_beam(u16::from(cc));
                assert_eq!(gtia.read(8), 0, "collision before beam arrival");
                gtia.composite_to_beam(u16::from(cc) + 1);
                for missile in 0..4 {
                    assert_eq!(gtia.read(8 + missile), 15, "{region:?} cc={cc}");
                }
                assert_eq!(gtia.read(12), 14);
                gtia.write(0x1e, 0);
                gtia.composite_to_beam(u16::from(cc) + 2);
                assert_eq!(gtia.read(8), 0, "HITCLR must not replay the edge");
            }
        }
    }

    #[test]
    fn each_region_holds_exactly_the_field_a_set_shows() {
        // 240 lines on NTSC, 288 on PAL — `Display::Television`'s
        // `lines_per_tv_height`, and the rule in
        // `the-framebuffer-is-the-sets-window.md`.
        //
        // This held one height for both. It was 288, which is right for PAL
        // and a fifth more raster than an NTSC set displays; the #1054 audit
        // read the NTSC profiles as 120%.
        for (region, field) in [(GtiaRegion::Ntsc, 240), (GtiaRegion::Pal, 288)] {
            let gtia = Gtia::new(region);
            assert_eq!(gtia.framebuffer_height(), field, "{region:?}");
            assert_eq!(
                gtia.framebuffer().len(),
                (region.framebuffer_width() * field) as usize,
                "{region:?} allocated a buffer of the wrong size"
            );
        }
    }

    #[test]
    fn the_active_playfield_fits_the_field_with_the_border_around_it() {
        // The border is what the field has left over once the active
        // playfield is placed, so it cannot be a constant: NTSC has nothing
        // left over. Adding a fixed 24 to a field that was already full is
        // how the old height reached 288.
        for region in [GtiaRegion::Ntsc, GtiaRegion::Pal] {
            assert!(
                region.border_top() + ACTIVE_HEIGHT <= region.framebuffer_height(),
                "{region:?} places the active playfield past the end of its field"
            );
        }
        assert_eq!(GtiaRegion::Ntsc.border_top(), 0);
        assert_eq!(GtiaRegion::Pal.border_top(), 23);
    }

    #[test]
    fn the_last_active_line_lands_inside_the_ntsc_field() {
        // The narrow field is the one that can overflow: ANTIC's last line
        // has to reach the last row of the buffer and no further.
        let mut gtia = Gtia::new(GtiaRegion::Ntsc);
        let playfield = vec![0u8; ACTIVE_WIDTH as usize];
        gtia.render_line(ACTIVE_HEIGHT as u16 - 1, &playfield, 160, AnticMode::Mode2);

        assert_eq!(
            gtia.framebuffer().len() / GtiaRegion::Ntsc.framebuffer_width() as usize,
            GtiaRegion::Ntsc.framebuffer_height() as usize
        );
    }

    use super::*;

    #[test]
    fn colour_registers_ignore_bit_zero_but_mode_9_retains_odd_luminance() {
        let mut gtia = Gtia::new(GtiaRegion::Pal);
        for register in 0x12..=0x1a {
            for value in 0..=255u8 {
                gtia.write(register, value);
                let stored = match register {
                    0x12..=0x15 => gtia.colpm[usize::from(register - 0x12)],
                    0x16..=0x19 => gtia.colpf[usize::from(register - 0x16)],
                    _ => gtia.colbk,
                };
                assert_eq!(stored, value & 0xfe);
            }
        }
        gtia.write(0x1a, 0x81);
        gtia.write(0x1b, 0x40);
        gtia.render_line(0, &[1; 320], 160, AnticMode::ModeF);
        let x = usize::from(120 - gtia.fb_first_half_clock);
        let base = GtiaRegion::Pal.border_top() as usize * gtia.fb_width as usize;
        assert_eq!(gtia.framebuffer()[base + x], gtia.colour_to_argb32(0x8f));
    }

    #[test]
    fn unused_registers_read_low_nibble_high() {
        let gtia = Gtia::new(GtiaRegion::Pal);
        for register in 0x15..=0x1e {
            assert_eq!(gtia.read(register), 0x0f);
            assert_eq!(gtia.read(register + 0x20), 0x0f);
        }
    }

    #[test]
    fn console_outputs_pull_read_inputs_low() {
        let mut gtia = Gtia::new(GtiaRegion::Pal);
        for switches in 0..8 {
            gtia.set_console_switches(switches);
            for output in 0..16 {
                gtia.write(0x1f, output);
                assert_eq!(gtia.read(0x1f), (switches | 8) & !output);
            }
        }
    }

    #[test]
    fn machine_snapshot_restore_normalizes_legacy_colour_bits() {
        let mut old = Gtia::new(GtiaRegion::Pal);
        old.colpm = [0xff; 4];
        old.colpf = [0x95; 4];
        old.colbk = 0x47;
        let bytes = postcard::to_allocvec(&old).expect("legacy snapshot");
        let restored: Gtia = postcard::from_bytes(&bytes).expect("restore legacy snapshot");
        assert_eq!(restored.colpm, [0xfe; 4]);
        assert_eq!(restored.colpf, [0x94; 4]);
        assert_eq!(restored.colbk, 0x46);
        assert_eq!(
            postcard::to_allocvec(&restored).expect("snapshot").len(),
            bytes.len()
        );
    }

    #[test]
    fn every_truncated_state_is_rejected_without_mutation() {
        let mut gtia = Gtia::new(GtiaRegion::Pal);
        gtia.write(0x12, 0x46);
        let before = gtia.save_state();
        assert_eq!(before.len(), 61);
        for length in 0..before.len() {
            assert!(
                gtia.load_state(&before[..length]).is_err(),
                "length={length}"
            );
            assert_eq!(gtia.save_state(), before);
        }
        assert_eq!(gtia.load_state(&before).expect("full state"), before.len());
        assert_eq!(gtia.save_state(), before);
        // Older snapshots may contain the previously retained unused bits.
        let mut legacy = before.clone();
        legacy[..9].fill(0xff);
        gtia.load_state(&legacy).expect("legacy colour values");
        assert_eq!(&gtia.save_state()[..9], &[0xfe; 9]);
    }

    #[test]
    fn colour_register_write_read() {
        let mut gtia = Gtia::new(GtiaRegion::Pal);
        // Write COLBK ($1A) and verify it's stored
        gtia.write(0x1A, 0x94);
        assert_eq!(gtia.colbk, 0x94);

        // Write COLPF0 ($16) and verify
        gtia.write(0x16, 0x28);
        assert_eq!(gtia.colpf[0], 0x28);

        // Write COLPM2 ($14) and verify
        gtia.write(0x14, 0x46);
        assert_eq!(gtia.colpm[2], 0x46);
    }

    #[test]
    fn mid_line_colbk_change_affects_only_later_pixels() {
        // The beam seam: compositing resolves colour indices to colours from
        // the *live* registers as the cursor advances. Writing COLBK between
        // two `composite_playfield` calls must recolour only the pixels drawn
        // after the write — the mechanism Phase 2 drives from the machine to
        // make rainbow / gradient kernels appear. A blank line is all index 0
        // (background), so every pixel takes COLBK.
        let mut gtia = Gtia::new(GtiaRegion::Pal);
        let width = GtiaRegion::Pal.framebuffer_width() as usize;
        gtia.write(0x1A, 0x0A); // COLBK = A
        gtia.begin_scanline(0);
        gtia.composite_playfield(width / 2); // left half at A
        gtia.write(0x1A, 0x0C); // COLBK = B
        gtia.composite_playfield(width); // right half at B

        let fb = gtia.framebuffer();
        let row = GtiaRegion::Pal.border_top() as usize * width;
        let colour_a = gtia.colour_to_argb32(0x0A);
        let colour_b = gtia.colour_to_argb32(0x0C);
        assert_ne!(colour_a, colour_b);
        // Pixel 10 is border, not playfield: the beam composites the whole
        // window now, so a mid-line COLBK write splits the border too — which
        // is what an Atari raster bar in the border actually does.
        assert_eq!(fb[row + 10], colour_a, "left border keeps the first COLBK");
        assert_eq!(
            fb[row + width / 2 - 1],
            colour_a,
            "last pixel before the seam"
        );
        assert_eq!(fb[row + width / 2], colour_b, "first pixel after the seam");
        assert_eq!(
            fb[row + width - 1],
            colour_b,
            "right edge takes the new COLBK"
        );
    }

    #[test]
    fn player_position_and_graphics() {
        let mut gtia = Gtia::new(GtiaRegion::Pal);
        // Place player 0 at HPOS=80, give it a solid 8-pixel pattern
        gtia.write(0x00, 80); // HPOSP0
        gtia.write(0x0D, 0xFF); // GRAFP0: all 8 bits set
        gtia.write(0x12, 0x38); // COLPM0: some colour

        // Render a blank line — player should appear
        let playfield = vec![0u8; 160];
        gtia.render_line(0, &playfield, 160, AnticMode::ModeD);

        // Player at HPOS=80, PF_LEFT_CC=48, so active-region x = (80-48)*2 = 64.
        // 8 pixels wide at normal size, each 1 cc = 2 fb pixels.
        // The active region starts at (GtiaRegion::Pal.border_left(), GtiaRegion::Pal.border_top()) within the
        // 384 x 288 TV-visible framebuffer.
        let fb = gtia.framebuffer();
        let active_start = GtiaRegion::Pal.border_top() as usize
            * GtiaRegion::Pal.framebuffer_width() as usize
            + GtiaRegion::Pal.border_left() as usize;
        let player_argb = gtia.colour_to_argb32(0x38);
        assert_eq!(fb[active_start + 64], player_argb);
        assert_eq!(fb[active_start + 65], player_argb);
    }

    #[test]
    fn player_multiplexes_within_a_scanline() {
        // Phase 3: players are evaluated per pixel from the *live* HPOS as the
        // beam advances, so rewriting HPOSP0 partway across the line draws the
        // same player object at two X positions — sprite multiplexing. The old
        // whole-line overlay sampled HPOS once (the final value), so the early
        // copy could not exist.
        let mut gtia = Gtia::new(GtiaRegion::Pal);
        gtia.write(0x0D, 0xFF); // GRAFP0: solid 8-pixel pattern
        gtia.write(0x12, 0x3A); // COLPM0: a visible colour
        // Blank line — no playfield, so any drawn pixel is the player.
        gtia.begin_scanline(0);

        gtia.write(0x00, 50); // HPOSP0 = 50 → covers cc 50..58 → active-x 4..20
        gtia.composite_playfield(40); // beam crosses the left copy with HPOS 50
        gtia.write(0x00, 180); // HPOSP0 = 180 → covers cc 180..188 → active-x 264..280
        gtia.composite_playfield(GtiaRegion::Pal.framebuffer_width() as usize); // right copy

        let fb = gtia.framebuffer();
        let base = GtiaRegion::Pal.border_top() as usize
            * GtiaRegion::Pal.framebuffer_width() as usize
            + GtiaRegion::Pal.border_left() as usize;
        let player_argb = gtia.colour_to_argb32(0x3A);
        let bg_argb = gtia.colour_to_argb32(0x00);
        // Left copy (HPOS 50): cc 52 → active-x 8.
        assert_eq!(fb[base + 8], player_argb, "left copy at the first HPOS");
        // Right copy (HPOS 180): cc 183 → active-x 270.
        assert_eq!(fb[base + 270], player_argb, "right copy at the second HPOS");
        // Between the two copies the player is absent (background shows).
        assert_eq!(fb[base + 140], bg_argb, "no player between the two copies");
    }

    #[test]
    fn collision_detection_player_playfield() {
        let mut gtia = Gtia::new(GtiaRegion::Pal);
        // Place player 0 at HPOS=60 (fb_x = (60-48)*2 = 24)
        gtia.write(0x00, 60); // HPOSP0
        gtia.write(0x0D, 0x80); // GRAFP0: leftmost bit only
        gtia.write(0x12, 0x0E); // COLPM0

        // Playfield with colour index 1 (COLPF0) at the overlap position
        let mut playfield = vec![0u8; 160];
        playfield[12] = 1; // pixel at position 12 → fb_x=24 (centred 160cc PF)

        gtia.render_line(0, &playfield, 160, AnticMode::ModeD);

        // P0PF should have bit 0 set (hit PF0)
        let p0pf = gtia.read(0x04);
        assert_ne!(p0pf & 0x01, 0, "Player 0 should collide with PF0");
    }

    #[test]
    fn players_collide_over_bare_background() {
        // Player-to-player collisions register wherever the objects overlap,
        // even over background with no playfield. The old overlay only recorded
        // collisions where playfield was present, so two players over bare
        // background never registered.
        let mut gtia = Gtia::new(GtiaRegion::Pal);
        // Players 0 and 1 both at HPOS=60 with a solid pattern → they overlap.
        gtia.write(0x00, 60); // HPOSP0
        gtia.write(0x01, 60); // HPOSP1
        gtia.write(0x0D, 0xFF); // GRAFP0
        gtia.write(0x0E, 0xFF); // GRAFP1
        gtia.write(0x12, 0x0E); // COLPM0
        gtia.write(0x13, 0x2A); // COLPM1

        // Blank line — no playfield anywhere.
        gtia.render_line(0, &[], 160, AnticMode::Blank);

        assert_ne!(gtia.read(0x0C) & 0x02, 0, "P0PL should record a hit on P1");
        assert_ne!(gtia.read(0x0D) & 0x01, 0, "P1PL should record a hit on P0");
    }

    #[test]
    fn collisions_accumulate_at_beam_time() {
        // Phase 3: collisions are recorded per pixel as the beam advances, not
        // in one pass at line end. So a collision is visible after compositing
        // only the left part of the line (the old whole-line overlay would read
        // zero until the line finished), and a mid-line HITCLR wipes only what
        // has been drawn so far — the next pixels re-accumulate it.
        let mut gtia = Gtia::new(GtiaRegion::Pal);
        gtia.write(0x00, 60); // HPOSP0 = 60 → active-x 24..
        gtia.write(0x08, 0x03); // SIZEP0 = quad → 8×4 = 32 cc wide (active-x 24..88)
        gtia.write(0x0D, 0xFF); // GRAFP0: solid
        gtia.write(0x12, 0x0E); // COLPM0: visible
        // Playfield (PF0) under the whole player span (fb-x 24..88 → bytes 12..44).
        let mut playfield = vec![0u8; 160];
        for b in playfield.iter_mut().take(44).skip(12) {
            *b = 1; // colour index 1 = COLPF0
        }
        gtia.begin_scanline(0);
        gtia.set_playfield(&playfield, 160, AnticMode::ModeD);

        // Cross the first colour clock of the overlap, independently of crop.
        gtia.composite_to_beam(61);
        assert_ne!(
            gtia.read(0x04) & 0x01,
            0,
            "collision already recorded mid-line (beam-time, not line-end)"
        );

        // HITCLR mid-line clears what has been drawn so far…
        gtia.write(0x1E, 0x00);
        assert_eq!(gtia.read(0x04) & 0x01, 0, "HITCLR cleared the collision");

        // …and the rest of the line re-accumulates it as the beam continues.
        gtia.finish_scanline();
        assert_ne!(
            gtia.read(0x04) & 0x01,
            0,
            "right of the line re-records the collision after HITCLR"
        );
    }

    #[test]
    fn collision_clear() {
        let mut gtia = Gtia::new(GtiaRegion::Pal);
        // Set up a collision
        gtia.p_pf[0] = 0x03;
        gtia.m_pf[1] = 0x05;

        // Write HITCLR
        gtia.write(0x1E, 0x00);

        assert_eq!(gtia.read(0x04), 0, "P0PF should be cleared");
        assert_eq!(gtia.read(0x01), 0, "M1PF should be cleared");
    }

    #[test]
    fn trigger_inputs() {
        let mut gtia = Gtia::new(GtiaRegion::Pal);
        // Default: all released (1)
        assert_eq!(gtia.read(0x10), 1);
        assert_eq!(gtia.read(0x11), 1);

        // Press trigger 0
        gtia.set_trigger(0, true);
        assert_eq!(gtia.read(0x10), 0);

        // Release trigger 0
        gtia.set_trigger(0, false);
        assert_eq!(gtia.read(0x10), 1);
    }

    #[test]
    fn consol_register() {
        let mut gtia = Gtia::new(GtiaRegion::Pal);
        // Default: all buttons released (bits 0-2 = 1)
        assert_eq!(gtia.read(0x1F) & 0x07, 0x07);

        // Switch input — simulates pressing START (bit 0 = 0)
        gtia.set_console_switches(0x06);
        assert_eq!(gtia.read(0x1F) & 0x07, 0x06);

        // A CONSOL write (speaker pulse) must NOT corrupt the switch read.
        gtia.write(0x1F, 0x00);
        assert_eq!(
            gtia.read(0x1F) & 0x07,
            0x06,
            "speaker write clobbered the console-switch read"
        );
    }

    #[test]
    fn framebuffer_size() {
        let gtia = Gtia::new(GtiaRegion::Pal);
        assert_eq!(
            gtia.framebuffer_width(),
            GtiaRegion::Pal.framebuffer_width()
        );
        assert_eq!(
            gtia.framebuffer_height(),
            GtiaRegion::Pal.framebuffer_height()
        );
        assert_eq!(
            gtia.framebuffer().len(),
            (GtiaRegion::Pal.framebuffer_width() * GtiaRegion::Pal.framebuffer_height()) as usize
        );
    }

    /// GRACTL: bit 0 admits missile DMA, bit 1 player DMA (Master Memory Map).
    const GRACTL_MISSILES: u8 = 0x01;
    const GRACTL_PLAYERS: u8 = 0x02;
    const TWO_LINE: bool = false;
    const ONE_LINE: bool = true;

    /// GRACTL bit 2 latches the trigger inputs.
    const GRACTL_LATCH: u8 = 0x04;

    #[test]
    fn a_latched_trigger_reads_pressed_until_gractl_releases_it() {
        // "all TRIG BITs 0 are latched when the button is pressed and are only
        // reset to one when BIT 2 of GRACTL is reset to zero" — Mapping the
        // Atari, TRIG0.
        let mut gtia = Gtia::new(GtiaRegion::Ntsc);
        gtia.write(0x1D, GRACTL_LATCH);

        gtia.set_trigger(0, true);
        assert_eq!(gtia.read(0x10), 0, "pressed");
        gtia.set_trigger(0, false);
        assert_eq!(gtia.read(0x10), 0, "still reads pressed while latched");

        gtia.write(0x1D, 0x00);
        assert_eq!(gtia.read(0x10), 1, "clearing bit 2 releases the latch");
    }

    #[test]
    fn triggers_follow_the_button_when_latching_is_off() {
        let mut gtia = Gtia::new(GtiaRegion::Ntsc);
        gtia.set_trigger(1, true);
        assert_eq!(gtia.read(0x11), 0);
        gtia.set_trigger(1, false);
        assert_eq!(gtia.read(0x11), 1, "no latch, so the release shows");
    }

    #[test]
    fn enabling_the_latch_catches_a_button_already_held() {
        let mut gtia = Gtia::new(GtiaRegion::Ntsc);
        gtia.set_trigger(2, true);
        gtia.write(0x1D, GRACTL_LATCH);
        gtia.set_trigger(2, false);
        assert_eq!(gtia.read(0x12), 0, "the held button latched on enable");
    }

    #[test]
    fn latching_is_all_four_triggers_or_none() {
        // "you cannot set the latch mode for individual triggers" — Mapping
        // the Atari, GRACTL.
        let mut gtia = Gtia::new(GtiaRegion::Ntsc);
        gtia.write(0x1D, GRACTL_LATCH);
        for i in 0..4u8 {
            gtia.set_trigger(i, true);
            gtia.set_trigger(i, false);
            assert_eq!(gtia.read(0x10 + i), 0, "trigger {i} latched");
        }
        gtia.write(0x1D, 0x00);
        for i in 0..4u8 {
            assert_eq!(gtia.read(0x10 + i), 1, "trigger {i} released together");
        }
    }

    #[test]
    fn dma_is_ignored_until_gractl_admits_it() {
        let mut gtia = Gtia::new(GtiaRegion::Ntsc);
        // The CPU has written a pattern directly; DMA is off, so it stands.
        gtia.write(0x0D, 0xAA);
        gtia.write(0x11, 0x55);
        gtia.accept_pm_dma([0xFF; 4], 0xFF, ONE_LINE);
        assert_eq!(gtia.grafp[0], 0xAA, "players need GRACTL bit 1");
        assert_eq!(gtia.grafm, 0x55, "missiles need GRACTL bit 0");

        gtia.write(0x1D, GRACTL_PLAYERS);
        gtia.accept_pm_dma([0x3C; 4], 0xFF, ONE_LINE);
        assert_eq!(gtia.grafp[0], 0x3C, "players admitted");
        assert_eq!(gtia.grafm, 0x55, "missiles still not admitted");

        gtia.write(0x1D, GRACTL_PLAYERS | GRACTL_MISSILES);
        gtia.accept_pm_dma([0x3C; 4], 0x99, ONE_LINE);
        assert_eq!(gtia.grafm, 0x99, "missiles admitted");
    }

    #[test]
    fn vdelay_holds_a_player_back_one_line() {
        let mut gtia = Gtia::new(GtiaRegion::Ntsc);
        gtia.write(0x1D, GRACTL_PLAYERS);
        gtia.write(0x1C, 0x20); // VDELAY bit 5 = player 1

        gtia.accept_pm_dma([0x11, 0x11, 0x11, 0x11], 0, TWO_LINE);
        assert_eq!(gtia.grafp[0], 0x11, "player 0 is not delayed");
        assert_eq!(gtia.grafp[1], 0x00, "player 1 shows the previous line");

        gtia.accept_pm_dma([0x22, 0x22, 0x22, 0x22], 0, TWO_LINE);
        assert_eq!(gtia.grafp[0], 0x22, "player 0 keeps up");
        assert_eq!(gtia.grafp[1], 0x11, "player 1 trails by one line");
    }

    #[test]
    fn vdelay_does_nothing_in_the_one_line_display() {
        // "when the two line resolution display is enabled" — Mapping the
        // Atari, $D01C. One-line P/M already has per-line positioning.
        let mut gtia = Gtia::new(GtiaRegion::Ntsc);
        gtia.write(0x1D, GRACTL_PLAYERS);
        gtia.write(0x1C, 0xFF); // every object delayed
        gtia.accept_pm_dma([0x11; 4], 0, ONE_LINE);
        assert_eq!(gtia.grafp, [0x11; 4], "no delay at one-line resolution");
    }

    #[test]
    fn vdelay_delays_one_missile_without_disturbing_its_neighbours() {
        // GRAFM packs four missiles at two bits each, so a delayed missile
        // must take only its own pair from the held byte.
        let mut gtia = Gtia::new(GtiaRegion::Ntsc);
        gtia.write(0x1D, GRACTL_MISSILES);
        gtia.write(0x1C, 0x02); // VDELAY bit 1 = missile 1

        gtia.accept_pm_dma([0; 4], 0b1111_1111, TWO_LINE);
        assert_eq!(
            gtia.grafm, 0b1111_0011,
            "missile 1's pair still shows the previous line's zeros"
        );

        gtia.accept_pm_dma([0; 4], 0b0000_0000, TWO_LINE);
        assert_eq!(
            gtia.grafm, 0b0000_1100,
            "missile 1's pair trails by one line while the others keep up"
        );
    }

    #[test]
    fn priority_colours_match_altirra_signal_oracle() {
        // Frozen output of Altirra's priority equations, not computed by this
        // implementation. See tests/data/README.md for provenance/generation.
        let oracle: Vec<u16> = include_str!("../tests/data/priority-signals.txt")
            .split_whitespace()
            .map(|s| u16::from_str_radix(s, 16).expect("hex signal mask"))
            .collect();
        assert_eq!(oracle.len(), 32 * 256);
        let mut gtia = Gtia::new(GtiaRegion::Pal);
        // Distinct bits expose OR mixing, including a separate palette with
        // zero-valued registers to keep object presence independent of colour.
        for (pm, pf) in [
            ([1, 2, 4, 8], [16, 32, 64, 128]),
            ([0, 0x46, 0x82, 0], [0x24, 0, 0x90, 0]),
        ] {
            gtia.colpm = pm;
            gtia.colpf = pf;
            for prior in 0..64u8 {
                gtia.prior = prior;
                for coverage in 0..=255u8 {
                    for pf_index in 0..=4u8 {
                        let fifth = prior & 0x10 != 0 && coverage & 0xf0 != 0;
                        let players = if prior & 0x10 == 0 {
                            (coverage & 15) | (coverage >> 4)
                        } else {
                            coverage & 15
                        };
                        let fields = if pf_index == 0 {
                            0
                        } else {
                            1 << (pf_index - 1)
                        };
                        let input = (players << 4) | fields | if fifth { 8 } else { 0 };
                        let table = (prior & 15) | ((prior & 0x20) >> 1);
                        let selected = oracle[usize::from(table) * 256 + usize::from(input)];
                        let expected = if selected & 0x100 != 0 {
                            None
                        } else {
                            let mut colour = 0;
                            for n in 0..4 {
                                if selected & (1 << n) != 0 {
                                    colour |= pf[n];
                                }
                                if selected & (16 << n) != 0 {
                                    colour |= pm[n];
                                }
                            }
                            Some(colour)
                        };
                        let field_colour = (pf_index != 0).then(|| pf[usize::from(pf_index - 1)]);
                        assert_eq!(
                            gtia.priority_colour(coverage, pf_index, field_colour),
                            expected,
                            "PRIOR={prior:02x} coverage={coverage:02x} PF={pf_index}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn fifth_player_suppresses_playfield_without_changing_collisions() {
        for prior in [0x11, 0x12, 0x14, 0x18] {
            for field in 1..=4u8 {
                let mut gtia = Gtia::new(GtiaRegion::Pal);
                gtia.write(0x04, 60); // missile 0
                gtia.write(0x11, 3);
                gtia.write(0x15 + field, 0x94);
                gtia.write(0x19, 0x26); // fifth-player colour
                gtia.write(0x1b, prior);
                let mut pixels = vec![0; 160];
                pixels[12] = field;
                gtia.render_line(0, &pixels, 160, AnticMode::ModeD);
                let x = usize::from(120 - gtia.fb_first_half_clock);
                let base = GtiaRegion::Pal.border_top() as usize * gtia.fb_width as usize;
                assert_eq!(gtia.framebuffer()[base + x], gtia.colour_to_argb32(0x26));
                assert_eq!(
                    gtia.read(0),
                    1 << (field - 1),
                    "collision retains original PF"
                );
            }
        }
    }

    #[test]
    fn player_zero_inhibits_fifth_player_even_when_playfield_hides_it() {
        let mut gtia = Gtia::new(GtiaRegion::Pal);
        gtia.colpm[0] = 0x46;
        gtia.colpf[3] = 0x26;
        gtia.prior = 0x18;
        assert_eq!(gtia.priority_colour(0x11, 0, None), Some(0x46));
        assert_eq!(gtia.priority_colour(0x11, 1, Some(0x94)), Some(0x94));
    }

    #[test]
    fn pseudo_mode_e_latches_at_cycle_16_and_restores_on_next_line() {
        // CPU callbacks on either side of the cycle-16 flush boundary.
        // The latter leaves
        // ANTIC hires pairs decoded as PF0..PF3 for the entire line.
        for region in [GtiaRegion::Pal, GtiaRegion::Ntsc] {
            for callback_cc in [32u16, 34] {
                for pair in 0..4u8 {
                    let mut gtia = Gtia::new(region);
                    gtia.write(0, 60);
                    gtia.write(0x0d, 0x80);
                    gtia.write(0x1b, 0x80);
                    gtia.colpf = [0x24, 0x46, 0x68, 0x8a];
                    gtia.colbk = 0xb2;
                    let mut pixels = [0; 320];
                    pixels[24] = pair >> 1;
                    pixels[25] = pair & 1;
                    gtia.begin_scanline(0);
                    gtia.advance_sprites_to(callback_cc);
                    gtia.write_from_cpu(0x1b, 4); // playfield wins priority
                    // Preserve an in-flight PRIOR write and the previous latch.
                    let bytes = postcard::to_allocvec(&gtia).expect("encode pending PRIOR");
                    let mut restored: Gtia =
                        postcard::from_bytes(&bytes).expect("restore pending PRIOR");
                    for chip in [&mut gtia, &mut restored] {
                        chip.set_playfield(&pixels, 160, AnticMode::ModeF);
                        chip.finish_scanline();
                        let expected = if callback_cc == 34 {
                            1 << pair
                        } else if pair != 0 {
                            4
                        } else {
                            0
                        };
                        assert_eq!(chip.read(4), expected);
                        let base = region.border_top() as usize * chip.fb_width as usize;
                        assert_eq!(chip.framebuffer[base], chip.colour_to_argb32(0xb2));
                        if callback_cc == 34 {
                            let x = usize::from(120 - chip.fb_first_half_clock);
                            let colour = chip.colour_to_argb32(chip.colpf[usize::from(pair)]);
                            assert_eq!(&chip.framebuffer[base + x..base + x + 2], &[colour; 2]);
                        }
                        chip.write(0x1e, 0);
                        chip.render_line(1, &pixels, 160, AnticMode::ModeF);
                        assert_eq!(chip.read(4), if pair != 0 { 4 } else { 0 });
                    }
                    assert_eq!(gtia.framebuffer, restored.framebuffer);
                }
            }
        }
    }

    #[test]
    fn hires_luminance_is_substituted_after_object_priority() {
        // Altirra RenderMode8 resolves priority before replacing luminance.
        for region in [GtiaRegion::Pal, GtiaRegion::Ntsc] {
            for mode in [AnticMode::Mode2, AnticMode::Mode3, AnticMode::ModeF] {
                for (prior, player, dark, lit) in
                    [(1, 0, 0x46, 0x4a), (4, 0, 0x92, 0x9a), (3, 2, 0, 0x0a)]
                {
                    let mut gtia = Gtia::new(region);
                    gtia.write(player, 60);
                    gtia.write(0x0d + player, 0xff);
                    gtia.write(0x12 + player, 0x46);
                    gtia.write(0x17, 0x2a); // PF1 luminance
                    gtia.write(0x18, 0x92); // PF2
                    gtia.write(0x1b, prior);
                    let mut pixels = [0; 320];
                    pixels[25] = 1;
                    gtia.render_line(0, &pixels, 160, mode);
                    let x = usize::from(120 - gtia.fb_first_half_clock);
                    let base = region.border_top() as usize * gtia.fb_width as usize;
                    assert_eq!(gtia.framebuffer()[base + x], gtia.colour_to_argb32(dark));
                    assert_eq!(gtia.framebuffer()[base + x + 1], gtia.colour_to_argb32(lit));
                }
            }
        }
    }

    #[test]
    fn hires_collision_uses_both_bits_and_reports_pf2() {
        // GTIA's PF2C collision signal ORs both hires bits, before priority.
        for region in [GtiaRegion::Pal, GtiaRegion::Ntsc] {
            for mode in [AnticMode::Mode2, AnticMode::Mode3, AnticMode::ModeF] {
                for missile in [false, true] {
                    for pair in 0..4u8 {
                        let mut gtia = Gtia::new(region);
                        gtia.write(if missile { 4 } else { 0 }, 60);
                        gtia.write(if missile { 0x11 } else { 0x0d }, 0xff);
                        gtia.write(0x1b, 4); // object hidden behind playfield
                        let mut pixels = [0; 320];
                        pixels[24] = pair >> 1;
                        pixels[25] = pair & 1;
                        gtia.begin_scanline(0);
                        gtia.set_playfield(&pixels, 160, mode);
                        let x = usize::from(120 - gtia.fb_first_half_clock);
                        gtia.composite_playfield(x + 1); // first half of pair
                        assert_eq!(
                            gtia.read(if missile { 0 } else { 4 }),
                            if pair == 0 { 0 } else { 4 },
                            "pair={pair}, missile={missile}, {region:?}, {mode:?}"
                        );
                        gtia.write(0x1e, 0);
                        gtia.composite_playfield(x + 2);
                        assert_eq!(
                            gtia.read(if missile { 0 } else { 4 }),
                            if pair == 0 { 0 } else { 4 }
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn hires_background_uses_pf2_priority() {
        for mode in [AnticMode::Mode2, AnticMode::Mode3, AnticMode::ModeF] {
            let mut gtia = Gtia::new(GtiaRegion::Pal);
            gtia.write(0, 60);
            gtia.write(0x0d, 0x80);
            gtia.write(0x12, 0x46);
            gtia.write(0x18, 0x94);
            gtia.write(0x1b, 8); // P0 behind PF0/1, ahead of PF2/3
            gtia.render_line(0, &[0; 320], 160, mode);
            let x = usize::from(120 - gtia.fb_first_half_clock);
            let base = GtiaRegion::Pal.border_top() as usize * gtia.fb_width as usize;
            assert_eq!(gtia.framebuffer()[base + x], gtia.colour_to_argb32(0x46));
            assert_eq!(
                gtia.framebuffer()[base + x + 4],
                gtia.colour_to_argb32(0x94)
            );
        }
    }

    #[test]
    fn hidden_player_blocks_mode_9_and_11_nibble_substitution() {
        for mode in [0x40, 0xc0] {
            let mut gtia = Gtia::new(GtiaRegion::Pal);
            gtia.write(0, 60);
            gtia.write(0x0d, 0x80); // P0 at the same position as M0
            gtia.write(4, 60);
            gtia.write(0x11, 3);
            gtia.write(0x12, 0x46);
            gtia.write(0x19, 0x26);
            gtia.write(0x1b, mode | 0x14); // PF3 suppresses P0
            gtia.render_line(0, &[1; 320], 160, AnticMode::ModeF); // nibble $f
            let x = usize::from(120 - gtia.fb_first_half_clock);
            let base = GtiaRegion::Pal.border_top() as usize * gtia.fb_width as usize;
            assert_eq!(gtia.framebuffer()[base + x], gtia.colour_to_argb32(0x26));
            assert_eq!(gtia.read(8) & 1, 1, "M0 still collides with hidden P0");
            assert_eq!(gtia.read(0), 0, "special modes have no playfield collision");
        }
    }

    #[test]
    fn priority_zero_mixes_player_and_playfield() {
        let mut gtia = Gtia::new(GtiaRegion::Pal);
        // Player 0 at position overlapping a playfield pixel
        gtia.write(0x00, 60); // HPOSP0 = 60
        gtia.write(0x0D, 0x80); // GRAFP0: leftmost bit
        gtia.write(0x12, 0x38); // COLPM0 colour
        gtia.write(0x16, 0x94); // COLPF0 colour

        // PF pixel at the same position
        let mut playfield = vec![0u8; 160];
        playfield[12] = 1; // PF0 at overlap position

        gtia.render_line(0, &playfield, 160, AnticMode::ModeD);

        // PRIOR zero enables both P0 and PF0 colour contributions.
        let fb = gtia.framebuffer();
        let player_argb = gtia.colour_to_argb32(0x38 | 0x94);
        let active_x = ((60 - PF_LEFT_CC) * 2) as usize;
        let fb_idx = GtiaRegion::Pal.border_top() as usize
            * GtiaRegion::Pal.framebuffer_width() as usize
            + GtiaRegion::Pal.border_left() as usize
            + active_x;
        assert_eq!(fb[fb_idx], player_argb, "PRIOR zero should mix P0 and PF0");
    }

    // De Re Atari, pp. 4-6: PRIOR selects object order; collision detection
    // uses coincident images. Altirra's ATInitGTIAPriorityTables likewise
    // selects P/PF signals without testing their colour-register contents.
    #[test]
    fn black_players_and_missiles_remain_present() {
        for region in [GtiaRegion::Pal, GtiaRegion::Ntsc] {
            for missile in [false, true] {
                for object in 0..4u8 {
                    for prior in [0x01, 0x04] {
                        let mut gtia = Gtia::new(region);
                        if missile {
                            gtia.write(0x04 + object, 60); // HPOSMx
                            gtia.write(0x11, 0x03 << (object * 2)); // GRAFM
                        } else {
                            gtia.write(object, 60); // HPOSPx
                            gtia.write(0x0D + object, 0x80); // GRAFPx
                        }
                        gtia.write(0x12 + object, 0x00); // COLPMx: black, not absent
                        gtia.write(0x16, 0x94); // COLPF0
                        gtia.write(0x1A, 0x46); // COLBK: distinguish absent objects
                        gtia.write(0x1B, prior);
                        let mut pixels = vec![0; 160];
                        pixels[12] = 1;
                        gtia.render_line(0, &pixels, 160, AnticMode::ModeD);
                        let x = usize::from(120 - gtia.fb_first_half_clock);
                        let base =
                            region.border_top() as usize * region.framebuffer_width() as usize;
                        let expected = if prior == 0x01 { 0x00 } else { 0x94 };
                        assert_eq!(
                            gtia.framebuffer()[base + x],
                            gtia.colour_to_argb32(expected),
                            "object {object}, missile={missile}, PRIOR={prior:02x}, {region:?}"
                        );
                        let collision = if missile { object } else { 0x04 + object };
                        assert_eq!(gtia.read(collision) & 1, 1, "black objects still collide");

                        gtia.render_line(0, &[], 160, AnticMode::Blank);
                        assert_eq!(gtia.framebuffer()[base + x], gtia.colour_to_argb32(0));
                    }
                }
            }
        }
    }

    #[test]
    fn black_player_still_participates_in_priority_conflicts() {
        let mut gtia = Gtia::new(GtiaRegion::Pal);
        gtia.write(0x1B, 0x05); // P0 above PF0 under bit 0, below under bit 2
        assert_eq!(gtia.priority_colour(1, 1, Some(0x94)), Some(0));
    }

    /// Put two players at the same colour clock and return the pixel there.
    /// `colours` are the raw COLPM values for the two players.
    fn player_overlap_colour(prior: u8, players: (u8, u8), colours: (u8, u8)) -> u32 {
        let mut gtia = Gtia::new(GtiaRegion::Pal);
        for (player, colour) in [(players.0, colours.0), (players.1, colours.1)] {
            gtia.write(player, 60); // HPOSPx — same position, so they overlap
            gtia.write(0x0D + player, 0x80); // GRAFPx — leftmost bit
            gtia.write(0x12 + player, colour); // COLPMx
        }
        gtia.write(0x1B, prior);

        let pixels = vec![0u8; 160];
        gtia.render_line(0, &pixels, 160, AnticMode::ModeD);

        let active_x = ((60 - PF_LEFT_CC) * 2) as usize;
        let fb_idx = GtiaRegion::Pal.border_top() as usize
            * GtiaRegion::Pal.framebuffer_width() as usize
            + GtiaRegion::Pal.border_left() as usize
            + active_x;
        gtia.framebuffer()[fb_idx]
    }

    /// PRIOR bit 5 — the multi-colour player enable.
    const PRIOR_MULTI_COLOUR: u8 = 0x20;

    #[test]
    fn overlapping_players_zero_and_one_make_a_third_colour() {
        // "The Atari performs a logical OR to colors of players 0/1 and 2/3
        // when they overlap ... If player one is pink and player 0 is blue, the
        // overlap is green." — Mapping the Atari, PRIOR.
        let expected = palette::PAL_PALETTE[0x46 | 0x82];
        assert_eq!(
            player_overlap_colour(PRIOR_MULTI_COLOUR | 0x01, (0, 1), (0x46, 0x82)),
            expected,
            "P0/P1 overlap should take the ORed colour"
        );
    }

    #[test]
    fn overlapping_players_two_and_three_make_a_third_colour() {
        let expected = palette::PAL_PALETTE[0x24 | 0x90];
        assert_eq!(
            player_overlap_colour(PRIOR_MULTI_COLOUR | 0x01, (2, 3), (0x24, 0x90)),
            expected,
            "P2/P3 is the other sanctioned pair"
        );
    }

    #[test]
    fn players_from_different_pairs_keep_front_player_colour() {
        // The recovered SP2/SP3 equations suppress the back pair whenever
        // either P0 or P1 is present, even with multicolour enabled.
        assert_eq!(
            player_overlap_colour(PRIOR_MULTI_COLOUR | 0x01, (1, 3), (0x46, 0x82)),
            palette::PAL_PALETTE[0x46]
        );
    }

    #[test]
    fn overlapping_players_keep_front_colour_without_multicolour() {
        assert_eq!(
            player_overlap_colour(0x01, (0, 1), (0x46, 0x82)),
            palette::PAL_PALETTE[0x46]
        );
    }

    #[test]
    fn a_lone_player_keeps_its_own_colour_either_way() {
        for prior in [0x01, PRIOR_MULTI_COLOUR | 0x01] {
            let mut gtia = Gtia::new(GtiaRegion::Pal);
            gtia.write(0x00, 60);
            gtia.write(0x0D, 0x80);
            gtia.write(0x12, 0x46);
            gtia.write(0x1B, prior);
            let pixels = vec![0u8; 160];
            gtia.render_line(0, &pixels, 160, AnticMode::ModeD);
            let active_x = ((60 - PF_LEFT_CC) * 2) as usize;
            let fb_idx = GtiaRegion::Pal.border_top() as usize
                * GtiaRegion::Pal.framebuffer_width() as usize
                + GtiaRegion::Pal.border_left() as usize
                + active_x;
            assert_eq!(
                gtia.framebuffer()[fb_idx],
                palette::PAL_PALETTE[0x46],
                "one player is not an overlap (PRIOR ${prior:02X})"
            );
        }
    }

    fn priority_overlap_colour(prior: u8, player: u8, playfield: u8) -> u32 {
        let mut gtia = Gtia::new(GtiaRegion::Pal);
        gtia.write(player, 60);
        gtia.write(0x0D + player, 0x80);
        gtia.write(0x12 + player, 0x20 + player * 0x10 + 0x08);
        gtia.write(0x15 + playfield, 0x80 + playfield * 0x10 + 0x04);
        gtia.write(0x1B, prior);

        let mut pixels = vec![0u8; 160];
        pixels[12] = playfield;
        gtia.render_line(0, &pixels, 160, AnticMode::ModeD);

        let active_x = ((60 - PF_LEFT_CC) * 2) as usize;
        let fb_idx = GtiaRegion::Pal.border_top() as usize
            * GtiaRegion::Pal.framebuffer_width() as usize
            + GtiaRegion::Pal.border_left() as usize
            + active_x;
        gtia.framebuffer()[fb_idx]
    }

    #[test]
    fn prior_scheme_one_puts_all_players_over_playfield() {
        let expected = Gtia::new(GtiaRegion::Pal).colour_to_argb32(0x48);
        assert_eq!(priority_overlap_colour(0x01, 2, 1), expected);
    }

    #[test]
    fn prior_scheme_two_splits_players_around_playfield() {
        let gtia = Gtia::new(GtiaRegion::Pal);
        assert_eq!(
            priority_overlap_colour(0x02, 0, 1),
            gtia.colour_to_argb32(0x28)
        );
        assert_eq!(
            priority_overlap_colour(0x02, 2, 1),
            gtia.colour_to_argb32(0x94)
        );
    }

    #[test]
    fn prior_scheme_three_puts_all_playfield_over_players() {
        let expected = Gtia::new(GtiaRegion::Pal).colour_to_argb32(0x94);
        assert_eq!(priority_overlap_colour(0x04, 0, 1), expected);
    }

    #[test]
    fn prior_scheme_four_splits_playfield_around_players() {
        let gtia = Gtia::new(GtiaRegion::Pal);
        assert_eq!(
            priority_overlap_colour(0x08, 0, 1),
            gtia.colour_to_argb32(0x94)
        );
        assert_eq!(
            priority_overlap_colour(0x08, 0, 3),
            gtia.colour_to_argb32(0x28)
        );
    }

    #[test]
    fn conflicting_prior_schemes_render_overlap_black() {
        let gtia = Gtia::new(GtiaRegion::Pal);
        assert_eq!(
            priority_overlap_colour(0x05, 0, 1),
            gtia.colour_to_argb32(0)
        );
        assert_eq!(
            priority_overlap_colour(0x03, 0, 1),
            gtia.colour_to_argb32(0x28),
            "schemes which agree on this overlap should retain their winner"
        );
    }

    #[test]
    fn prior_changes_at_the_beam() {
        let mut gtia = Gtia::new(GtiaRegion::Pal);
        gtia.write(0x00, 60);
        gtia.write(0x08, 0x03); // quadruple-width player covers both samples
        gtia.write(0x0D, 0xFF);
        gtia.write(0x12, 0x38);
        gtia.write(0x16, 0x94);
        gtia.write(0x1B, 0x01);
        gtia.begin_scanline(0);
        gtia.set_playfield(&[1u8; 160], 160, AnticMode::ModeD);
        gtia.composite_playfield(72);
        gtia.write(0x1B, 0x04);
        gtia.composite_playfield(GtiaRegion::Pal.framebuffer_width() as usize);

        let row =
            GtiaRegion::Pal.border_top() as usize * GtiaRegion::Pal.framebuffer_width() as usize;
        assert_eq!(
            gtia.framebuffer()[row + 52],
            gtia.colour_to_argb32(0x38),
            "left side should retain player-first PRIOR"
        );
        assert_eq!(
            gtia.framebuffer()[row + 80],
            gtia.colour_to_argb32(0x94),
            "right side should use the live playfield-first PRIOR"
        );
    }

    /// #1086: a wide playfield used to be clipped to the normal playfield's
    /// 320 pixels, losing 32 a side — and worse, keeping the *leftmost* 320
    /// data pixels rather than the ones the hardware displays.
    #[test]
    fn each_playfield_width_lands_where_the_chip_displays_it() {
        // Altirra: narrow at $40-$BF, normal at $30-$CF, wide mapped to
        // $20-$DF but displayed only within $2C-$DD. In half colour clocks
        // that is 128..384, 96..416 and 88..444, and a framebuffer pixel is
        // one half colour clock from the window's own origin.
        for region in [GtiaRegion::Ntsc, GtiaRegion::Pal] {
            let first = region.first_half_clock();
            let width = region.framebuffer_width() as usize;
            for (pf_width, data_len, first_h, last_h) in [
                (128u16, 128usize, 128u16, 384u16),
                (160, 160, 96, 416),
                (192, 192, 88, 444),
            ] {
                let mut gtia = Gtia::new(region);
                gtia.begin_scanline(0);
                gtia.set_playfield(&vec![1u8; data_len], pf_width, AnticMode::ModeD);
                let (start, end) = gtia.sl_pf_span;
                assert_eq!(
                    start,
                    (first_h - first) as usize,
                    "{region:?} {pf_width}cc starts in the wrong place"
                );
                assert_eq!(
                    end,
                    usize::min((last_h - first) as usize, width),
                    "{region:?} {pf_width}cc ends in the wrong place"
                );
            }
        }
    }

    #[test]
    fn a_wide_playfield_shows_the_slice_antic_displays_not_the_leftmost() {
        // Wide data pixel 0 maps to colour clock $20, but ANTIC clips the left
        // edge and display starts at $2C — 12 colour clocks in, so 12 entries
        // of data never reach the screen. Marking exactly the first displayed
        // one proves the slice is aligned rather than merely wide: clipping to
        // 320 used to put data pixel 0 at the playfield's left edge, so this
        // pixel landed 12 colour clocks too far right.
        let region = GtiaRegion::Ntsc;
        let mut playfield = vec![0u8; 192]; // one entry per colour clock
        playfield[12] = 1; // colour clock $20 + 12 = $2C

        let mut gtia = Gtia::new(region);
        gtia.write(0x16, 0x94); // COLPF0
        gtia.write(0x1A, 0x00); // COLBK
        gtia.render_line(0, &playfield, 192, AnticMode::ModeD);

        let row = gtia.border_top() as usize * region.framebuffer_width() as usize;
        let x = (88 - region.first_half_clock()) as usize;
        assert_eq!(
            x, 20,
            "the first displayed wide pixel is 20 into the window"
        );
        assert_eq!(
            gtia.framebuffer()[row + x],
            gtia.colour_to_argb32(0x94),
            "the first displayed data pixel must land on the first displayed clock"
        );
        assert_eq!(
            gtia.framebuffer()[row + x - 1],
            gtia.colour_to_argb32(0x00),
            "and the clock before it is still border"
        );
    }

    #[test]
    fn a_wide_playfield_fills_more_of_the_window_than_a_normal_one() {
        // The point of the fix, stated in pixels: 178 displayed colour clocks
        // is 356 pixels of a 376-pixel window, against the normal playfield's
        // 320. Clipping to ACTIVE_WIDTH threw away 36 of them.
        let region = GtiaRegion::Ntsc;
        let mut gtia = Gtia::new(region);
        gtia.begin_scanline(0);
        gtia.set_playfield(&[1u8; 192], 192, AnticMode::ModeD);
        let (start, end) = gtia.sl_pf_span;
        assert_eq!(end - start, 356, "wide reaches the hardware picture edge");
        assert!(
            end - start > ACTIVE_WIDTH as usize,
            "a wide playfield must be wider than the normal one it was clipped to"
        );
    }

    #[test]
    fn a_player_in_the_border_is_drawn() {
        // Altirra, on the range ANTIC clips out of a wide playfield: "P/M
        // graphics can still display within this range $22-$2B." Compositing
        // over the normal playfield's 320 pixels could not draw them at all —
        // colour clocks below $30 had no active-x to land on.
        let region = GtiaRegion::Pal;
        let mut gtia = Gtia::new(region);
        gtia.write(0x00, 36); // HPOSP0 = $24, inside the border
        gtia.write(0x0D, 0xFF); // GRAFP0: solid
        gtia.write(0x12, 0x38); // COLPM0

        gtia.render_line(0, &[], 160, AnticMode::Blank);

        let row = gtia.border_top() as usize * region.framebuffer_width() as usize;
        let x = (36 * 2 - region.first_half_clock()) as usize;
        assert!(
            x < gtia.border_left() as usize,
            "the test position is border"
        );
        assert_eq!(
            gtia.framebuffer()[row + x],
            gtia.colour_to_argb32(0x38),
            "a player left of the playfield must still reach the screen"
        );
    }

    #[test]
    fn gtia_mode_selection() {
        let mut gtia = Gtia::new(GtiaRegion::Pal);

        // Default: mode 0
        assert_eq!((gtia.prior >> 6) & 0x03, 0);

        // Set mode 9 (PRIOR bits 6-7 = 01)
        gtia.write(0x1B, 0x40);
        assert_eq!((gtia.prior >> 6) & 0x03, 1);

        // Set mode 10 (PRIOR bits 6-7 = 10)
        gtia.write(0x1B, 0x80);
        assert_eq!((gtia.prior >> 6) & 0x03, 2);

        // Set mode 11 (PRIOR bits 6-7 = 11)
        gtia.write(0x1B, 0xC0);
        assert_eq!((gtia.prior >> 6) & 0x03, 3);
    }

    /// The GTIA modes transform whatever ANTIC sends, border and blank
    /// lines included, where the nibble is 0: mode 10 shows COLPM0 there,
    /// mode 11 shows COLBK's hue with no luminance, and mode 9 shows COLBK.
    #[test]
    fn gtia_modes_colour_a_blank_line_from_nibble_zero() {
        let mut gtia = Gtia::new(GtiaRegion::Ntsc);
        gtia.write(0x12, 0x38); // COLPM0
        gtia.write(0x1A, 0x94); // COLBK, deliberately different
        let row = gtia.border_top() as usize * gtia.fb_width as usize;
        let width = gtia.fb_width as usize;

        for (prior, colour) in [(0x40, 0x94), (0x80, 0x38), (0xC0, 0x90)] {
            gtia.write(0x1B, prior);
            gtia.render_line(0, &[], 160, AnticMode::Blank);
            let want = gtia.colour_to_argb32(colour);
            assert!(
                gtia.framebuffer()[row..row + width]
                    .iter()
                    .all(|&px| px == want),
                "PRIOR ${prior:02X}: blank line should be ${colour:02X} across"
            );
        }
    }
}
