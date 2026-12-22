//! ROM-free control for the documented low-resolution fetch and a Copper
//! DIWSTOP write based on onoff1. Run with --nocapture for the stage trace.
//! Dirk W. Hoffmann's vAmigaTS onoff1 fixture (119af0adc097), line $86,
//! is photographed on PAL A500 OCS, A500 ECS and A1200. The photographs
//! constrain the last displayed word. The hpos values below are Emu198x's
//! Agnus positions when each stage is observed at board CCK phase 1.

use common_commodore_amiga::DeniseChip;
use common_commodore_amiga::denise::Denise;
use common_commodore_amiga::driver::AmigaDriver;
use emu198x_commodore_agnus_ocs::{DisplayDmaChannel, DmaAddressStage, DmaTransferTarget};
use machine_commodore_amiga_a500_plus_pal::AmigaA500Plus;
use machine_commodore_amiga_a500_rev5_pal::AmigaA500Rev5;
use machine_commodore_amiga_a500_rev6a_pal::AmigaA500Rev6A;
use machine_commodore_amiga_a1000_pal::AmigaA1000;
use machine_commodore_amiga_a1200_pal::AmigaA1200;
use motorola_68000::cpu::State;

const LINE: u16 = 0x86;
const PLANE: u32 = 0x10000;
const COPPER: u32 = 0x2000;
const WORDS: usize = 20;
const MODULO: u16 = 12;

#[derive(Clone, Copy, Debug)]
enum Window {
    Open,
    LineStartClose,
    CopperClose(u16),
    CopperReopen,
}

fn pattern(index: usize) -> u16 {
    0x8101 ^ (index as u16).wrapping_mul(0x053b)
}

