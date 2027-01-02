//! The printer: what each byte does to the head, the paper and the ribbon.

use std::collections::BTreeMap;

use crate::font::{self, COLUMNS, Glyph, UNDERLINE_PIN};
use crate::sheet::{ACROSS, BLACK, CYAN, DOWN, DotShapes, MAGENTA, Sheet, Strike, YELLOW};

/// The FX-80 prints on eight inches of its paper.
const PRINT_WIDTH: u32 = 8 * ACROSS;
/// The printer takes forms of up to 22 inches.
const LONGEST_FORM: u32 = 22 * DOWN;
/// The steps between two pins, 1/72 inch apart.
const PIN: u32 = DOWN / 72;
/// Pica, the pitch to start with: ten characters to the inch.
const PICA: u32 = ACROSS / 10;
/// A half-dot of pica, 1/120 inch.
const HALF_DOT: u32 = ACROSS / 120;

/// The steps between two dots in each `ESC *` graphics mode, and whether a pin
/// can strike in two neighbouring columns. Modes 0 to 6 are the FX-80's own.
/// Later nine-pin printers added mode 7.
const DENSITIES: [(u32, bool); 8] = [
    (ACROSS / 60, true),
    (ACROSS / 120, true),
    (ACROSS / 120, false),
    (ACROSS / 240, false),
    (ACROSS / 80, true),
    (ACROSS / 72, true),
    (ACROSS / 90, true),
    (ACROSS / 144, true),
];

/// What the next byte is.
enum Expecting {
    /// A character, or a control code.
    Text,
    /// The rest of a command, after `ESC`.
    Command(Vec<u8>),
    Graphics(Graphics),
    /// Characters for the printer's memory.
    Characters(Definitions),
}

struct Graphics {
    spacing: u32,
    neighbours: bool,
    nine_pins: bool,
    /// Columns still to come.
    left: u32,
    /// The top eight pins of a nine-pin column, until its other byte is here.
    top: Option<u8>,
    /// The pins that struck in the column before.
    struck: u16,
}

struct Definitions {
    code: u8,
    last: u8,
    data: Vec<u8>,
}

/// The switches that choose how characters look. Several can be on at once, and
/// the printer then follows the one with priority, but remembers the others.
#[derive(Clone, Copy, Default)]
struct Style {
    elite: bool,
    proportional: bool,
    emphasized: bool,
    compressed: bool,
    expanded: bool,
    /// Expanded until the end of the line.
    expanded_line: bool,
    double_strike: bool,
    italic: bool,
    underline: bool,
    script: Option<Script>,
}

#[derive(Clone, Copy, PartialEq)]
enum Script {
    Super,
    Sub,
}

impl Style {
    /// How wide a character is. Proportional ones vary, and tabs and margins
    /// then count in pica.
    fn cell(&self) -> u32 {
        if self.elite {
            ACROSS / 12
        } else if self.compressed && !self.proportional && !self.emphasized {
            // 17.16 to the inch, near enough: 137 fit across the paper.
            42
        } else {
            PICA
        }
    }

    fn is_expanded(&self) -> bool {
        self.expanded || self.expanded_line
    }
}

/// Everything that `ESC @` puts back.
struct Settings {
    style: Style,
    country: u8,
    ink: u8,
    line_spacing: u32,
    left_margin: u32,
    right_margin: u32,
    /// The foot of each form to leave empty.
    skip: u32,
    /// Places across the line, or `None` for one every eight characters.
    tabs: Option<Vec<u32>>,
    /// Places down the form, in eight channels, or `None` for one every other
    /// line.
    vertical_tabs: [Option<Vec<u32>>; 8],
    channel: usize,
    /// The graphics modes that `ESC K`, `L`, `Y` and `Z` choose.
    graphics: [u8; 4],
    /// What the top bit of each byte is forced to.
    top_bit: Option<bool>,
    /// Whether codes 128 to 159 and 0 to 31 print, where they aren't controls.
    high_codes_print: bool,
    low_codes_print: bool,
    own_characters: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            style: Style::default(),
            country: 0,
            ink: BLACK,
            line_spacing: DOWN / 6,
            left_margin: 0,
            right_margin: PRINT_WIDTH,
            skip: 0,
            tabs: None,
            vertical_tabs: Default::default(),
            channel: 0,
            graphics: [0, 1, 2, 3],
            top_bit: None,
            high_codes_print: false,
            low_codes_print: false,
            own_characters: false,
        }
    }
}

