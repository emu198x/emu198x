use emu198x_common_sinclair_zx_spectrum::{driver::SpectrumDriver, memory::MemoryBus};
use emu198x_runtime_sinclair_zx_spectrum::{Pentagon128Runtime, ScorpionZS256Runtime};
use emu198x_shell::{
    MachineCore,
    cycle_profile::{CycleCounts, ProfileMemory},
    debug_info::DebugSymbols,
};

fn conserved(counts: &CycleCounts) {
    let code: u64 = counts.addresses.values().map(|cost| cost.ticks).sum();
    assert_eq!(
        code,
        counts
            .mapped_addresses
            .iter()
            .map(|entry| entry.cost.ticks)
            .sum::<u64>()
    );
    assert_eq!(
        counts.ticks,
        code + counts.interrupt_ticks
            + counts.halt_ticks
            + counts.leading_partial_ticks
            + counts.trailing_partial_ticks
    );
}

fn pentagon(rom: &[u8]) -> Pentagon128Runtime {
    let mut runtime = Pentagon128Runtime::blank();
    runtime.machine_mut().memory.load_roms(rom, &[0; 16384]);
    runtime
}
// Like the Scorpion's, the Pentagon's Beta trap fires only while ROM 0 (128
// BASIC) isn't selected, so its overlay checks run from ROM 1 (48 BASIC).
fn pentagon_48(rom: &[u8]) -> Pentagon128Runtime {
    let mut runtime = Pentagon128Runtime::blank();
    let memory = &mut runtime.machine_mut().memory;
    memory.load_roms(&[0; 16384], rom);
    memory.write_7ffd(0x10);
    runtime
}
fn scorpion(rom: &[u8]) -> ScorpionZS256Runtime {
    let mut runtime = ScorpionZS256Runtime::blank();
    runtime
        .machine_mut()
        .memory
        .load_roms(rom, &[0; 16384], &[0; 16384], &[0; 16384]);
    runtime
}
// Scorpion's Beta trap fires only while a non-zero ROM is selected (FUSE's
// `NOT_128_TYPE_OR_IS_48_TYPE`), so its overlay checks run with the base image
// in ROM 1 (48 BASIC) and that ROM selected.
fn scorpion_48(rom: &[u8]) -> ScorpionZS256Runtime {
    let mut runtime = ScorpionZS256Runtime::blank();
    let memory = &mut runtime.machine_mut().memory;
    memory.load_roms(&[0; 16384], rom, &[0; 16384], &[0; 16384]);
    memory.write_7ffd(0x10);
    runtime
}

// The overlay is zero-filled (NOP), while base ROM holds HALT at the trap.
// Verify the identity of the byte actually read, not merely the paging flag.
macro_rules! overlay_checks {
    ($make:ident, $overlay_page:expr, $base_page:expr) => {{
        let mut rom = [0; 16384];
        rom[0x3d00] = 0x76;
        let mut runtime = $make(&rom);
        runtime.machine_mut().z80.regs.pc = 0x3d00;
        let entry = runtime.profile_cycles(16).expect("M1 overlay entry");
        conserved(&entry);
        assert!(runtime.machine().beta.trdos_paged);
        assert!(
            !runtime.machine().z80.halt,
            "overlay NOP replaces base HALT"
        );
        assert_eq!(
            entry.mapped_addresses[0].mapping.memory,
            ProfileMemory::RomOverlay
        );
        assert_eq!(entry.mapped_addresses[0].mapping.page, $overlay_page);
        runtime.machine_mut().memory.write(0xc000, 0x76);
        runtime.machine_mut().z80.regs.pc = 0xc000;
        let exit = runtime.profile_cycles(16).expect("M1 overlay exit");
        conserved(&exit);
        assert!(!runtime.machine().beta.trdos_paged);
        assert_eq!(exit.mapped_addresses[0].mapping.memory, ProfileMemory::Ram);
        assert_eq!(exit.mapped_addresses[0].mapping.page, 0);

        let mut rom = [0; 16384];
        rom[0x3cff] = 0xdd; // DD prefix in base ROM, NOP fetched from overlay.
        let mut runtime = $make(&rom);
        runtime.machine_mut().z80.regs.pc = 0x3cff;
        let prefix = runtime.profile_cycles(32).expect("prefix crosses trap");
        conserved(&prefix);
        assert!(runtime.machine().beta.trdos_paged);
        assert_eq!(prefix.mapped_addresses.len(), 1);
        assert_eq!(prefix.mapped_addresses[0].address, 0x3cff);
        assert_eq!(
            prefix.mapped_addresses[0].mapping.memory,
            ProfileMemory::Rom
        );
        assert_eq!(prefix.mapped_addresses[0].mapping.page, $base_page);
    }};
}