fn observe<M, C>(name: &str, mut machine: M, denise: fn(&M) -> &Denise<C>, window: Window)
where
    M: AmigaDriver,
    C: DeniseChip,
{
    let close_wait = match window {
        Window::CopperClose(wait) => Some(wait),
        Window::CopperReopen => Some(0x8671),
        _ => None,
    };
    let line_start_close = matches!(window, Window::LineStartClose);
    machine.cpu_base_mut().state = State::Stopped;
    machine.memory_mut().set_overlay(false);
    for index in 0..WORDS {
        machine
            .memory_mut()
            .write_word(PLANE + 2 * index as u32, pattern(index));
    }

    // Both lists exercise the same Copper WAIT and move. The control writes
    // the existing stop value, while the trigger matches the current line.
    let mut copper = vec![
        close_wait.unwrap_or(0x8671),
        0xfffe,
        0x0090,
        if close_wait.is_some() || line_start_close {
            0x86c7
        } else {
            0xf4c7
        },
    ];
    if matches!(window, Window::CopperReopen) {
        copper.extend([0x86b1, 0xfffe, 0x0090, 0xf4c7]);
    }
    copper.extend([0xffff, 0xfffe]);
    for (index, word) in copper.into_iter().enumerate() {
        machine
            .memory_mut()
            .write_word(COPPER + 2 * index as u32, word);
    }
    for (reg, value) in [
        (0x08e, if line_start_close { 0x8581 } else { 0x8681 }), // DIWSTRT
        (0x090, if line_start_close { 0x86c7 } else { 0xf4c7 }), // DIWSTOP
        (0x092, 0x0038),                                         // DDFSTRT
        (0x094, 0x00d0),                                         // DDFSTOP
        (0x0e0, 0x0001),                                         // BPL1PTH
        (0x0e2, 0x0000),                                         // BPL1PTL
        (0x108, MODULO),                                         // BPL1MOD
        (0x100, 0x1200),                                         // one low-res plane
        (0x180, 0),
        (0x182, 0xfff),
        (0x080, 0),
        (0x082, COPPER as u16),
        (0x096, 0x8380), // master, bitplanes, Copper
        (0x088, 0),      // COPJMP1
    ] {
        machine.dispatch_custom_write(reg, value);
    }

    let mut services = Vec::new();
    let mut reservations = Vec::new();
    let mut addresses = Vec::new();
    let mut close_h = None;
    let mut reopen_h = None;
    let mut payloads = Vec::new();
    let mut deliveries = Vec::new();
    let mut previous_window = None;
    let mut last_pending = None;
    let mut reached_next_line = false;
    println!(
        "{name} {window:?} {:?}",
        machine.agnus().diagnostic_snapshot().identity
    );
    for _ in 0..100_000 {
        machine.tick();
        let agnus = machine.agnus();
        if agnus.vpos == LINE + 1 && agnus.hpos >= 8 {
            reached_next_line = true;
            break;
        }
        if agnus.vpos != LINE {
            continue;
        }
        let h = agnus.hpos;
        let live_window = (agnus.diwstop, agnus.vertical_diw_active());
        if previous_window.replace(live_window) != Some(live_window) {
            println!(
                "  h={h:02X} phase={} DIWSTOP={:04X} vertical={}",
                machine.cck_phase(),
                live_window.0,
                live_window.1
            );
            if live_window == (0x86c7, false) && close_h.is_none() {
                close_h = Some(h);
            }
            if close_h.is_some() && live_window == (0xf4c7, true) {
                reopen_h = Some(h);
            }
        }
        let pipeline = agnus.dma_pipeline();
        if machine.cck_phase() == 1 {
            if let Some(reservation) = pipeline.reservation()
                && reservation.channel == DisplayDmaChannel::Bitplane(0)
            {
                println!("  h={h:02X} reserve {reservation:?}");
                reservations.push((h, reservation.add_modulo));
            }
            if let Some(DmaAddressStage::Transfer(transfer)) = pipeline.address()
                && let DmaTransferTarget::Display {
                    reservation,
                    pointer_modulo,
                } = transfer.target
                && reservation.channel == DisplayDmaChannel::Bitplane(0)
            {
                println!(
                    "  h={h:02X} address={:05X} modulo={pointer_modulo}",
                    transfer.address
                );
                addresses.push((h, transfer.address, pointer_modulo));
            }
            if let Some(transfer) = pipeline.service()
                && pipeline.service_was_claimed()
                && let DmaTransferTarget::Display {
                    reservation,
                    pointer_modulo,
                } = transfer.target
                && reservation.channel == DisplayDmaChannel::Bitplane(0)
            {
                println!(
                    "  h={h:02X} service address={:05X} modulo={pointer_modulo}",
                    transfer.address
                );
                services.push((h, transfer.address, pointer_modulo));
            }
        }
        let pending = denise(&machine)
            .board_pipeline_diagnostic_snapshot()
            .pending_bitplane_dma;
        if pending != last_pending {
            if let Some(payload) = pending {
                payloads.push((h, payload.words[0]));
            } else {
                deliveries.push(h);
            }
            println!(
                "  h={h:02X} phase={} Denise pending {last_pending:?} -> {pending:?}",
                machine.cck_phase()
            );
            last_pending = pending;
        }
    }
    assert!(reached_next_line, "{name} did not reach the test line");
    assert!(matches!(machine.cpu_base().state, State::Stopped));
    assert_eq!(close_h.is_some(), close_wait.is_some() || line_start_close);
    assert_eq!(reopen_h.is_some(), matches!(window, Window::CopperReopen));
    let denise = denise(&machine);
    let (width, _) = denise.framebuffer_size();
    let row_offset = usize::from((LINE - 0x19) * 2) * width as usize;
    let row = &denise.framebuffer()[row_offset..row_offset + width as usize];
    let white = |pixel: &u32| pixel & 0x00ff_ffff == 0x00ff_ffff;
    println!(
        "  {name} {window:?} services={} pointer={:05X} first_white={:?} last_white={:?}",
        services.len(),
        machine.agnus().bpl_pt[0],
        row.iter().position(white),
        row.iter().rposition(white)
    );

    assert_eq!(payloads.len(), services.len());
    assert_eq!(deliveries.len(), services.len());
    assert_eq!(reservations.len(), services.len());
    assert_eq!(addresses.len(), services.len());
    for (index, ((&(service_h, address, modulo), &(payload_h, word)), &delivery_h)) in
        services.iter().zip(&payloads).zip(&deliveries).enumerate()
    {
        assert_eq!(address, PLANE + 2 * index as u32);
        assert_eq!(reservations[index], (service_h - 2, modulo != 0));
        assert_eq!(addresses[index], (service_h - 1, address, modulo));
        assert_eq!((payload_h, word), (service_h, pattern(index)));
        assert_eq!(delivery_h, service_h + 1);
    }

    if line_start_close {
        assert!(close_h.is_some_and(|h| h <= 2), "{name} {close_h:?}");
        assert!(services.is_empty(), "{name} fetched on a closed line");
        assert_eq!(
            machine.agnus().bpl_pt[0],
            PLANE + 2 * WORDS as u32 + u32::from(MODULO)
        );
    } else if matches!(window, Window::CopperReopen) {
        assert_eq!(close_h, Some(0x76));
        assert_eq!(reopen_h, Some(0xb6));
        assert_eq!(
            &services[7..],
            &[
                (0x7b, PLANE + 14, 0),
                (0xc3, PLANE + 16, 0),
                (0xcb, PLANE + 18, i32::from(MODULO)),
            ],
            "{name} reopened DDF run"
        );
        assert_eq!(machine.agnus().bpl_pt[0], PLANE + 20 + u32::from(MODULO));
    } else if let Some(wait) = close_wait {
        let (expected_close, expected_words, expected_edge) =
            match (wait, C::OUTPUT_SAMPLES_PER_LORES) {
                (0x866f, 4) => (0x74, 7, 611),
                (0x8671, 4) => (0x76, 8, 667),
                (0x866f, _) => (0x74, 7, 305),
                (0x8671, _) => (0x76, 8, 333),
                _ => unreachable!("unexpected fixture WAIT"),
            };
        assert_eq!(close_h, Some(expected_close), "{name}");
        assert_eq!(services.len(), expected_words, "{name}");
        let expected_service = if wait == 0x8671 { 0x7b } else { 0x73 };
        assert_eq!(
            services.last(),
            Some(&(expected_service, PLANE + 2 * (expected_words - 1) as u32, 0))
        );
        assert_eq!(machine.agnus().bpl_pt[0], PLANE + 2 * expected_words as u32);
        assert_eq!(row.iter().rposition(white), Some(expected_edge), "{name}");
    } else {
        assert_eq!(services.len(), WORDS, "{name} ordinary line");
        for (index, &(_, _, modulo)) in services.iter().enumerate() {
            assert_eq!(
                modulo,
                if index == WORDS - 1 {
                    i32::from(MODULO)
                } else {
                    0
                }
            );
        }
        assert_eq!(
            machine.agnus().bpl_pt[0],
            PLANE + 2 * WORDS as u32 + u32::from(MODULO)
        );
        // Compare interior words so crop and the position of the first pixel
        // cannot determine whether the serializer emitted the right bits.
        let bits: Vec<_> = (1..WORDS - 1)
            .flat_map(|index| {
                (0..16)
                    .rev()
                    .map(move |bit| pattern(index) & (1 << bit) != 0)
            })
            .collect();
        let samples: Vec<_> = row.iter().map(white).collect();
        assert!(
            [2, 4]
                .into_iter()
                .any(
                    |scale| samples.windows(bits.len() * scale).any(|window| window
                        .iter()
                        .enumerate()
                        .all(|(i, &value)| value == bits[i / scale]))
                ),
            "{name} serialized pixel stream"
        );
    }
}

#[test]
fn documented_fetch_and_copper_close_on_pal_boards() {
    for window in [
        Window::Open,
        Window::CopperClose(0x866f),
        Window::CopperClose(0x8671),
        Window::LineStartClose,
    ] {
        observe(
            "A1000",
            AmigaA1000::new(vec![0; 0x40000]),
            AmigaA1000::denise,
            window,
        );
        observe(
            "A500 Rev 5",
            AmigaA500Rev5::new(vec![0; 0x40000]),
            AmigaA500Rev5::denise,
            window,
        );
        observe(
            "A500 Rev 6A",
            AmigaA500Rev6A::new(vec![0; 0x40000]),
            AmigaA500Rev6A::denise,
            window,
        );
        observe(
            "A500+",
            AmigaA500Plus::new(vec![0; 0x40000]),
            AmigaA500Plus::denise,
            window,
        );
        observe(
            "A1200",
            AmigaA1200::new(vec![0; 0x80000]),
            AmigaA1200::denise,
            window,
        );
    }
    observe(
        "A500 Rev 6A",
        AmigaA500Rev6A::new(vec![0; 0x40000]),
        AmigaA500Rev6A::denise,
        Window::CopperReopen,
    );
}