/// An FX-80, loaded with a pile of fanfold paper.
pub struct Printer {
    expecting: Expecting,
    settings: Settings,
    /// Characters that `ESC &` has defined.
    defined: BTreeMap<u8, Glyph>,
    /// Where the head is, from the left edge of the print.
    across: u32,
    /// Where pin 1 is, from the top of the sheet.
    down: u32,
    /// The line buffer: it reaches the paper when the line is done, and `CAN`
    /// and `DEL` can take it back until then.
    line: Vec<Strike>,
    /// Where the last character starts in `line`, and on the paper.
    last: Option<(usize, u32)>,
    sheet: Sheet,
    /// The form length: each sheet's, and the one to start the next sheet with.
    length: u32,
    next_length: u32,
    /// Strikes below the sheet's edge, for the next one.
    overhang: Vec<Strike>,
    finished: Vec<Sheet>,
    shapes: DotShapes,
}

impl Default for Printer {
    fn default() -> Self {
        let length = 11 * DOWN;
        Self {
            expecting: Expecting::Text,
            settings: Settings::default(),
            defined: BTreeMap::new(),
            across: 0,
            down: 0,
            line: Vec::new(),
            last: None,
            sheet: Sheet::blank(length),
            length,
            next_length: length,
            overhang: Vec::new(),
            finished: Vec::new(),
            shapes: DotShapes::new(),
        }
    }
}

impl Printer {
    /// Takes `bytes` from the computer, and returns the sheets they finish.
    /// Blank sheets are left out.
    pub fn print(&mut self, bytes: &[u8]) -> Vec<Sheet> {
        for &byte in bytes {
            self.take(byte);
        }
        std::mem::take(&mut self.finished)
    }

    /// Takes the sheet that is still in the printer out, as the operator would,
    /// if there is anything on it. Call it until it returns `None`: a line that
    /// hangs over the edge of one sheet leaves another.
    pub fn finish(&mut self) -> Option<Sheet> {
        self.flush();
        self.eject();
        self.down = 0;
        self.across = self.settings.left_margin;
        self.finished.pop()
    }

    fn take(&mut self, byte: u8) {
        match std::mem::replace(&mut self.expecting, Expecting::Text) {
            Expecting::Text => self.text(byte),
            Expecting::Command(mut command) => {
                // The manual's example for a computer that sends seven bits
                // relies on the letter's top bit not mattering.
                command.push(if command.is_empty() {
                    byte & 0x7F
                } else {
                    byte
                });
                if !self.command(&command) {
                    self.expecting = Expecting::Command(command);
                }
            }
            Expecting::Graphics(graphics) => self.graphics(graphics, byte),
            Expecting::Characters(definitions) => self.define(definitions, byte),
        }
    }

    // ---- Text ------------------------------------------------------------

    fn text(&mut self, byte: u8) {
        let code = match self.settings.top_bit {
            Some(true) => byte | 0x80,
            Some(false) => byte & 0x7F,
            None => byte,
        };
        let low = code & 0x7F;
        let high = code >= 0x80;
        // The upper codes repeat the lower ones, in italics. The controls are
        // repeated too, unless `ESC 6` has the characters there print instead.
        let is_control = matches!(low, 0 | 7..=15 | 17..=20 | 24 | 27 | 127);
        if is_control && !(high && self.settings.high_codes_print) {
            self.control(low);
        } else if low >= 32
            || (high && self.settings.high_codes_print)
            || (!high && self.settings.low_codes_print)
        {
            self.character(code);
        }
    }

    fn control(&mut self, code: u8) {
        match code {
            0x08 => self.backspace(),
            b'\t' => self.tab(),
            b'\n' => {
                self.start_line();
                self.feed(self.settings.line_spacing);
            }
            0x0B => self.vertical_tab(),
            0x0C => {
                self.start_line();
                self.next_sheet();
            }
            b'\r' => self.start_line(),
            0x0E => self.settings.style.expanded_line = true,
            0x0F => self.settings.style.compressed = true,
            0x12 => self.settings.style.compressed = false,
            0x14 => self.settings.style.expanded_line = false,
            0x18 => {
                self.line.clear();
                self.last = None;
                self.across = self.settings.left_margin;
            }
            0x1B => self.expecting = Expecting::Command(Vec::new()),
            0x7F => {
                if let Some((length, across)) = self.last.take() {
                    self.line.truncate(length);
                    self.across = across;
                }
            }
            // The bell, the ends of tab lists that have already ended, and the
            // codes that only matter with a switch set that isn't.
            _ => {}
        }
    }

