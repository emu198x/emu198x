//! Disk rotation and disk memory traffic are separate clocks.
//!
//! Paula receives encoded words from the drive independently. Only the
//! fixed disk cells granted by Agnus may move those words into chip RAM.

#[allow(dead_code)]
mod support;
#[allow(unused_imports)]
use support::*;

fn halt_rom() -> Vec<u8> {
    let mut rom = vec![0u8; 512 * 1024];
    rom[0..4].copy_from_slice(&0x0008_0000u32.to_be_bytes());
    rom[4..8].copy_from_slice(&0x00F8_0008u32.to_be_bytes());
    rom[8] = 0x60;
    rom[9] = 0xFE;
    rom
}

fn arm_read_dma(
    amiga: &mut common_commodore_amiga_ocs::OcsCore<impl common_commodore_amiga_ocs::Configuration>,
    base: u32,
    words: u16,
    enable_disk_dma: bool,
) {
    amiga.poke_word(0x00DF_F020, (base >> 16) as u16);
    amiga.poke_word(0x00DF_F022, base as u16);
    if enable_disk_dma {
        amiga.poke_word(0x00DF_F096, 0x8000 | 0x0200 | 0x0010);
    }
    let dsklen = 0x8000 | words;
    amiga.poke_word(0x00DF_F024, dsklen);
    amiga.poke_word(0x00DF_F024, dsklen);
}

#[test]
fn read_fifo_reaches_chip_ram_only_on_agnus_disk_cells() {
    let mut amiga = AmigaOcs::new(halt_rom());
    let base = 0x0000_1000;
    arm_read_dma(&mut amiga, base, 3, true);
    for word in [0x1111, 0x2222, 0x3333] {
        amiga.paula_mut().receive_disk_read_word(word);
    }

    let mut pointer = amiga.agnus().dsk_pt;
    let mut service_hpos = Vec::new();
    for _ in 0..64 {
        amiga.tick();
        if amiga.agnus().dsk_pt != pointer {
            pointer = amiga.agnus().dsk_pt;
            service_hpos.push(amiga.agnus().hpos);
        }
    }

    // Registered generate_dmal admits D0/D1/D2 at h10/12/14. The
    // retained address reaches physical memory one CCK later.
    assert_eq!(service_hpos, [0x0B, 0x0D, 0x0F]);
    assert_eq!(amiga.memory().read_chip_ram_word(base), 0x1111);
    assert_eq!(amiga.memory().read_chip_ram_word(base + 2), 0x2222);
    assert_eq!(amiga.memory().read_chip_ram_word(base + 4), 0x3333);
    assert_eq!(amiga.agnus().dsk_pt, base + 6);
    assert_eq!(amiga.intreq() & 0x0002, 0x0002);
}

#[test]
fn partial_read_fifo_uses_the_trailing_fixed_cells() {
    let cases: &[(u16, &[u16])] = &[(1, &[0x0F]), (2, &[0x0D, 0x0F])];

    for &(word_count, expected_hpos) in cases {
        let mut amiga = AmigaOcs::new(halt_rom());
        let base = 0x0000_1000;
        arm_read_dma(&mut amiga, base, word_count, true);
        for word in [0x1111, 0x2222].into_iter().take(usize::from(word_count)) {
            amiga.paula_mut().receive_disk_read_word(word);
        }

        let mut pointer = amiga.agnus().dsk_pt;
        let mut service_hpos = Vec::new();
        for _ in 0..64 {
            amiga.tick();
            if amiga.agnus().dsk_pt != pointer {
                pointer = amiga.agnus().dsk_pt;
                service_hpos.push(amiga.agnus().hpos);
            }
        }

        assert_eq!(service_hpos, expected_hpos, "word_count={word_count}");
    }
}

#[test]
fn rotation_updates_paula_while_a_cleared_dsken_blocks_memory_traffic() {
    let mut amiga = AmigaOcs::new(halt_rom());
    let base = 0x0000_1000;
    arm_read_dma(&mut amiga, base, 1, false);
    amiga.paula_mut().receive_disk_read_word(0xA55A);

    for _ in 0..64 {
        amiga.tick();
    }

    let disk = amiga.paula().disk_diagnostic_snapshot();
    assert_eq!(disk.dskdatr, 0xA55A);
    assert_eq!(disk.dskbytr_data, 0xA5);
    assert_eq!(disk.disk_dma_fifo, [0xA55A]);
    assert_eq!(amiga.agnus().dsk_pt, base);
    assert_eq!(amiga.memory().read_chip_ram_word(base), 0);
    assert!(amiga.paula().disk_dma_pending());
}

