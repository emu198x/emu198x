//! Exercise the registered Copper restart through the shared board driver.

use common_commodore_amiga::driver::AmigaDriver;
use emu198x_commodore_agnus_ocs::DmaTransferTarget;
use machine_commodore_amiga_a500_plus_pal::AmigaA500Plus;
use machine_commodore_amiga_a500_rev5_pal::AmigaA500Rev5;
use machine_commodore_amiga_a500_rev6a_pal::AmigaA500Rev6A;
use machine_commodore_amiga_a1200_pal::AmigaA1200;
use motorola_68000::cpu::State;

fn check_self_jump(mut board: impl AmigaDriver) {
    const BASE: u32 = 0x2000;
    for (jump, pointer) in [(0x088, 0x082), (0x08a, 0x086)] {
        board.cpu_base_mut().state = State::Stopped;
        board.memory_mut().set_overlay(false);
        let words = [0x0180, 0x0ff0, 0x0180, 0x0f00, jump, 0];
        for (index, word) in words.into_iter().enumerate() {
            board.memory_mut().write_word(BASE + index as u32 * 2, word);
        }
        board.dispatch_custom_write(pointer, BASE as u16);
        board.dispatch_custom_write(0x096, 0x8280);
        let mut services = Vec::new();
        let mut cpu_strobe = None;
        for _ in 0..300_000 {
            board.tick();
            let agnus = board.agnus();
            let (v, h) = (agnus.vpos, agnus.hpos);
            if board.cck_phase() != 1 {
                continue;
            }
            if v == 0x62 && h == 0x40 {
                board.dispatch_custom_write(jump, 0);
                assert_eq!(board.copper().pc, BASE);
                cpu_strobe = Some(h);
            }
            if cpu_strobe.is_some() && v == 0x62 && h > 0x40 {
                let pipeline = board.agnus().dma_pipeline();
                if let Some(transfer) = pipeline.service()
                    && pipeline.service_was_claimed()
                    && matches!(transfer.target, DmaTransferTarget::Copper { .. })
                {
                    services.push((h, transfer.address));
                    if services.len() == 17 {
                        break;
                    }
                }
            }
        }
        assert!(matches!(board.cpu_base().state, State::Stopped));
        assert_eq!(services.len(), 17);
        assert_eq!(
            services[0],
            (cpu_strobe.expect("CPU write service") + 2, BASE)
        );
        for cycle in services[..16].as_chunks::<8>().0 {
            let start = cycle[0].0;
            assert_eq!(
                cycle,
                &[
                    (start, BASE),
                    (start + 2, BASE + 2),
                    (start + 4, BASE + 4),
                    (start + 6, BASE + 6),
                    (start + 8, BASE + 8),
                    (start + 10, BASE + 10),
                    (start + 12, BASE + 12),
                    (start + 14, BASE + 14),
                ]
            );
        }
        assert_eq!(services[16], (services[0].0 + 32, BASE));
    }
}

#[test]
fn self_jump_takes_sixteen_clocks_on_all_pal_chipsets() {
    check_self_jump(AmigaA500Rev5::new(vec![0; 0x40000]));
    check_self_jump(AmigaA500Rev6A::new(vec![0; 0x40000]));
    check_self_jump(AmigaA500Plus::new(vec![0; 0x40000]));
    check_self_jump(AmigaA1200::new(vec![0; 0x80000]));
}

fn check_bitplane_collision(cpu_strobe: u16, strobe: usize, first_displaced: bool) {
    let mut board = AmigaA1200::new(vec![0; 0x80000]);
    const BASE: u32 = 0x2000;
    board.cpu_base_mut().state = State::Stopped;
    board.memory_mut().set_overlay(false);
    for (index, word) in [0x0180, 0x0ff0, 0x0180, 0x0f00, 0x08a, 0]
        .into_iter()
        .enumerate()
    {
        board.memory_mut().write_word(BASE + index as u32 * 2, word);
    }
    for (register, value) in [
        (0x082, (BASE + 8) as u16),
        (0x086, BASE as u16),
        (0x08e, 0x2c71),
        (0x090, 0x2cd1),
        (0x092, 0x0038),
        (0x094, 0x00d0),
        (0x100, 0x5200),
        (0x096, 0x8380),
    ] {
        board.dispatch_custom_write(register, value);
    }
    let mut slots = [None; 0xe3];
    for _ in 0..200_000 {
        board.tick();
        let agnus = board.agnus();
        let (v, h) = (agnus.vpos, agnus.hpos);
        if v == 0x62 && board.cck_phase() == 1 {
            if h == cpu_strobe {
                board.dispatch_custom_write(0x088, 0);
            } else if h > cpu_strobe {
                let pipeline = agnus.dma_pipeline();
                if pipeline.service_was_claimed() {
                    slots[usize::from(h)] = pipeline.service();
                }
            }
        }
        if v == 0x63 {
            break;
        }
    }

    let copper_read = |h: usize, address| {
        slots[h].is_some_and(|transfer| {
            matches!(transfer.target, DmaTransferTarget::Copper { .. })
                && transfer.address == address
        })
    };
    let plane_five = |h: usize| {
        slots[h].is_some_and(|transfer| {
            matches!(
                transfer.target,
                DmaTransferTarget::Display { reservation, .. }
                    if reservation.channel == emu198x_commodore_agnus_ocs::DisplayDmaChannel::Bitplane(4)
            )
        })
    };
    assert!(copper_read(strobe, BASE + 10));
    if first_displaced {
        assert!(plane_five(strobe + 2));
        assert!(copper_read(strobe + 4, BASE + 12));
        assert!(copper_read(strobe + 6, BASE));
    } else {
        assert!(copper_read(strobe + 2, BASE + 12));
        assert!(plane_five(strobe + 4));
        assert!(copper_read(strobe + 6, BASE + 14));
        assert!(copper_read(strobe + 8, BASE));
    }
}