    fn character(&mut self, code: u8) {
        let style = self.settings.style;
        let italic = style.italic || code >= 0x80;
        let mut roman = code & 0x7F;
        if roman >= 32 {
            roman = font::national(roman, self.settings.country);
        }
        let own = self.settings.own_characters;
        let mut glyph = match self.defined.get(&code) {
            Some(&glyph) if own => glyph,
            // The FX-80 keeps a slashed zero at code 255.
            _ if roman == 127 => font::glyph(20, italic),
            _ => font::glyph(roman, italic),
        };

        // Priority, highest first: elite, proportional, emphasized, compressed.
        let proportional = style.proportional && !style.elite;
        let bold = proportional || (style.emphasized && !style.elite);
        let wider = if style.is_expanded() { 2 } else { 1 };
        let cell = style.cell() * wider;
        let mut width = cell;
        if proportional {
            let blank = glyph.iter().take_while(|&&pins| pins == 0).count();
            glyph.rotate_left(blank % COLUMNS);
            width = font::width(roman, italic) * HALF_DOT * wider;
        }
        if self.across + width > self.settings.right_margin {
            self.start_line();
            self.feed(self.settings.line_spacing);
        }

        self.last = Some((self.line.len(), self.across));
        let column = |at: usize| at as u32 * cell / COLUMNS as u32;
        for (at, &pins) in glyph.iter().enumerate() {
            for pin in (0..9).filter(|pin| pins & (1 << pin) != 0) {
                // Superscripts and subscripts are half the height.
                let down = match style.script {
                    None => pin * PIN,
                    Some(Script::Super) => pin * PIN / 2,
                    Some(Script::Sub) => (pin + 8) * PIN / 2,
                };
                self.strike_text(column(at), down, bold);
                if wider == 2 {
                    self.strike_text(column(at) + column(1), down, bold);
                }
            }
        }
        if style.underline {
            // A dot in every other half-dot column, however wide they are.
            for at in (0..).step_by(2 / wider as usize).map(column) {
                if at >= width {
                    break;
                }
                self.strike_text(at, UNDERLINE_PIN * PIN, bold);
            }
        }
        self.across += width;
    }

    /// Strikes a dot of a character, and again where its style asks for it.
    fn strike_text(&mut self, across: u32, down: u32, bold: bool) {
        let style = self.settings.style;
        // Script is always printed in double-strike.
        let twice = style.double_strike || style.script.is_some();
        for down in [Some(down), twice.then_some(down + 1)]
            .into_iter()
            .flatten()
        {
            self.strike(across, down);
            if bold {
                self.strike(across + HALF_DOT, down);
            }
        }
    }

    fn strike(&mut self, across: u32, down: u32) {
        let across = self.across + across;
        if across < PRINT_WIDTH {
            self.line.push(Strike {
                across,
                down: self.down + down,
                ink: self.settings.ink,
            });
        }
    }

    // ---- Movement --------------------------------------------------------

    fn backspace(&mut self) {
        let style = self.settings.style;
        let width = style.cell() * if style.is_expanded() { 2 } else { 1 };
        if let Some(across) = self.across.checked_sub(width)
            && across >= self.settings.left_margin
        {
            self.across = across;
        }
        self.last = None;
    }

    fn tab(&mut self) {
        let margin = self.settings.left_margin;
        let next = match &self.settings.tabs {
            Some(tabs) => tabs
                .iter()
                .map(|tab| margin + tab)
                .find(|&tab| tab > self.across),
            None => {
                let wider = if self.settings.style.is_expanded() {
                    2
                } else {
                    1
                };
                let every = 8 * PICA * wider;
                Some(margin + ((self.across - margin) / every + 1) * every)
            }
        };
        if let Some(next) = next.filter(|&next| next < self.settings.right_margin) {
            self.across = next;
            self.last = None;
        }
    }

