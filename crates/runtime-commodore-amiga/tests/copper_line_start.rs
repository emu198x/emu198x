//! Exercise the Copper where the beam enters a new line.
//!
//! The line number steps two CCKs after the horizontal count wraps, and a
//! 227-CCK line wraps between two even counts. vAmigaTS
//! `Agnus/Registers/BPLPTR/dropcpu64` and `Agnus/Copper/coprace/coprace1`
//! match Dirk W. Hoffmann's A500 photographs only with the line step in this
//! place: their CPU loops run beside the Copper's first cells of a line.

use common_commodore_amiga::driver::AmigaDriver;
use machine_commodore_amiga_a500_plus_pal::AmigaA500Plus;
use machine_commodore_amiga_a500_rev5_ntsc::AmigaA500Rev5 as AmigaA500Rev5Ntsc;
use machine_commodore_amiga_a500_rev5_pal::AmigaA500Rev5;
use machine_commodore_amiga_a500_rev6a_pal::AmigaA500Rev6A;
use machine_commodore_amiga_a1200_pal::AmigaA1200;
use motorola_68000::cpu::State;

const LIST: u32 = 0x1_0000;

/// Run a Copper list and return every cell it takes from the bus on `lines`,
/// up to count `$0A` of each, with the line's length.
fn cells_at_line_starts(
    board: &mut impl AmigaDriver,
    list: &[u16],
    lines: std::ops::Range<u16>,
) -> Vec<(u16, u16)> {
    board.cpu_base_mut().state = State::Stopped;
    board.memory_mut().set_overlay(false);
    for (index, word) in list.iter().enumerate() {
        board
            .memory_mut()
            .write_word(LIST + index as u32 * 2, *word);
    }
    board.dispatch_custom_write(0x080, (LIST >> 16) as u16);
    board.dispatch_custom_write(0x082, LIST as u16);
    board.dispatch_custom_write(0x096, 0x8280);
    board.dispatch_custom_write(0x088, 0);
    let mut cells = Vec::new();
    for _ in 0..1_000_000 {
        board.tick();
        let (v, h) = (board.agnus().vpos, board.agnus().hpos);
        if v >= lines.end {
            return cells;
        }
        if lines.contains(&v)
            && h <= 0x0a
            && board.cck_phase() == 1
            && board.copper().bus_used_this_cck
        {
            cells.push((v, h));
        }
    }
    panic!("the beam never left the lines");
}

fn check_wait(mut board: impl AmigaDriver) {
    // WAIT for line $30, one MOVE, then the end of the list.
    let list = [0x3001, 0xfffe, 0x0180, 0x0f00, 0xffff, 0xfffe];
    assert_eq!(
        cells_at_line_starts(&mut board, &list, 0x2f..0x31),
        [(0x30, 0x06), (0x30, 0x08), (0x30, 0x0a)],
    );
}

#[test]
fn a_wait_for_a_line_wakes_once_the_line_number_steps() {
    check_wait(AmigaA500Rev5::new(vec![0; 0x40000]));
    check_wait(AmigaA500Rev6A::new(vec![0; 0x40000]));
    check_wait(AmigaA500Plus::new(vec![0; 0x40000]));
    check_wait(AmigaA1200::new(vec![0; 0x80000]));
}

/// MOVEs to COLOR00 from line `$30` on, long enough to cross four lines.
fn moves_from_line_30() -> Vec<u16> {
    let mut list = vec![0x3001, 0xfffe];
    list.extend([0x0180, 0x0000].repeat(0x200));
    list.extend([0xffff, 0xfffe]);
    list
}

#[test]
fn a_fetching_copper_takes_the_cell_where_the_count_wraps_to_even() {
    let mut board = AmigaA500Rev5::new(vec![0; 0x40000]);
    assert_eq!(
        cells_at_line_starts(&mut board, &moves_from_line_30(), 0x31..0x32),
        // $01 is taken and unused. The Copper's own cells stay even.
        [1, 2, 4, 6, 8, 10].map(|h| (0x31, h)),
    );
}

#[test]
fn ntsc_lines_wrap_to_even_only_after_a_227_cck_line() {
    let mut board = AmigaA500Rev5Ntsc::new(vec![0; 0x40000]);
    let cells = cells_at_line_starts(&mut board, &moves_from_line_30(), 0x31..0x35);
    let wrap_lines: Vec<u16> = cells
        .iter()
        .filter(|(_, h)| *h == 1)
        .map(|(v, _)| *v)
        .collect();
    assert_eq!(wrap_lines.len(), 2, "{cells:x?}");
    assert_eq!(wrap_lines[1] - wrap_lines[0], 2, "every other line");
}

#[test]
fn a_parked_copper_leaves_the_wrap_cell_free() {
    let mut board = AmigaA500Rev5::new(vec![0; 0x40000]);
    let list = [0xffff, 0xfffe];
    assert_eq!(cells_at_line_starts(&mut board, &list, 0x31..0x34), []);
}
