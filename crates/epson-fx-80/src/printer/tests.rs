use std::collections::BTreeSet;

use super::*;

/// Where the pins have struck in the line buffer.
fn struck(printer: &Printer) -> BTreeSet<(u32, u32)> {
    let places = printer.line.iter();
    places.map(|strike| (strike.across, strike.down)).collect()
}

/// A printer that has taken `bytes`.
fn after(bytes: &[u8]) -> Printer {
    let mut printer = Printer::default();
    assert!(printer.print(bytes).is_empty(), "no sheet is done");
    printer
}

/// Everywhere the pins of `text` strike, and where the head stops.
fn typed(text: &[u8]) -> (BTreeSet<(u32, u32)>, u32) {
    let printer = after(text);
    (struck(&printer), printer.across)
}

/// The pages `bytes` print.
fn pages(bytes: &[u8]) -> Vec<Sheet> {
    let mut printer = Printer::default();
    let mut pages = printer.print(bytes);
    pages.extend(std::iter::from_fn(|| printer.finish()));
    pages
}

/// The pixel in the middle of a dot, from a sheet's picture, as red, green and
/// blue.
fn pixel(sheet: &Sheet, across: u32, down: u32) -> [u8; 3] {
    let file = sheet.png().expect("a picture");
    let mut reader = png::Decoder::new(std::io::Cursor::new(file))
        .read_info()
        .expect("a PNG");
    let mut picture = vec![0; reader.output_buffer_size().expect("its size")];
    let info = reader.next_frame(&mut picture).expect("its pixels");
    assert_eq!((info.width, info.height), (sheet.width(), sheet.height()));
    let channels = info.color_type.samples();
    let at = ((down * 5 / 3 + 2) * info.width + 90 + across / 2 + 2) as usize * channels;
    match info.color_type {
        png::ColorType::Grayscale => [picture[at]; 3],
        _ => [picture[at], picture[at + 1], picture[at + 2]],
    }
}

#[test]
fn a_letter_is_five_dots_wide_and_seven_pins_high() {
    let (struck, across) = typed(b"E");
    let mut expected = BTreeSet::new();
    for pin in 0..7 {
        expected.insert((0, pin * 3));
    }
    for dot in 1..5 {
        expected.extend([(dot * 12, 0), (dot * 12, 18)]);
    }
    expected.extend([(12, 9), (24, 9), (36, 9)]);
    assert_eq!(struck, expected);
    assert_eq!(across, 72, "ten to the inch");
}

#[test]
fn each_pitch_has_its_width_and_the_strongest_wins() {
    for (codes, width) in [
        (&b"\x1BM"[..], 60),
        (b"\x0F", 42),
        (b"\x1B\x0F", 42),
        (b"\x0F\x12", 72),
        (b"\x1BM\x1BP", 72),
        (b"\x1BM\x0F", 60),
        (b"\x1BM\x0F\x1BP", 42),
        (b"\x0F\x1BE", 72),
        (b"\x1BM\x1Bp1", 60),
        (b"\x0E", 144),
        (b"\x0E\x14", 72),
        (b"\x1BW1\x14", 144),
        (b"\x1BW\x01\x1BW\x00", 72),
        (b"\x0F\x1BW1", 84),
        (b"\x1B!A", 60),
        (b"\x1B!$", 84),
        (b"\x1B!\x20\x1B!@", 72),
        (b"\x1Bp1", 12 * 6),
        (b"\x1Bp1\x1B4", 12 * 6),
    ] {
        assert_eq!(typed(&[codes, b"E"].concat()).1, width, "{codes:x?}");
    }
    assert_eq!(typed(b"\x1Bp1i").1, 8 * 6, "proportional");
    assert_eq!(typed(b"\x1Bp1\xE9").1, 9 * 6, "and italic");
    assert_eq!(typed(b"\x0EE\nE").1, 72, "only until the end of the line");
}

#[test]
fn a_hundred_and_thirty_seven_compressed_characters_fit_a_line() {
    let printer = after(&[&b"\x0F"[..], &[b'.'; 137]].concat());
    assert_eq!(printer.down, 0);
    let printer = after(&[&b"\x0F"[..], &[b'.'; 138]].concat());
    assert_eq!(
        (printer.down, printer.across),
        (36, 42),
        "the last is on the next"
    );
}

#[test]
fn weights_strike_again_beside_or_below() {
    let plain = typed(b"E").0;
    let moved = |right, down| plain.iter().map(move |at| (at.0 + right, at.1 + down));
    let with = |extra: BTreeSet<_>| plain.union(&extra).copied().collect::<BTreeSet<_>>();
    assert_eq!(typed(b"\x1BEE").0, with(moved(6, 0).collect()));
    assert_eq!(typed(b"\x1BGE").0, with(moved(0, 1).collect()));
    assert_eq!(typed(b"\x1BEE\x1BF\x18E").0, plain);
    assert_eq!(typed(b"\x1BG\x1BHE").0, plain);
}