    fn vertical_tab(&mut self) {
        self.start_line();
        let next = match &self.settings.vertical_tabs[self.settings.channel] {
            Some(tabs) if tabs.is_empty() => return,
            Some(tabs) => tabs.iter().copied().find(|&tab| tab > self.down),
            None => Some((self.down / (DOWN / 3) + 1) * (DOWN / 3)),
        };
        match next.filter(|&next| next < self.length - self.settings.skip) {
            Some(next) => self.down = next,
            None => self.next_sheet(),
        }
    }

    /// Prints the line and brings the head back to the margin.
    fn start_line(&mut self) {
        self.flush();
        self.across = self.settings.left_margin;
        self.settings.style.expanded_line = false;
    }

    /// Prints the line buffer where the paper is.
    fn flush(&mut self) {
        for strike in self.line.drain(..) {
            if strike.down < self.length {
                self.sheet.strike(&strike, &self.shapes);
            } else {
                self.overhang.push(strike);
            }
        }
        self.last = None;
    }

    /// Moves the paper up, and on to the next sheet where one ends.
    fn feed(&mut self, steps: u32) {
        self.down += steps;
        if self.settings.skip > 0 && self.down >= self.length - self.settings.skip {
            self.next_sheet();
        }
        while self.down >= self.length {
            self.down -= self.length;
            self.eject();
        }
    }

    fn next_sheet(&mut self) {
        self.eject();
        self.down = 0;
    }

    /// Ends the sheet, and starts the next with whatever hung over its edge.
    fn eject(&mut self) {
        let ended = self.length;
        self.length = self.next_length;
        let sheet = std::mem::replace(&mut self.sheet, Sheet::blank(self.length));
        if !sheet.is_blank() {
            self.finished.push(sheet);
        }
        for strike in std::mem::take(&mut self.overhang) {
            let down = strike.down - ended;
            self.sheet.strike(&Strike { down, ..strike }, &self.shapes);
        }
    }

    /// Starts the form where the paper is now. A sheet with print on it keeps
    /// its form instead, which a real printer doesn't do: there, every form feed
    /// from then on stops part-way down a sheet, until the operator lines the
    /// paper up again.
    fn set_top_of_form(&mut self) {
        if self.sheet.is_blank() && self.line.is_empty() {
            self.down = 0;
            self.length = self.next_length;
            self.sheet = Sheet::blank(self.length);
        }
    }

    // ---- Commands --------------------------------------------------------