#[test]
fn five_bitplanes_displace_the_first_restart_read_and_stall_the_second() {
    // Enter through the last MOVE of the loop to aim the two restart
    // stages at the same plane-five service slot ($4A) in separate runs.
    check_bitplane_collision(0x44, 0x48, true);
    check_bitplane_collision(0x40, 0x46, false);
}

fn check_line_start_restart(mut board: impl AmigaDriver) {
    // vAmigaTS jump1: the three-MOVE loop gains one slot whenever its
    // restart's first read takes the line's first Copper cell. Dirk W.
    // Hoffmann's photo repeats the stripes every seven lines, not eight.
    const BASE: u32 = 0x2000;
    board.cpu_base_mut().state = State::Stopped;
    board.memory_mut().set_overlay(false);
    for (index, word) in [0x0180, 0x0ff0, 0x0180, 0x0f00, 0x08a, 0]
        .into_iter()
        .enumerate()
    {
        board.memory_mut().write_word(BASE + index as u32 * 2, word);
    }
    board.dispatch_custom_write(0x086, BASE as u16);
    board.dispatch_custom_write(0x096, 0x8280);
    let mut strobed = false;
    let mut services = Vec::new();
    for _ in 0..2_000_000 {
        board.tick();
        let agnus = board.agnus();
        let (v, h) = (agnus.vpos, agnus.hpos);
        if board.cck_phase() != 1 {
            continue;
        }
        if !strobed && v == 0x62 && h == 0x40 {
            board.dispatch_custom_write(0x08a, 0);
            strobed = true;
        }
        if v > 0x72 {
            break;
        }
        let pipeline = board.agnus().dma_pipeline();
        if strobed
            && v >= 0x63
            && let Some(transfer) = pipeline.service()
            && pipeline.service_was_claimed()
            && matches!(transfer.target, DmaTransferTarget::Copper { .. })
        {
            services.push((v, h, transfer.address));
        }
    }
    assert!(matches!(board.cpu_base().state, State::Stopped));

    let mut line_start = 0;
    let mut line_end = 0;
    for (index, &(v, h, address)) in services.iter().enumerate() {
        if address != BASE + 10 || index + 4 >= services.len() {
            continue;
        }
        let next = &services[index + 1..index + 5];
        if h == 0xe2 {
            // The Copper claims the wrap cell at $01 without using it. The
            // single restart read at $02 loads COP2LC.
            assert_eq!(
                next[..3],
                [
                    (v + 1, 0x01, 0),
                    (v + 1, 0x02, BASE + 12),
                    (v + 1, 0x04, BASE)
                ]
            );
            line_start += 1;
        } else if h == 0xde {
            // A restart that finishes on the old line keeps both reads.
            assert_eq!(
                next,
                [
                    (v, 0xe0, BASE + 12),
                    (v, 0xe2, BASE + 14),
                    (v + 1, 0x01, 0),
                    (v + 1, 0x02, BASE)
                ]
            );
            line_end += 1;
        }
    }
    assert!(line_start >= 2 && line_end >= 2, "{line_start} {line_end}");
}

#[test]
fn a_restart_read_at_line_start_completes_the_jump_on_all_pal_chipsets() {
    check_line_start_restart(AmigaA500Rev5::new(vec![0; 0x40000]));
    check_line_start_restart(AmigaA500Rev6A::new(vec![0; 0x40000]));
    check_line_start_restart(AmigaA500Plus::new(vec![0; 0x40000]));
    check_line_start_restart(AmigaA1200::new(vec![0; 0x80000]));
}
