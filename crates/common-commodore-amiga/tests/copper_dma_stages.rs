use common_commodore_amiga::copper::Copper;
use emu198x_commodore_agnus_ocs::DmaTransferTarget;

fn restore(chip: Copper) -> Copper {
    postcard::from_bytes(&postcard::to_allocvec(&chip).expect("save Copper input stage"))
        .expect("restore Copper input stage")
}

#[test]
fn captured_fetch_address_and_serviced_ir1_survive_ram_and_pointer_changes() {
    let mut chip = Copper::new();
    chip.pc = 0x2000;
    let first = chip
        .request_dma_cck(60, 65, true, false)
        .expect("IR1 request");
    assert_eq!(first.address, 0x2000);
    assert_eq!(
        first.target,
        DmaTransferTarget::Copper {
            instruction_word: 1
        }
    );
    assert_eq!(chip.pc, 0x2000, "admission must not retire the instruction");
    assert!(!chip.bus_used_this_cck);
    chip = restore(chip);
    // A pointer change after admission must not redirect this read.
    chip.pc = 0x3000;
    assert_eq!(chip.service_dma_fetch(1, first.address, 0x180), None);
    assert_eq!(chip.pc, 0x2002);
    assert!(chip.bus_used_this_cck);
    chip.bus_used_this_cck = false;
    let second = chip
        .request_dma_cck(60, 67, true, false)
        .expect("IR2 request");
    assert_eq!(second.address, 0x2002);
    chip = restore(chip);
    assert_eq!(
        chip.service_dma_fetch(2, second.address, 0xf00),
        Some((0x180, 0xf00))
    );
    assert_eq!(chip.pc, 0x2004);
    assert!(chip.pending_dma_fetch.is_none());
}

#[test]
fn parked_wait_only_releases_on_a_free_copper_polarity_and_compares_once_after_finish() {
    let mut chip = Copper::new();
    chip.pc = 0x2000;
    chip.waiting = true;
    chip.wait_target = 0x3c40;
    chip.wait_mask = 0xfffe;
    chip.wait_bfd = false;
    chip.wait_blitter_blocked = true;
    assert!(chip.request_dma_cck(60, 64, true, false).is_none());
    assert!(
        chip.waiting,
        "the even CCK is not a Copper comparison clock"
    );
    assert!(chip.request_dma_cck(60, 65, false, false).is_none());
    assert!(chip.waiting, "an occupied input cell cannot complete WAIT1");
    chip = restore(chip);
    assert!(chip.request_dma_cck(60, 67, true, false).is_none());
    assert!(!chip.waiting);
    assert!(
        !chip.pending_wait_delay,
        "returning WAIT1 already performed the comparison"
    );
    chip = restore(chip);
    assert!(chip.request_dma_cck(60, 68, true, false).is_none());
    assert!(chip.request_dma_cck(60, 69, true, false).is_some());
}

#[test]
fn jump_after_admission_keeps_the_owned_read_but_discards_its_decode() {
    let mut chip = Copper::new();
    chip.pc = 0x2000;
    let first = chip
        .request_dma_cck(60, 65, true, false)
        .expect("IR1 request");
    chip.cop1lc = 0x3000;
    chip.jump1();
    chip = restore(chip);
    assert_eq!(chip.service_dma_fetch(1, first.address, 0x180), None);
    assert!(
        chip.bus_used_this_cck,
        "the admitted physical cell still retired"
    );
    assert_eq!(chip.pc, 0x3000);
    assert_eq!(chip.cck_phase, 0);
}

#[test]
fn self_jump_restarts_through_two_bus_slots_and_only_waits_for_the_second() {
    for (register, destination) in [(0x088, 0x3000), (0x08a, 0x4000)] {
        for (first_free, second_free) in [(true, true), (false, true), (true, false)] {
            let mut copper = Copper::new();
            copper.pc = 0x2000;
            copper.cop1lc = 0x3000;
            copper.cop2lc = 0x4000;
            let mut clock = 61;
            for (word, value) in [(1, register), (2, 0)] {
                let read = copper
                    .request_dma_cck(60, clock, true, false)
                    .expect("COPJMP instruction read");
                assert_eq!(copper.service_dma_fetch(word, read.address, value), None);
                clock += 2;
            }
            assert_eq!(copper.pc, 0x2004);

            copper = restore(copper);
            assert!(
                copper
                    .request_dma_cck(60, clock - 1, false, false)
                    .is_none()
            );
            let first = copper.request_dma_cck(60, clock, first_free, false);
            assert_eq!(first.is_some(), first_free);
            if let Some(read) = first {
                assert_eq!(read.address, 0x2004);
                copper = restore(copper);
                assert_eq!(copper.service_dma_fetch(1, read.address, 0x0182), None);
            }

            clock += 2;
            if !second_free {
                assert!(copper.request_dma_cck(60, clock, false, false).is_none());
                clock += 2;
            }
            let second = copper
                .request_dma_cck(60, clock, true, false)
                .expect("second restart read");
            assert_eq!(second.address, if first_free { 0x2006 } else { 0x2004 });
            assert_eq!(copper.pc, second.address);
            copper = restore(copper);
            assert_eq!(copper.service_dma_fetch(2, second.address, 0x0fff), None);
            assert_eq!(copper.pc, destination);
            assert!(copper.bus_used_this_cck);

            let target = copper
                .request_dma_cck(60, clock + 2, true, false)
                .expect("first target instruction word");
            assert_eq!(target.address, destination);
        }
    }
}