#[test]
fn italics_lean_and_repeat_in_the_upper_codes() {
    let (italic, across) = typed(b"\x1B4E");
    assert_eq!(across, 72);
    assert_ne!(italic, typed(b"E").0);
    assert!(italic.contains(&(12, 0)) && italic.contains(&(0, 18)));
    assert_eq!(typed(&[b'E' | 0x80]).0, italic);
    assert_eq!(typed(b"\x1B4\x1B5E"), typed(b"E"));
}

#[test]
fn script_is_half_as_high_and_struck_twice() {
    let rows = |text| -> BTreeSet<u32> { typed(text).0.iter().map(|at| at.1).collect() };
    assert_eq!(rows(b"\x1BS0I").last(), Some(&10));
    assert_eq!(rows(b"\x1BS\x01I").first(), Some(&12));
    assert!(rows(b"\x1BS0I").contains(&1), "a step below the first");
    assert_eq!(typed(b"\x1BS0\x1BTI"), typed(b"I"));
}

#[test]
fn an_underline_runs_under_spaces_but_not_tabs() {
    let (dots, _) = typed(b"\x1B-1 \x1B-0 ");
    let line: BTreeSet<_> = (0..6).map(|dot| (dot * 12, 24)).collect();
    assert_eq!(dots, line);
    assert!(typed(b"\x1B-\x01\t").0.is_empty());
}

#[test]
fn a_country_changes_its_own_characters() {
    assert_eq!(typed(b"\x1BR\x03#"), typed(b"\x1BI1\x06"), "a pound sign");
    assert_eq!(typed(b"\x1BR\x03\x1BR\x00#"), typed(b"#"));
    assert_eq!(typed(b"\x1BR\x09#"), typed(b"#"), "there is no ninth");
    assert!(typed(b"\x06").0.is_empty(), "not printable until asked for");
    assert!(typed(b"\x86").0.is_empty());
    assert!(!typed(b"\x1B6\x86").0.is_empty());
}

#[test]
fn tabs_and_backspaces_move_the_head() {
    for (bytes, across) in [
        (&b"\t"[..], 8 * 72),
        (b"12345678\t", 16 * 72),
        (b"\x0F\t", 8 * 72),
        (b"\x1BD\x05\x0A\x00\t\t", 10 * 72),
        (b"\x1BD\x05\x0A\x00\t\t\t", 10 * 72),
        (b"\x1BD\x05\x05\t\t", 5 * 72),
        (b"\x1BD\x00\t", 0),
        (b"\x1BM\x1BD\x05\x00\x1BP\t", 5 * 60),
        (b"ab\x08", 72),
        (b"\x08", 0),
        (b"ab\r", 0),
        (b"ab\x7F", 72),
        (b"ab\x18", 0),
        (b"\x1Bl\x0A", 720),
        (b"\x1Bl\x0A\t", 18 * 72),
        (b"\x1Bl\x0Aab\r", 720),
        (b"\x1B$\x3C\x00", 720),
        (b"ab\x1B\\\xF4\xFF", 72),
        (b"\x1B\\\x01\x00", 6),
    ] {
        assert_eq!(after(bytes).across, across, "{bytes:x?}");
    }
    assert_eq!(
        typed(b"ab\x7F").0,
        typed(b"a").0,
        "the letter is taken back"
    );
    assert!(typed(b"ab\x18").0.is_empty());
}

#[test]
fn a_full_line_goes_on_to_the_next() {
    let printer = after(&[b'a'; 81]);
    assert_eq!((printer.across, printer.down), (72, 36));
    let printer = after(&[&b"\x1BQ\x28"[..], &[b'a'; 41]].concat());
    assert_eq!((printer.across, printer.down), (72, 36), "at the margin");
}

#[test]
fn line_spacing_moves_the_paper() {
    for (bytes, down) in [
        (&b"\n"[..], 36),
        (b"\r", 0),
        (b"\x1B0\n", 27),
        (b"\x1B1\n", 21),
        (b"\x1BA\x08\n", 24),
        (b"\x1B3\x18\n", 24),
        (b"\x1B3\x18\x1B2\n", 36),
        (b"\x1BJ\x05", 5),
        (b"\x1BJ\x05\x1Bj\x02", 3),
        (b"\x1Bj\x05", 0),
        (b"\x0B", 72),
        (b"\n\x0B\x0B", 144),
        (b"\x1BB\x05\x0A\x00\x0B\x0B", 360),
        (b"\x1BB\x00\x0B", 0),
        (b"\x1Bb\x02\x03\x00\x1B/\x02\x0B", 108),
    ] {
        assert_eq!(after(bytes).down, down, "{bytes:x?}");
    }
    let printer = after(b"ab\x1BJ\x05");
    assert_eq!(printer.across, 144, "the head stays where it is");
}