    /// Obeys a command once it is all here. Returns whether it is.
    fn command(&mut self, command: &[u8]) -> bool {
        let style = &mut self.settings.style;
        match *command {
            [0x0E] => style.expanded_line = true,
            [0x0F] => style.compressed = true,
            [b'4'] => style.italic = true,
            [b'5'] => style.italic = false,
            [b'E'] => style.emphasized = true,
            [b'F'] => style.emphasized = false,
            [b'G'] => style.double_strike = true,
            [b'H'] => style.double_strike = false,
            [b'M'] => style.elite = true,
            [b'P'] => style.elite = false,
            [b'T'] => style.script = None,
            [b'0'] => self.settings.line_spacing = DOWN / 8,
            [b'1'] => self.settings.line_spacing = 7 * PIN,
            [b'2'] => self.settings.line_spacing = DOWN / 6,
            [b'6'] => self.settings.high_codes_print = true,
            [b'7'] => self.settings.high_codes_print = false,
            [b'#'] => self.settings.top_bit = None,
            [b'='] => self.settings.top_bit = Some(false),
            [b'>'] => self.settings.top_bit = Some(true),
            [b'O'] => self.settings.skip = 0,
            [b'@'] => {
                self.line.clear();
                self.last = None;
                self.settings = Settings::default();
                self.across = 0;
                self.next_length = 11 * DOWN;
                self.set_top_of_form();
            }
            [
                b'!' | b'-' | b'/' | b'3' | b'A' | b'B' | b'C' | b'D' | b'I' | b'J' | b'N' | b'Q'
                | b'R' | b'S' | b'U' | b'W' | b'a' | b'b' | b'i' | b'j' | b'l' | b'p' | b'r' | b's'
                | b't' | b'x',
            ]
            | [b'$' | b'%' | b'?' | b'K' | b'L' | b'Y' | b'Z' | b'\\', ..]
                if command.len() < 2 =>
            {
                return false;
            }
            [b'C', 0]
            | [b'$' | b'%' | b'?' | b'K' | b'L' | b'Y' | b'Z' | b'\\', _]
            | [b'&' | b'*' | b':' | b'^']
            | [b'&' | b'*' | b':' | b'^', _]
            | [b'&' | b'*' | b':' | b'^', _, _] => return false,
            [b'C', 0, inches] => self.set_length(u32::from(inches) * DOWN),
            [b'C', lines] => {
                self.set_length(u32::from(lines & 0x7F) * self.settings.line_spacing);
            }
            [letter, value] if self.one_value(letter, value) => {}
            [b'%', set, _] => self.settings.own_characters = set & 1 != 0,
            [b'?', letter, mode] => {
                if let Some(which) = b"KLYZ".iter().position(|&other| other == letter)
                    && usize::from(mode) < DENSITIES.len()
                {
                    self.settings.graphics[which] = mode;
                }
            }
            [b'$', low, high] => {
                let across = self.settings.left_margin + count(low, high) * (ACROSS / 60);
                self.move_head(Some(across));
            }
            [b'\\', low, high] => {
                let steps = i32::from(i16::from_le_bytes([low, high])) * HALF_DOT as i32;
                self.move_head(self.across.checked_add_signed(steps));
            }
            [letter @ (b'K' | b'L' | b'Y' | b'Z'), low, high] => {
                let which = b"KLYZ".iter().position(|&other| other == letter);
                let mode = self.settings.graphics[which.unwrap_or_default()];
                self.start_graphics(mode, count(low, high), false);
            }
            [b'*', mode, low, high] => self.start_graphics(mode, count(low, high), false),
            [b'^', mode, low, high] => self.start_graphics(mode & 1, count(low, high), true),
            [b':', ..] => self.defined.clear(),
            [b'&', _, code, last] if code <= last => {
                self.expecting = Expecting::Characters(Definitions {
                    code,
                    last,
                    data: Vec::new(),
                });
            }
            [b'D', ref tabs @ ..] => {
                let Some(tabs) = tab_list(tabs, 32) else {
                    return false;
                };
                let cell = self.settings.style.cell();
                self.settings.tabs = Some(tabs.map(|tab| tab * cell).collect());
            }
            [b'B', ref tabs @ ..] => return self.set_vertical_tabs(0, tabs),
            [b'b', channel, ref tabs @ ..] => return self.set_vertical_tabs(channel, tabs),
            // The rest have no effect on the paper, or aren't the printer's.
            _ => {}
        }
        true
    }

    /// Obeys a command that takes one value, if `letter` is one.
    fn one_value(&mut self, letter: u8, value: u8) -> bool {
        // On and off can be sent as numbers or as digits.
        let on = value & 1 != 0;
        let settings = &mut self.settings;
        let style = &mut settings.style;
        let lines = u32::from(value);
        match letter {
            b'!' => {
                style.elite = value & 1 != 0;
                style.compressed = value & 4 != 0;
                style.emphasized = value & 8 != 0;
                style.double_strike = value & 16 != 0;
                style.expanded = value & 32 != 0;
            }
            b'-' => style.underline = on,
            b'W' => {
                style.expanded = on;
                style.expanded_line &= on;
            }
            b'p' => style.proportional = on,
            b'S' => style.script = Some(if on { Script::Sub } else { Script::Super }),
            b'3' => settings.line_spacing = lines,
            b'A' => settings.line_spacing = lines.min(85) * PIN,
            b'I' => settings.low_codes_print = on,
            b'/' => settings.channel = usize::from(value & 7),
            b'N' => {
                let skip = lines * settings.line_spacing;
                let shortest = self.length.min(self.next_length);
                settings.skip = if skip < shortest { skip } else { 0 };
            }
            b'R' if value < font::COUNTRY_COUNT => settings.country = value,
            b'r' => {
                settings.ink = match value & 0x0F {
                    0 => BLACK,
                    1 => MAGENTA,
                    2 => CYAN,
                    3 => MAGENTA | CYAN,
                    4 => YELLOW,
                    5 => MAGENTA | YELLOW,
                    6 => CYAN | YELLOW,
                    _ => settings.ink,
                };
            }
            b'J' => {
                self.flush();
                self.feed(lines);
            }
            b'j' => {
                self.flush();
                // No further back than the top of this sheet: the one before it
                // has been torn off.
                self.down = self.down.saturating_sub(lines);
            }
            b'l' | b'Q' => {
                let margin = lines * settings.style.cell();
                let (left, right) = match letter {
                    b'l' => (margin, settings.right_margin),
                    _ => (settings.left_margin, margin),
                };
                // Two characters is the least the printer leaves between them.
                if left + 2 * PICA <= right && right <= PRINT_WIDTH {
                    (settings.left_margin, settings.right_margin) = (left, right);
                    self.line.clear();
                    self.last = None;
                    self.across = left;
                }
            }
            _ => return false,
        }
        true
    }

