//! Exercise the Copper's restart at the start of each frame.

use common_commodore_amiga::driver::AmigaDriver;
use emu198x_commodore_agnus_ocs::DmaTransferTarget;
use machine_commodore_amiga_a500_plus_pal::AmigaA500Plus;
use machine_commodore_amiga_a500_rev5_pal::AmigaA500Rev5;
use machine_commodore_amiga_a500_rev6a_pal::AmigaA500Rev6A;
use machine_commodore_amiga_a1200_pal::AmigaA1200;
use motorola_68000::cpu::State;

/// Run a list of COLOR00 MOVEs into the frame boundary and return the Copper
/// reads serviced on line 0 up to `$0A`.
fn line_zero_reads(mut board: impl AmigaDriver) -> Vec<(u16, u32)> {
    const RESTART: u32 = 0x2000;
    const OLD: u32 = 0x1_0000;
    board.cpu_base_mut().state = State::Stopped;
    board.memory_mut().set_overlay(false);
    for index in 0..0x1_0000 {
        board
            .memory_mut()
            .write_word(OLD + index * 2, if index & 1 == 0 { 0x0180 } else { 0 });
    }
    for (index, word) in [0x0180, 0x0ff0, 0x0180, 0x0f00].into_iter().enumerate() {
        board
            .memory_mut()
            .write_word(RESTART + index as u32 * 2, word);
    }
    board.dispatch_custom_write(0x080, (RESTART >> 16) as u16);
    board.dispatch_custom_write(0x082, RESTART as u16);
    board.dispatch_custom_write(0x084, (OLD >> 16) as u16);
    board.dispatch_custom_write(0x086, OLD as u16);
    board.dispatch_custom_write(0x096, 0x8280);
    board.dispatch_custom_write(0x08a, 0);

    let mut left_line_zero = false;
    let mut reads = Vec::new();
    for _ in 0..2_000_000 {
        board.tick();
        let agnus = board.agnus();
        let (v, h) = (agnus.vpos, agnus.hpos);
        left_line_zero |= v != 0;
        if !left_line_zero || v != 0 || board.cck_phase() != 1 {
            continue;
        }
        if h > 0x0a {
            break;
        }
        let pipeline = agnus.dma_pipeline();
        if let Some(transfer) = pipeline.service()
            && pipeline.service_was_claimed()
            && matches!(transfer.target, DmaTransferTarget::Copper { .. })
        {
            reads.push((h, transfer.address));
        }
    }
    assert!(matches!(board.cpu_base().state, State::Stopped));
    reads
}

fn check_restart(board: impl AmigaDriver) {
    let reads = line_zero_reads(board);
    assert_eq!(reads.len(), 4, "{reads:x?}");
    let old = reads[0].1;
    assert!(old >= 0x1_0000, "the restart read uses the old list");
    assert_eq!(
        reads,
        [(0x04, old), (0x06, 0x2000), (0x08, 0x2002), (0x0a, 0x2004),]
    );
}

#[test]
fn vertical_blank_restart_waits_a_cell_then_reads_once_on_all_pal_chipsets() {
    check_restart(AmigaA500Rev5::new(vec![0; 0x40000]));
    check_restart(AmigaA500Rev6A::new(vec![0; 0x40000]));
    check_restart(AmigaA500Plus::new(vec![0; 0x40000]));
    check_restart(AmigaA1200::new(vec![0; 0x80000]));
}