#[test]
fn a_sheet_ends_where_its_form_does() {
    let page = |text: &[u8]| pages(text).len();
    assert_eq!(page(b""), 0);
    assert_eq!(page(b"\x0C\x0C"), 0, "blank sheets are left out");
    assert_eq!(page(b"a\x0Cb"), 2);
    assert_eq!(page(&[&b"a"[..], &[b'\n'; 65], b"b"].concat()), 1);
    assert_eq!(page(&[&b"a"[..], &[b'\n'; 66], b"b"].concat()), 2);
    assert_eq!(page(&[&b"\x1BC\x0A"[..], &b"a\n".repeat(20)].concat()), 2);
    assert_eq!(page(&[&b"\x1BN\x06"[..], &b"a\n".repeat(66)].concat()), 2);
    assert_eq!(page(b"\x1BB\x05\x00\x0B\x0Ba"), 1);
    let sheet = &pages(b"a")[0];
    assert_eq!((sheet.width(), sheet.height()), (3060, 3960));
    assert_eq!(pages(b"\x1BC\x00\x0Ca")[0].height(), 12 * 360);
    assert_eq!(pages(b"\x1BC\x00\x17a")[0].height(), 3960, "too long");
}

#[test]
fn a_form_is_set_from_the_first_line_and_then_keeps_to_its_sheet() {
    let printer = after(b"\n\n\x1BC\x42");
    assert_eq!(printer.down, 0);
    let printer = after(b"a\n\n\x1B@");
    assert_eq!(printer.down, 72);
    let pages = pages(b"a\n\x1BC\x00\x05\x0Cb");
    let heights: Vec<_> = pages.iter().map(Sheet::height).collect();
    assert_eq!(heights, [3960, 5 * 360]);
}

#[test]
fn a_line_over_the_edge_carries_on_overleaf() {
    // The pins start 4/72 inch above the edge.
    let text = [&b"\x1BJ\xFF".repeat(9)[..], b"\x1BJ\x45\x1BK\x01\x00\xFF"].concat();
    let pages = pages(&text);
    assert_eq!(pages.len(), 2);
    let (edge, black) = (11 * 216, [0; 3]);
    assert_eq!(pixel(&pages[0], 0, edge - 12), black);
    assert_eq!(pixel(&pages[0], 0, edge - 3), black);
    assert_eq!(pixel(&pages[1], 0, 0), black);
    assert_eq!(pixel(&pages[1], 0, 9), black);
    assert_eq!(pixel(&pages[1], 0, 15), [255; 3]);
}

#[test]
fn a_reset_puts_everything_back() {
    let printer = after(
        b"\x1BM\x1B4\x1BG\x1B-1\x1BS0\x1BR\x01\x1Br\x02\x1B3\x05\x1Bl\x05\x1BD\x01\x00\x1BC\x0Aab\x1B@",
    );
    assert!(printer.line.is_empty());
    assert_eq!(printer.length, 11 * 216);
    let mut printer = printer;
    printer.print(b"#");
    assert_eq!(struck(&printer), typed(b"#").0);
    assert!(printer.line.iter().all(|strike| strike.ink == BLACK));
}

#[test]
fn graphics_columns_have_the_top_pin_in_the_top_bit() {
    for (mode, spacing) in [(0, 12), (1, 6), (4, 9), (5, 10), (6, 8), (7, 5)] {
        let (dots, across) = typed(&[0x1B, b'*', mode, 3, 0, 0x80, 0x01, 0xC0]);
        let expected = [(0, 0), (spacing, 21), (2 * spacing, 0), (2 * spacing, 3)];
        assert_eq!(dots, BTreeSet::from(expected), "mode {mode}");
        assert_eq!(across, 3 * spacing);
    }
    for (letter, spacing) in [(b'K', 12), (b'L', 6), (b'Y', 6), (b'Z', 3)] {
        assert_eq!(after(&[0x1B, letter, 1, 0, 0xFF]).across, spacing);
    }
    assert_eq!(after(b"\x1B?K\x04\x1BK\x01\x00\xFF").across, 9);
    assert_eq!(
        after(&[b"\x1BL\x00\x01", &[0x1B; 256][..], b"a"].concat()).across,
        1608
    );
}