    fn set_length(&mut self, length: u32) {
        if (1..=LONGEST_FORM).contains(&length) {
            self.next_length = length;
            self.settings.skip = 0;
            self.set_top_of_form();
        }
    }

    fn set_vertical_tabs(&mut self, channel: u8, tabs: &[u8]) -> bool {
        let Some(tabs) = tab_list(tabs, 16) else {
            return false;
        };
        let spacing = self.settings.line_spacing;
        self.settings.vertical_tabs[usize::from(channel & 7)] =
            Some(tabs.map(|tab| tab * spacing).collect());
        true
    }

    fn move_head(&mut self, across: Option<u32>) {
        let reach = self.settings.left_margin..self.settings.right_margin;
        if let Some(across) = across.filter(|across| reach.contains(across)) {
            self.across = across;
            self.last = None;
        }
    }

    // ---- Graphics --------------------------------------------------------

    fn start_graphics(&mut self, mode: u8, left: u32, nine_pins: bool) {
        let (spacing, neighbours) = DENSITIES
            .get(usize::from(mode))
            .copied()
            .unwrap_or(DENSITIES[0]);
        self.last = None;
        if left > 0 {
            self.expecting = Expecting::Graphics(Graphics {
                spacing,
                neighbours,
                nine_pins,
                left,
                top: None,
                struck: 0,
            });
        }
    }

    fn graphics(&mut self, mut graphics: Graphics, byte: u8) {
        let pins = if !graphics.nine_pins {
            u16::from(byte.reverse_bits())
        } else if let Some(top) = graphics.top.take() {
            u16::from(top.reverse_bits()) | u16::from(byte & 1) << 8
        } else {
            graphics.top = Some(byte);
            self.expecting = Expecting::Graphics(graphics);
            return;
        };
        // At the faster speeds a pin can't strike again in the next column, and
        // the printer leaves that dot out.
        graphics.struck = if graphics.neighbours {
            pins
        } else {
            pins & !graphics.struck
        };
        // Columns past the right margin are lost.
        if self.across < self.settings.right_margin {
            for pin in (0..9).filter(|pin| graphics.struck & (1 << pin) != 0) {
                self.strike(0, pin * PIN);
            }
            self.across += graphics.spacing;
        }
        graphics.left -= 1;
        if graphics.left > 0 {
            self.expecting = Expecting::Graphics(graphics);
        }
    }

    // ---- Characters of the user's own ------------------------------------

    fn define(&mut self, mut definitions: Definitions, byte: u8) {
        definitions.data.push(byte);
        if let [attribute, columns @ ..] = &definitions.data[..]
            && columns.len() == 11
        {
            // Its top bit says whether the character uses the upper eight pins
            // or the lower eight.
            let lower = u16::from(attribute & 0x80 == 0);
            let mut glyph = [0; COLUMNS];
            let mut struck = 0;
            for (column, &pins) in glyph.iter_mut().zip(columns) {
                struck = (u16::from(pins.reverse_bits()) << lower) & !struck;
                *column = struck;
            }
            self.defined.insert(definitions.code, glyph);
            definitions.data.clear();
            if definitions.code == definitions.last {
                return;
            }
            definitions.code += 1;
        }
        self.expecting = Expecting::Characters(definitions);
    }
}

fn count(low: u8, high: u8) -> u32 {
    u32::from(u16::from_le_bytes([low, high]))
}

/// The tabs in a list that ends with a zero, or with any number that isn't
/// larger than the one before. `None` until the end is here.
fn tab_list(list: &[u8], most: usize) -> Option<impl Iterator<Item = u32>> {
    let mut before = 0;
    let length = list.iter().enumerate().position(|(at, &tab)| {
        let ends = at == most || tab <= before;
        before = tab;
        ends
    })?;
    Some(list[..length].iter().map(|&tab| u32::from(tab)))
}

#[cfg(test)]
mod tests;
