//! The characters. `font.txt` is an original typeface, drawn for this crate: 16
//! characters to a row, each five dots wide and nine pins high, in code order
//! from 0. Codes 0 to 31 are the FX-80's international characters. Which
//! character has which code, and how wide each is in proportional spacing, are
//! from appendix A of the FX-80's manual.

const SHEET: &str = include_str!("font.txt");

/// The pin that prints an underline, the lowest.
pub(crate) const UNDERLINE_PIN: u32 = 8;

/// Half-dot columns in a character, the gap after it included.
pub(crate) const COLUMNS: usize = 12;

/// The pins that strike in each half-dot column of a character, pin 1 in bit 0.
pub(crate) type Glyph = [u16; COLUMNS];

/// The characters each country puts in place of the USA's, in `ESC R` order:
/// the MPS 1230's service manual (Commodore, 1989), figure F-2.2. Below 32 they
/// are codes for the international characters.
const REPLACED: &[u8; 12] = b"#$@[\\]^`{|}~";
const COUNTRIES: [&[u8; 12]; 9] = [
    REPLACED,
    b"#$\x00\x05\x0F\x10^`\x1E\x02\x01\x16", // France
    b"#$\x10\x17\x18\x19^`\x1A\x1B\x1C\x11", // Germany
    b"\x06$@[\\]^`{|}~",                     // England
    b"#$@\x12\x14\x0D^`\x13\x15\x0E~",       // Denmark
    b"#\x0B\x1D\x17\x18\x0D\x19\x1E\x1A\x1B\x0E\x1C", // Sweden
    b"#$@\x05\\\x1E^\x02\x00\x03\x01\x04",   // Italy
    b"\x0C$@\x07\x09\x08^`\x16\x0A}~",       // Spain
    b"#$@[\x1F]^`{|}~",                      // Japan
];

/// How many countries `ESC R` knows.
pub(crate) const COUNTRY_COUNT: u8 = COUNTRIES.len() as u8;

/// The character that `code` prints in `country`.
pub(crate) fn national(code: u8, country: u8) -> u8 {
    REPLACED
        .iter()
        .position(|&replaced| replaced == code)
        .map_or(code, |at| COUNTRIES[usize::from(country)][at])
}

/// The dots of the character with a code below 128.
pub(crate) fn glyph(code: u8, italic: bool) -> Glyph {
    let (row, column) = (usize::from(code / 16), usize::from(code % 16));
    let mut glyph = [0; COLUMNS];
    for (pin, line) in SHEET.lines().skip(row * 10).take(9).enumerate() {
        // The FX-80 leans its italics too, a half-dot every few pins.
        let lean = if italic { (8 - pin) / 3 } else { 0 };
        for dot in 0..5 {
            if line.as_bytes()[column * 6 + dot] == b'#' {
                glyph[dot * 2 + lean] |= 1 << pin;
            }
        }
    }
    glyph
}

/// Widths in half-dots, which are also in code order.
const ROMAN_WIDTHS: &[u8; 128] = b"\
\x0C\x0C\x0B\x0A\x06\x08\x0C\x05\x0C\x0C\x0B\x0C\x0C\x0C\x0C\x0B\
\x0A\x0B\x0C\x0C\x0C\x0C\x08\x0C\x0C\x0C\x0C\x0A\x0B\x0C\x0C\x0C\
\x0C\x05\x08\x0C\x0C\x0C\x0C\x05\x06\x06\x0C\x0C\x07\x0C\x06\x0A\
\x0C\x08\x0C\x0C\x0C\x0C\x0C\x0C\x0C\x0C\x06\x06\x0A\x0C\x0A\x0C\
\x0C\x0C\x0C\x0C\x0C\x0C\x0C\x0C\x0C\x08\x0B\x0C\x0C\x0C\x0C\x0C\
\x0C\x0C\x0C\x0C\x0C\x0C\x0C\x0C\x0A\x0C\x0A\x08\x0A\x08\x0C\x0C\
\x05\x0C\x0B\x0B\x0B\x0C\x0A\x0B\x0B\x08\x09\x0A\x08\x0C\x0B\x0C\
\x0B\x0B\x0B\x0C\x0B\x0C\x0C\x0C\x0A\x0C\x0A\x09\x05\x09\x0C\x0C";
const ITALIC_WIDTHS: &[u8; 128] = b"\
\x0B\x0B\x0B\x0B\x08\x08\x0C\x0A\x0B\x0C\x0C\x0C\x0C\x0C\x0B\x0B\
\x0C\x0B\x0C\x0C\x0C\x0B\x09\x0C\x0C\x0C\x0B\x0B\x0C\x0C\x0B\x0C\
\x0C\x0A\x0A\x0C\x0B\x0C\x0C\x05\x08\x08\x0C\x0C\x08\x0C\x07\x0A\
\x0C\x09\x0C\x0C\x0C\x0C\x0B\x0C\x0C\x0B\x08\x09\x0A\x0B\x09\x0B\
\x0C\x0C\x0C\x0C\x0C\x0C\x0C\x0C\x0C\x0A\x0C\x0C\x0A\x0C\x0C\x0C\
\x0C\x0C\x0C\x0C\x0C\x0C\x0B\x0C\x0C\x0C\x0C\x0B\x07\x0B\x0A\x0C\
\x05\x0B\x0B\x0B\x0C\x0B\x0C\x0B\x0B\x09\x0A\x0B\x09\x0B\x0A\x0B\
\x0B\x0B\x0A\x0B\x0A\x0B\x0A\x0C\x0C\x0B\x0C\x0A\x09\x0A\x0C\x0C";

/// How many half-dots the character takes in proportional spacing.
pub(crate) fn width(code: u8, italic: bool) -> u32 {
    let widths = if italic { ITALIC_WIDTHS } else { ROMAN_WIDTHS };
    u32::from(widths[usize::from(code)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sheet_holds_every_character() {
        let lines: Vec<_> = SHEET.lines().collect();
        assert_eq!(lines.len(), 79);
        for (at, line) in lines.iter().enumerate() {
            let gap = at % 10 == 9;
            assert_eq!(line.len(), if gap { 0 } else { 16 * 6 - 1 }, "line {at}");
            assert!(line.bytes().all(|dot| b"#. ".contains(&dot)), "line {at}");
        }
        for code in 0..127 {
            assert_eq!(glyph(code, false) == [0; 12], code == b' ', "{code}");
        }
    }

    #[test]
    fn no_pin_strikes_twice_in_neighbouring_half_dots() {
        for code in 0..128 {
            for italic in [false, true] {
                let glyph = glyph(code, italic);
                assert!(
                    glyph.windows(2).all(|pair| pair[0] & pair[1] == 0),
                    "{code}"
                );
            }
        }
    }

    #[test]
    fn countries_change_only_their_own_characters() {
        assert_eq!(national(b'#', 3), 6, "a pound sign in England");
        assert_eq!(national(b'~', 2), 17, "an eszett in Germany");
        assert_eq!(national(b'[', 0), b'[');
        for country in 0..COUNTRY_COUNT {
            assert_eq!(national(b'A', country), b'A');
        }
    }
}
