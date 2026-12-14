//! ROM-free control for the documented low-resolution fetch and a Copper
//! DIWSTOP write based on onoff1. Run with --nocapture for the stage trace.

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

fn pattern(index: usize) -> u16 {
    0x8101 ^ (index as u16).wrapping_mul(0x053b)
}

fn observe<M, C>(name: &str, mut machine: M, denise: fn(&M) -> &Denise<C>, close_wait: Option<u16>)
where
    M: AmigaDriver,
    C: DeniseChip,
{
    let close = close_wait.is_some();
    machine.cpu_base_mut().state = State::Stopped;
    machine.memory_mut().set_overlay(false);
    for index in 0..WORDS {
        machine
            .memory_mut()
            .write_word(PLANE + 2 * index as u32, pattern(index));
    }

    // Both lists exercise the same Copper WAIT and move. The control writes
    // the existing stop value, while the trigger matches the current line.
    for (index, word) in [
        close_wait.unwrap_or(0x8671),
        0xfffe,
        0x0090,
        if close { 0x86c7 } else { 0xf4c7 },
        0xffff,
        0xfffe,
    ]
    .into_iter()
    .enumerate()
    {
        machine
            .memory_mut()
            .write_word(COPPER + 2 * index as u32, word);
    }
    for (reg, value) in [
        (0x08e, 0x8681), // DIWSTRT
        (0x090, 0xf4c7), // DIWSTOP
        (0x092, 0x0038), // DDFSTRT
        (0x094, 0x00d0), // DDFSTOP
        (0x0e0, 0x0001), // BPL1PTH
        (0x0e2, 0x0000), // BPL1PTL
        (0x108, MODULO), // BPL1MOD
        (0x100, 0x1200), // one low-res plane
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
    let mut close_h = None;
    let mut payloads = Vec::new();
    let mut deliveries = Vec::new();
    let mut previous_window = None;
    let mut last_pending = None;
    let mut reached_next_line = false;
    println!(
        "{name} close_wait={close_wait:?} {:?}",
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
        let window = (agnus.diwstop, agnus.vertical_diw_active());
        if previous_window.replace(window) != Some(window) {
            println!(
                "  h={h:02X} phase={} DIWSTOP={:04X} vertical={}",
                machine.cck_phase(),
                window.0,
                window.1
            );
            if window.0 == 0x86c7 && close_h.is_none() {
                close_h = Some(h);
            }
        }
        let pipeline = agnus.dma_pipeline();
        if machine.cck_phase() == 1 {
            if let Some(reservation) = pipeline.reservation()
                && reservation.channel == DisplayDmaChannel::Bitplane(0)
            {
                println!("  h={h:02X} reserve {reservation:?}");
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
    assert_eq!(close_h.is_some(), close, "{name} close write");
    let denise = denise(&machine);
    let (width, _) = denise.framebuffer_size();
    let row_offset = usize::from((LINE - 0x19) * 2) * width as usize;
    let row = &denise.framebuffer()[row_offset..row_offset + width as usize];
    let white = |pixel: &u32| pixel & 0x00ff_ffff == 0x00ff_ffff;
    println!(
        "  {name} close_wait={close_wait:?} services={} pointer={:05X} first_white={:?} last_white={:?}",
        services.len(),
        machine.agnus().bpl_pt[0],
        row.iter().position(white),
        row.iter().rposition(white)
    );

    assert_eq!(payloads.len(), services.len());
    assert_eq!(deliveries.len(), services.len());
    for (index, ((&(service_h, address, _), &(payload_h, word)), &delivery_h)) in
        services.iter().zip(&payloads).zip(&deliveries).enumerate()
    {
        assert_eq!(address, PLANE + 2 * index as u32);
        assert_eq!((payload_h, word), (service_h, pattern(index)));
        assert_eq!(delivery_h, service_h + 1);
    }

    if let Some(wait) = close_wait {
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
    for close_wait in [None, Some(0x866f), Some(0x8671)] {
        observe(
            "A1000",
            AmigaA1000::new(vec![0; 0x40000]),
            AmigaA1000::denise,
            close_wait,
        );
        observe(
            "A500 Rev 5",
            AmigaA500Rev5::new(vec![0; 0x40000]),
            AmigaA500Rev5::denise,
            close_wait,
        );
        observe(
            "A500 Rev 6A",
            AmigaA500Rev6A::new(vec![0; 0x40000]),
            AmigaA500Rev6A::denise,
            close_wait,
        );
        observe(
            "A500+",
            AmigaA500Plus::new(vec![0; 0x40000]),
            AmigaA500Plus::denise,
            close_wait,
        );
        observe(
            "A1200",
            AmigaA1200::new(vec![0; 0x80000]),
            AmigaA1200::denise,
            close_wait,
        );
    }
}