#[test]
fn pentagon_observes_overlay_after_the_first_fetch_only() {
    overlay_checks!(pentagon_48, 0, 1);
}

#[test]
fn pentagon_rom_0_does_not_trap_into_the_overlay() {
    let mut rom = [0; 16384];
    rom[0x3d00] = 0x76;
    let mut runtime = pentagon(&rom);
    runtime.machine_mut().z80.regs.pc = 0x3d00;
    let counts = runtime.profile_cycles(16).expect("ROM 0 fetch at the trap");
    conserved(&counts);
    assert!(!runtime.machine().beta.trdos_paged);
    assert!(runtime.machine().z80.halt, "base ROM 0 HALT executes");
    assert_eq!(
        counts.mapped_addresses[0].mapping.memory,
        ProfileMemory::Rom
    );
    assert_eq!(counts.mapped_addresses[0].mapping.page, 0);
}
#[test]
fn scorpion_observes_its_tr_dos_overlay_rom() {
    overlay_checks!(scorpion_48, 3, 1);
}

#[test]
fn scorpion_rom_0_does_not_trap_into_the_overlay() {
    let mut rom = [0; 16384];
    rom[0x3d00] = 0x76;
    let mut runtime = scorpion(&rom);
    runtime.machine_mut().z80.regs.pc = 0x3d00;
    let counts = runtime.profile_cycles(16).expect("ROM 0 fetch at the trap");
    conserved(&counts);
    assert!(!runtime.machine().beta.trdos_paged);
    assert!(runtime.machine().z80.halt, "base ROM 0 HALT executes");
    assert_eq!(
        counts.mapped_addresses[0].mapping.memory,
        ProfileMemory::Rom
    );
    assert_eq!(counts.mapped_addresses[0].mapping.page, 0);
}

#[test]
fn scorpion_reports_ram_0_in_slot_0_under_1ffd_bit_0() {
    let mut runtime = ScorpionZS256Runtime::blank();
    let machine = runtime.machine_mut();
    machine.memory.write_1ffd(0x01);
    machine.memory.write(0x0000, 0x76);
    machine.z80.regs.pc = 0x0000;
    let counts = runtime.profile_cycles(16).expect("all-RAM slot 0");
    conserved(&counts);
    assert_eq!(
        counts.mapped_addresses[0].mapping.memory,
        ProfileMemory::Ram
    );
    assert_eq!(counts.mapped_addresses[0].mapping.page, 0);
}

fn sources() -> DebugSymbols {
    let mut records = vec![
        serde_json::json!({"t":"header","format":"debug198x","format_version":"0.1","tool":"test","tool_version":"0","cpu":"z80","dialect":"sjasmplus","sources":["banks.s"]}),
    ];
    for page in 0..16 {
        records.push(serde_json::json!({"t":"section","id":page,"name":format!("ram{page}"),"space":{"slot":3,"page":page}}));
        records.push(serde_json::json!({"t":"line","file":"banks.s","line":page+1,"section":page,"offset":0,"length":16384}));
    }
    DebugSymbols::from_ndjson(
        &records
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
        "banks.debug198x",
    )
    .expect("paged sidecar")
}

#[test]
fn scorpion_reports_all_sixteen_banks() {
    for page in 0..16u8 {
        let mut runtime = ScorpionZS256Runtime::blank();
        let machine = runtime.machine_mut();
        // $1FFD bit 4 is the high bank bit.
        machine.memory.write_1ffd((page >> 3) << 4);
        machine.memory.write_7ffd(page & 7);
        machine.memory.write(0xc000, 0x76);
        machine.z80.regs.pc = 0xc000;
        let counts = runtime.profile_cycles(16).expect("Scorpion RAM capture");
        conserved(&counts);
        assert_eq!(counts.mapped_addresses[0].mapping.page, u16::from(page));
        let profile = counts.with_symbols(runtime.profile().clock.clone(), Some(&sources()));
        assert_eq!(profile.lines[0].source.line, u32::from(page) + 1);
        assert_eq!(profile.unmapped_ticks, 0);
    }
}