#[test]
fn idle_paula_releases_enabled_disk_cells_to_the_cpu() {
    let mut amiga = AmigaOcs::new(halt_rom());
    amiga.poke_word(0x00DF_F096, 0x8000 | 0x0200 | 0x0010);

    while amiga.agnus().hpos != 0x0B {
        amiga.tick();
    }

    let scheduled = amiga.agnus().cck_bus_plan();
    assert!(!scheduled.disk_dma_slot_granted);
    assert_eq!(
        scheduled.slot_owner,
        emu198x_commodore_agnus_ocs::SlotOwner::Cpu
    );

    let requested = amiga
        .agnus()
        .cck_bus_plan_with_disk_request(amiga.paula().disk_dma_slot_requested());
    assert_eq!(
        requested.slot_owner,
        emu198x_commodore_agnus_ocs::SlotOwner::Cpu
    );
    assert!(!requested.disk_dma_slot_granted);
    assert!(requested.cpu_chip_bus_granted);
}

/// Tick until Agnus holds an admitted disk transfer in its address stage.
///
/// Admission happens in one CCK and service in the next, so a register
/// write made now lands between the two, as a 68020's does on an A1200.
fn advance_to_admitted_disk_slot(
    amiga: &mut common_commodore_amiga_ocs::OcsCore<impl common_commodore_amiga_ocs::Configuration>,
    write: bool,
) -> u32 {
    for _ in 0..256 {
        amiga.tick();
        if let Some(emu198x_commodore_agnus_ocs::DmaAddressStage::Transfer(transfer)) =
            amiga.agnus().dma_pipeline().address()
            && let emu198x_commodore_agnus_ocs::DmaTransferTarget::Disk { write: w, .. } =
                transfer.target
        {
            assert_eq!(w, write, "admitted disk slot has the wrong direction");
            return transfer.address;
        }
    }
    panic!("no disk slot was admitted");
}

#[test]
fn a_read_slot_emptied_by_a_dsklen_rearm_moves_no_word() {
    let mut amiga = AmigaOcs::new(halt_rom());
    let base = 0x0000_1000;
    let other = 0x0000_2000;
    arm_read_dma(&mut amiga, base, 2, true);
    amiga.paula_mut().receive_disk_read_word(0x1111);

    let address = advance_to_admitted_disk_slot(&mut amiga, false);
    assert_eq!(address, base);

    // A trackloader's re-arm onto its other buffer: DMA off, the new
    // pointer, then the length twice. The second length write empties
    // Paula's FIFO before Agnus services the admitted slot.
    amiga.poke_word(0x00DF_F024, 0x4000);
    amiga.poke_word(0x00DF_F020, (other >> 16) as u16);
    amiga.poke_word(0x00DF_F022, other as u16);
    amiga.poke_word(0x00DF_F024, 0x8002);
    amiga.poke_word(0x00DF_F024, 0x8002);
    assert!(amiga.paula().disk_dma_pending());
    assert_eq!(amiga.paula().disk_dma_slot_request_mask(), 0);

    amiga.tick();
    amiga.tick();

    // Paula had no word to give: nothing reaches chip RAM, the new
    // transfer's length is untouched and the program's DSKPT stands.
    assert_eq!(amiga.memory().read_chip_ram_word(base), 0);
    assert_eq!(amiga.memory().read_chip_ram_word(other), 0);
    assert_eq!(amiga.agnus().dsk_pt, other);
    assert!(amiga.paula().disk_dma_pending());
    assert_eq!(amiga.intreq() & 0x0002, 0);

    // The re-armed transfer then fills the other buffer from its start.
    amiga.paula_mut().receive_disk_read_word(0x2222);
    amiga.paula_mut().receive_disk_read_word(0x3333);
    for _ in 0..common_commodore_amiga_ocs::PAL_LINE_TICKS {
        amiga.tick();
    }
    assert_eq!(amiga.memory().read_chip_ram_word(other), 0x2222);
    assert_eq!(amiga.memory().read_chip_ram_word(other + 2), 0x3333);
    assert_eq!(amiga.agnus().dsk_pt, other + 4);
    assert_eq!(amiga.intreq() & 0x0002, 0x0002);
}

#[test]
fn a_write_slot_refused_after_a_dsklen_rearm_moves_no_word() {
    let mut amiga = AmigaOcs::new(halt_rom());
    let base = 0x0000_1000;
    amiga.poke_word(0x00DF_F020, (base >> 16) as u16);
    amiga.poke_word(0x00DF_F022, base as u16);
    amiga.poke_word(0x00DF_F096, 0x8000 | 0x0200 | 0x0010);
    amiga.poke_word(0x00DF_F024, 0xC004);
    amiga.poke_word(0x00DF_F024, 0xC004);

    let address = advance_to_admitted_disk_slot(&mut amiga, true);

    // Re-arm as a read before the admitted write slot is serviced. Paula
    // no longer takes a chip-RAM word for the drive.
    amiga.poke_word(0x00DF_F024, 0x4000);
    amiga.poke_word(0x00DF_F024, 0x8004);
    amiga.poke_word(0x00DF_F024, 0x8004);

    amiga.tick();
    amiga.tick();

    let disk = amiga.paula().disk_diagnostic_snapshot();
    assert!(disk.disk_dma_fifo.is_empty());
    assert!(amiga.paula().disk_dma_pending());
    assert!(!disk.dsklen_write_enabled);
    assert_eq!(amiga.agnus().dsk_pt, address);
}