#[test]
fn a_pin_rests_for_a_column_at_the_faster_speeds() {
    for mode in [2, 3] {
        let (dots, _) = typed(&[0x1B, b'*', mode, 4, 0, 0x80, 0xC0, 0x80, 0x80]);
        let spacing = if mode == 2 { 6 } else { 3 };
        let expected = [(0, 0), (spacing, 3), (2 * spacing, 0)];
        assert_eq!(dots, BTreeSet::from(expected), "mode {mode}");
    }
}

#[test]
fn nine_pin_graphics_take_two_bytes_a_column() {
    let (dots, across) = typed(b"\x1B^\x01\x02\x00\x80\x01\x01\xFE");
    assert_eq!(dots, BTreeSet::from([(0, 0), (0, 24), (6, 21)]));
    assert_eq!(across, 12);
}

#[test]
fn graphics_past_the_margin_are_lost() {
    // A line of 40 characters is 240 columns long.
    let text = [&b"\x1BQ\x28\x1BK\xF2\x00"[..], &[0x80; 242]].concat();
    let printer = after(&text);
    assert_eq!(printer.line.len(), 240);
    assert_eq!(
        (printer.across, printer.down),
        (2880, 0),
        "and wrap nothing"
    );
}

#[test]
fn a_character_can_be_your_own() {
    let define = b"\x1B&\x00AB\x80\xFF\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\xFF\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";
    let own = [&define[..], b"\x1B%\x01\x00"].concat();
    let column = |top: u32| (0..8).map(move |pin| (0, top + pin * 3)).collect();
    assert_eq!(typed(&[&own[..], b"A"].concat()).0, column(0));
    assert_eq!(
        typed(&[&own[..], b"B"].concat()).0,
        column(3),
        "the lower pins"
    );
    assert_eq!(typed(&[&own[..], b"E"].concat()), typed(b"E"));
    assert_eq!(
        typed(&[&define[..], b"A"].concat()),
        typed(b"A"),
        "not chosen"
    );
    let back = typed(&[&own[..], b"\x1B:\x00\x00\x00A"].concat());
    assert_eq!(back, typed(b"A"));
}

#[test]
fn a_seven_bit_computer_can_reach_the_upper_codes() {
    assert_eq!(typed(b"\x1B>E"), typed(&[b'E' | 0x80]));
    assert_eq!(typed(&[0x1B, b'=', b'E' | 0x80]), typed(b"E"));
    assert_eq!(typed(&[0x1B, b'>', b'E', 0x1B, b'#', b'E']).1, 144);
    assert_eq!(typed(&[0x9B, b'M' | 0x80, b'E']), typed(b"\x1BME"));
}

#[test]
fn a_page_is_the_same_however_the_bytes_arrive() {
    let text = b"\x1BE\x1BD\x05\x0A\x00\tHello\x1BK\x02\x00\x1B\x1B\x1BC\x00\x06!\x0C";
    let mut printer = Printer::default();
    let slowly: Vec<_> = text
        .iter()
        .flat_map(|&byte| printer.print(&[byte]))
        .collect();
    let at_once = Printer::default().print(text);
    assert_eq!((slowly.len(), at_once.len()), (1, 1));
    assert_eq!(
        slowly[0].png().expect("PNG"),
        at_once[0].png().expect("PNG")
    );
}

#[test]
fn colours_mix_on_the_paper_and_black_stays_grey() {
    // A dot in each colour, half an inch apart, then yellow over the cyan one.
    let text = b"\x1Br\x01\x1BK\x01\x00\x80\x1B$\x1E\x00\x1Br\x02\x1BK\x01\x00\x80\
                 \x1B$\x3C\x00\x1Br\x06\x1BK\x01\x00\x80\r\x1B$\x1E\x00\x1Br\x04\x1BK\x01\x00\x80";
    let sheet = &pages(text)[0];
    assert_eq!(pixel(sheet, 0, 0), [236, 0, 140], "magenta");
    let [red, green, blue] = pixel(sheet, 360, 0);
    assert!(red == 0 && green > 150 && blue < 5, "{red} {green} {blue}");
    assert_eq!(pixel(sheet, 720, 0), [red, green, blue], "green is both");
    assert_eq!(pixel(sheet, 1000, 0), [255; 3]);
    let black = pages(b"E")[0].png().expect("PNG");
    assert_eq!(black[25], 0, "a greyscale picture");
}

#[test]
fn strange_bytes_do_no_harm() {
    // Every command with every first value, cut off or not, then some noise.
    let mut printer = Printer::default();
    for letter in 0..=255 {
        for value in (0..=255).step_by(15) {
            printer.print(&[0x1B, letter, value, value, 1, 2, 3, b'a', b'\n']);
        }
    }
    let mut noise = 1_u32;
    for _ in 0..50_000 {
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        printer.print(&[(noise >> 24) as u8]);
    }
    printer.finish();
}