#[test]
fn scorpion_paging_instruction_keeps_its_old_bank_and_lock_is_observed() {
    // OUT ($1FFD),$10 sets the high bank bit and leaves $7FFD alone, so
    // execution continues in bank 8; the $7FFD lock also freezes $1FFD.
    for locked in [false, true] {
        let mut runtime = ScorpionZS256Runtime::blank();
        let machine = runtime.machine_mut();
        machine.memory.write_1ffd(0x10);
        machine.memory.write(0xc004, 0x76); // bank 8 continuation
        machine.memory.write_1ffd(0);
        for (offset, byte) in [0x3e, 0x10, 0xed, 0x79, 0x76].into_iter().enumerate() {
            machine
                .memory
                .write(0xc000 + u16::try_from(offset).expect("small program"), byte);
        }
        if locked {
            machine.memory.write_7ffd(0x20);
        }
        machine.z80.regs.pc = 0xc000;
        machine.z80.regs.bc = 0x1ffd;
        let counts = runtime
            .profile_cycles(1000)
            .expect("extended paging capture");
        conserved(&counts);
        assert_eq!(counts.mapped_addresses[1].mapping.page, 0);
        assert_eq!(
            counts.mapped_addresses[2].mapping.page,
            if locked { 0 } else { 8 }
        );
    }
}

#[test]
fn clone_capture_preserves_state_and_snapshot_over_frame_wrap() {
    macro_rules! check {
        ($make:ident) => {{
            let mut rom = [0; 16384];
            rom[0x3cff] = 0xdd;
            let mut profiled = $make(&rom);
            let mut ordinary = $make(&rom);
            profiled.machine_mut().z80.regs.pc = 0x3cff;
            ordinary.machine_mut().z80.regs.pc = 0x3cff;
            let ticks = profiled.machine().frame_timing().halfcycles_per_frame * 2 + 3;
            let counts = profiled.profile_cycles(ticks).expect("clone capture");
            conserved(&counts);
            ordinary.machine_mut().advance_halfcycles(ticks);
            assert_eq!(
                serde_json::to_value(profiled.machine()).expect("profiled state"),
                serde_json::to_value(ordinary.machine()).expect("ordinary state")
            );
            let snapshot = profiled.snapshot().expect("snapshot");
            let mut restored = $make(&rom);
            restored.restore(&snapshot).expect("restore");
            assert_eq!(
                profiled.profile_cycles(1000).expect("continued capture"),
                restored.profile_cycles(1000).expect("restored capture")
            );
        }};
    }
    check!(pentagon);
    check!(scorpion);
}

#[test]
fn pentagon_banks_and_scorpion_base_roms_remain_distinct() {
    for bank in 0..8u8 {
        let mut runtime = Pentagon128Runtime::blank();
        runtime.machine_mut().memory.write_7ffd(bank);
        runtime.machine_mut().memory.write(0xc000, 0x76);
        runtime.machine_mut().z80.regs.pc = 0xc000;
        let counts = runtime.profile_cycles(16).expect("Pentagon bank");
        conserved(&counts);
        assert_eq!(counts.mapped_addresses[0].mapping.page, u16::from(bank));
        let profile = counts.with_symbols(runtime.profile().clock.clone(), Some(&sources()));
        // The original's 3.5 MHz CPU from a 14 MHz master clock, so a 71,680
        // T-state frame lasts 20.48 ms: 48.83 Hz (emu198x/emu198x#2231).
        assert_eq!(profile.clock.rate.numerator_hz / 4, 3_500_000);
        // The profile's clock and the bus crate's timing, which the machine's
        // audio and pixel clock read, must be the same clock, and together
        // give the frame its real length.
        let timing = emu198x_common_sinclair_zx_spectrum::timing::TIMING_PENTAGON;
        assert_eq!(timing.master_hz, profile.clock.rate.numerator_hz);
        assert_eq!(
            u64::from(timing.halfcycles_per_frame) * 1_000_000 / timing.master_hz,
            20_480
        );
        assert_eq!(profile.lines[0].source.line, u32::from(bank) + 1);
    }
    // ROM 3 is reachable only as the Beta overlay, never as a base ROM.
    for rom in 0..3u8 {
        let mut runtime = ScorpionZS256Runtime::blank();
        runtime.machine_mut().memory.write_7ffd((rom & 1) << 4);
        runtime.machine_mut().memory.write_1ffd(rom & 2);
        let counts = runtime.profile_cycles(16).expect("Scorpion base ROM");
        conserved(&counts);
        assert_eq!(counts.mapped_addresses[0].mapping.page, u16::from(rom));
        assert_eq!(
            counts.mapped_addresses[0].mapping.memory,
            ProfileMemory::Rom
        );
        let profile = counts.with_symbols(runtime.profile().clock.clone(), Some(&sources()));
        assert_eq!(profile.unmapped_ticks, 16);
    }
}
