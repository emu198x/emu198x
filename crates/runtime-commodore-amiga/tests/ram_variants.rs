//! Runtime-level tests for A500-family RAM and accelerator profiles.
//!
//! The tests cover stock, A501-trapdoor, A500+, and maxed A500 RAM
//! layouts, plus the A500 + GVP A530 research profile. They confirm
//! each preset wires the correct `RamConfig` through to the machine
//! and that Kickstart can discover both motherboard-bus and
//! accelerator-local RAM through Autoconfig.
//!
//! The ROM-backed boot tests become active when they find Kickstart
//! 1.3 at `~/.emu198x/roms/commodore-amiga/kick13.rom`, the same path
//! used by the machine-layer boot tests. When the ROM is absent they
//! print a skip marker and return; CI without the ROM still runs the
//! rest of the suite.

use std::error::Error;
use std::path::PathBuf;

use motorola_68000::CpuModel;
use runtime_commodore_amiga::{
    AmigaA500PlusPalRuntime, AmigaA500Rev5PalRuntime, AmigaLiveAccess, Model, RamConfig,
};

fn blank_kickstart() -> Vec<u8> {
    let mut kickstart = vec![0u8; 256 * 1024];
    // Minimal reset vector so `AmigaOcs::new` doesn't blow up on
    // startup. Same shape as the runtime's own dummy_kickstart.
    kickstart[0] = 0x00;
    kickstart[1] = 0x08;
    kickstart[2] = 0x00;
    kickstart[3] = 0x00;
    kickstart[4] = 0x00;
    kickstart[5] = 0xF8;
    kickstart[6] = 0x00;
    kickstart[7] = 0x08;
    kickstart[8] = 0x60;
    kickstart[9] = 0xFE;
    kickstart
}

fn load_kickstart_13() -> Option<Vec<u8>> {
    let home = std::env::var("HOME").ok()?;
    let path = PathBuf::from(home).join(".emu198x/roms/commodore-amiga/kick13.rom");
    if !path.exists() {
        emu198x_test_skip::record(&format!(
            "skipping: Kickstart 1.3 ROM missing at {}",
            path.display()
        ));
        return None;
    }
    std::fs::read(path).ok()
}

#[test]
fn stock_a500_preset_has_no_fast_ram_board() -> Result<(), Box<dyn Error>> {
    let rt = runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(
        Model::A500OcsPal,
        blank_kickstart(),
    )?;
    assert_eq!(rt.ram_config(), RamConfig::bare());
    assert_eq!(rt.machine().memory().chip_ram_size(), 512 * 1024);
    assert_eq!(rt.machine().memory().slow_ram_size(), 0);
    assert!(rt.machine().autoconfig().is_none());
    Ok(())
}

#[test]
fn a501_trapdoor_preset_installs_slow_ram() -> Result<(), Box<dyn Error>> {
    let rt = runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(
        Model::A500OcsPalA501,
        blank_kickstart(),
    )?;
    assert_eq!(rt.ram_config(), RamConfig::a501_trapdoor());
    assert_eq!(rt.machine().memory().chip_ram_size(), 512 * 1024);
    assert_eq!(rt.machine().memory().slow_ram_size(), 512 * 1024);
    assert!(rt.machine().autoconfig().is_none());
    Ok(())
}

#[test]
fn a500_plus_preset_installs_1m_chip() -> Result<(), Box<dyn Error>> {
    let rt = AmigaA500PlusPalRuntime::new(Model::A500PlusEcsPal, blank_kickstart())?;
    assert_eq!(rt.ram_config(), RamConfig::a500_plus());
    assert_eq!(rt.machine().memory().chip_ram_size(), 1024 * 1024);
    assert_eq!(rt.machine().memory().slow_ram_size(), 0);
    assert!(rt.machine().autoconfig().is_none());
    Ok(())
}

#[test]
fn maxed_a500_preset_attaches_8m_fast_ram_board() -> Result<(), Box<dyn Error>> {
    let rt = runtime_commodore_amiga::AmigaA500Rev6APalRuntime::new(
        Model::A500OcsPalMaxed,
        blank_kickstart(),
    )?;
    assert_eq!(rt.ram_config(), RamConfig::a500_maxed());
    assert_eq!(rt.machine().memory().chip_ram_size(), 1024 * 1024);
    assert_eq!(rt.machine().memory().slow_ram_size(), 512 * 1024);
    let board = rt.machine().autoconfig().expect("fast-RAM board attached");
    assert_eq!(board.ram_size(), 8 * 1024 * 1024);
    assert!(board.visible_in_probe_window());
    assert!(board.base().is_none());
    Ok(())
}

#[test]
fn with_ram_config_accepts_custom_layout() -> Result<(), Box<dyn Error>> {
    // Custom 2M fast-RAM layout outside the Model presets. Profile
    // metadata still tracks A500OcsPal — the model is decoupled from
    // the RAM layout when `with_ram_config` is used.
    let rt = AmigaA500Rev5PalRuntime::with_ram_config(
        Model::A500OcsPal,
        blank_kickstart(),
        RamConfig {
            chip_kb: 512,
            slow_kb: 0,
            fast_kb: 2048,
        },
    )?;
    assert_eq!(rt.model(), Model::A500OcsPal);
    let board = rt
        .machine()
        .autoconfig()
        .expect("2M fast-RAM board attached");
    assert_eq!(board.ram_size(), 2 * 1024 * 1024);
    Ok(())
}

/// End-to-end integration: the maxed A500 preset boots Kickstart
/// 1.3 and its `expansion.library` discovers the Zorro-II fast-RAM
/// board through the standard autoconfig handshake. After boot the
/// board transitions to `Configured` with a base address inside the
/// Zorro-II address space ($200000..$A00000).
///
/// Before the byte-read fix to the machine's autoconfig bus path,
/// KS 1.3 couldn't read the ER_TYPE nibble via `move.b`, so
/// ConfigChain short-circuited and the board stayed unconfigured.
///
/// No-op when the Kickstart 1.3 image is absent at
/// `~/.emu198x/roms/commodore-amiga/kick13.rom` — same convention
/// the machine-layer boot tests use.
#[test]
fn kickstart_13_configures_fast_ram_board_during_boot() -> Result<(), Box<dyn Error>> {
    let Some(rom) = load_kickstart_13() else {
        return Ok(());
    };
    let mut rt =
        runtime_commodore_amiga::AmigaA500Rev6APalRuntime::new(Model::A500OcsPalMaxed, rom)?;
    // 300 frames mirrors the machine-level boot tests — ample time
    // for Kickstart to finish Exec init, run ExpansionInit, and
    // assign the autoconfig base.
    for _ in 0..(300u64 * runtime_commodore_amiga::A500_PAL_FRAME_TICKS) {
        rt.machine_mut().tick();
    }
    let board = rt
        .machine()
        .autoconfig()
        .expect("board should still be present after boot");
    let base = board
        .base()
        .expect("expansion.library should have assigned a base address");
    // Zorro-II boards sit above the chip + slow + ROM region. The
    // exact slot is whatever `expansion.library` picked.
    assert!(
        (0x0020_0000..0x00A0_0000).contains(&base),
        "base $0{base:06X} is outside Zorro-II space"
    );
    // Probe window has gone silent for the configured board —
    // subsequent scans see floating bus.
    assert_eq!(rt.machine().read_word(0x00E8_0000), 0xFFFF);
    Ok(())
}

/// End-to-end integration: the shipped A500 + GVP A530 profile boots
/// Kickstart 1.3 on its 40 MHz MC68EC030 and `expansion.library`
/// assigns the accelerator's local-RAM memory function a Zorro-II
/// base address.
///
/// The loop exits as soon as the board is configured. Its cap is a
/// regression bound rather than a fixed boot duration, keeping the
/// test focused on the first Autoconfig pass.
///
/// No-op when the Kickstart 1.3 image is absent at
/// `~/.emu198x/roms/commodore-amiga/kick13.rom`.
#[test]
fn kickstart_13_configures_a530_local_ram_during_boot() -> Result<(), Box<dyn Error>> {
    let Some(rom) = load_kickstart_13() else {
        return Ok(());
    };
    let mut rt =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPalGvpA530, rom)?;
    let board = rt
        .machine()
        .gvp_a530()
        .expect("A530 profile must install its accelerator");
    assert_eq!(rt.machine().active_cpu().model(), CpuModel::M68EC030);
    assert_eq!(rt.config().cpu().clock_hz(), 40_000_000);
    assert_eq!(board.ram_size(), 1024 * 1024);
    assert!(board.configuration_is_coherent());
    assert_eq!(board.mapped_base(), None);

    let instruction_starts_before = rt.machine().cpu_instruction_starts();
    const MAX_BOOT_FRAMES: u64 = 75;
    let max_ticks = MAX_BOOT_FRAMES * runtime_commodore_amiga::A500_PAL_FRAME_TICKS;
    let mut configured_at_tick = None;
    for tick in 1..=max_ticks {
        rt.machine_mut().tick();
        if rt
            .machine()
            .gvp_a530()
            .and_then(|board| board.mapped_base())
            .is_some()
        {
            configured_at_tick = Some(tick);
            break;
        }
    }

    let instruction_starts = rt
        .machine()
        .cpu_instruction_starts()
        .wrapping_sub(instruction_starts_before);
    assert!(
        instruction_starts >= 1_000,
        "A530 CPU made insufficient boot progress: {instruction_starts} instruction starts"
    );
    let configured_at_tick = configured_at_tick.unwrap_or_else(|| {
        panic!(
            "Kickstart 1.3 did not configure A530 local RAM within {MAX_BOOT_FRAMES} PAL frames \
             ({max_ticks} system ticks, {instruction_starts} instruction starts)"
        )
    });
    let board = rt
        .machine()
        .gvp_a530()
        .expect("A530 board must remain installed after Autoconfig");
    let base = board
        .mapped_base()
        .expect("configured A530 local RAM must have a base address");
    let end = base
        .checked_add(board.ram_size())
        .expect("coherent A530 mapping must not overflow");
    assert_eq!(base & 0x0000_FFFF, 0, "Zorro-II base must be 64K-aligned");
    assert!(
        base >= 0x0020_0000 && end <= 0x00A0_0000,
        "A530 Fast RAM ${base:06X}-${end:06X} must occupy the dedicated Zorro-II memory space"
    );
    assert!(board.contains_mapped_address(base));
    assert!(board.contains_mapped_address(end - 1));
    assert!(!board.contains_mapped_address(end));
    assert!(board.configuration_is_coherent());
    assert_eq!(rt.machine().read_word(0x00E8_0000), 0xFFFF);

    let instruction_starts_at_config = rt.machine().cpu_instruction_starts();
    for _ in 0..10_000 {
        rt.machine_mut().tick();
    }
    assert!(
        rt.machine()
            .cpu_instruction_starts()
            .wrapping_sub(instruction_starts_at_config)
            > 0,
        "the A530 CPU must continue executing after its local RAM is mapped"
    );
    assert_eq!(
        rt.machine()
            .gvp_a530()
            .expect("A530 remains installed")
            .mapped_base(),
        Some(base)
    );
    eprintln!(
        "A530 local RAM configured at ${base:06X} after {configured_at_tick} system ticks \
         ({instruction_starts} instruction starts)"
    );
    Ok(())
}

/// The ranges of 24-bit fast memory in Exec's free memory list, and the bytes
/// free in each. Empty until Exec has built the list.
fn exec_fast_memory(machine: &dyn Fn(u32) -> u16) -> Vec<(std::ops::Range<u32>, u32)> {
    // Offsets from the exec/execbase.h and exec/memory.h includes.
    const MEM_LIST: u32 = 0x142;
    const MEMF_FAST: u16 = 1 << 2;
    let long = |addr: u32| u32::from(machine(addr)) << 16 | u32::from(machine(addr + 2));
    let exec = long(4);
    let plausible = |addr: u32| addr != 0 && addr & 1 == 0 && addr < 0x00F8_0000;
    if !plausible(exec) {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    let mut node = long(exec + MEM_LIST);
    while plausible(node) && ranges.len() < 16 {
        let next = long(node);
        if next == 0 {
            break;
        }
        if machine(node + 14) & MEMF_FAST != 0 {
            ranges.push((long(node + 20)..long(node + 24), long(node + 28)));
        }
        node = next;
    }
    ranges
}

fn a2000_with_boards(
    sizes_kb: &[u32],
    rom: Vec<u8>,
) -> Result<runtime_commodore_amiga::AmigaA2000CrRev6PalRuntime, Box<dyn Error>> {
    let config = Model::A2000OcsPal.config().with_fast_boards(sizes_kb)?;
    Ok(runtime_commodore_amiga::AmigaA2000CrRev6PalRuntime::with_config(config, rom)?)
}

fn run_frames(
    rt: &mut runtime_commodore_amiga::AmigaA2000CrRev6PalRuntime,
    frames: u64,
) -> Result<(), Box<dyn Error>> {
    use emu198x_shell::{
        HostIo, MachineCore, MachineTime, NullAudioSink, NullFrameSink, NullTraceSink,
    };
    let target = rt.time().get() + frames * runtime_commodore_amiga::A500_PAL_FRAME_TICKS;
    rt.run_until(
        MachineTime::new(target),
        &mut HostIo {
            input_events: &[],
            frame_sink: &mut NullFrameSink,
            audio_sink: &mut NullAudioSink,
            trace_sink: &mut NullTraceSink,
        },
    )?;
    Ok(())
}

/// Where each board answers, in chain order.
fn board_bases(rt: &runtime_commodore_amiga::AmigaA2000CrRev6PalRuntime) -> Vec<Option<u32>> {
    rt.machine()
        .autoconfig_boards()
        .iter()
        .map(common_commodore_amiga_ocs::AutoconfigBoard::base)
        .collect()
}

/// Every Kickstart that suits an A2000 finds the boards one after the other,
/// gives each its own addresses, and adds all of their memory to its list.
///
/// No-op for each Kickstart image that is absent.
#[test]
fn kickstart_adds_every_zorro_board_in_an_a2000_to_free_memory() -> Result<(), Box<dyn Error>> {
    let roms = PathBuf::from(std::env::var("HOME")?).join(".emu198x/roms/commodore-amiga");
    for name in ["kick12.rom", "kick13.rom", "kick204.rom", "kick31.rom"] {
        let Ok(rom) = std::fs::read(roms.join(name)) else {
            emu198x_test_skip::record(&format!("skipping: {name} is missing"));
            continue;
        };
        for sizes in [
            &[2048, 512][..],
            &[4096, 4096],
            &[4096, 2048, 1024, 512, 512],
        ] {
            let mut rt = a2000_with_boards(sizes, rom.clone())?;
            let mut boards = Vec::new();
            let mut free = Vec::new();
            let mut joined = false;
            for _ in 0..30 {
                run_frames(&mut rt, 10)?;
                boards = rt
                    .machine()
                    .autoconfig_boards()
                    .iter()
                    .filter_map(|board| Some(board.base()?..board.base()? + board.ram_size()))
                    .collect();
                free = exec_fast_memory(&|addr| rt.machine().read_word(addr));
                // Exec keeps a header at the start of a region.
                joined = boards.len() == sizes.len()
                    && boards.iter().all(|board| {
                        free.iter().any(|(range, _)| {
                            range.start <= board.start + 0x40 && range.end >= board.end
                        })
                    });
                if joined {
                    break;
                }
            }
            println!("{name} {sizes:?}: boards {boards:06X?}, free {free:06X?}");
            assert!(joined, "{name} {sizes:?}: {boards:06X?} not in {free:06X?}");
            for (index, board) in boards.iter().enumerate() {
                assert!(board.start >= 0x0020_0000 && board.end <= 0x00A0_0000);
                for other in &boards[index + 1..] {
                    assert!(
                        board.end <= other.start || other.end <= board.start,
                        "{name}: {boards:06X?} overlap"
                    );
                }
            }
            // The system has taken little of it.
            let total: u32 = sizes.iter().sum::<u32>() * 1024;
            let bytes: u32 = free.iter().map(|(_, bytes)| bytes).sum();
            assert!(
                bytes <= total && bytes > total - 256 * 1024,
                "{name} {sizes:?}: {bytes} of {total} bytes free"
            );
        }
    }
    Ok(())
}

/// Machine code that maps two boards at $400000 and $600000, then counts in
/// the first long word of each for ever.
fn two_board_program() -> Vec<u8> {
    let mut rom = blank_kickstart();
    let mut code: Vec<u16> = Vec::new();
    for high in [0x4000, 0x6000] {
        // move.w #0,$E8004A ; move.w #high,$E80048
        code.extend([0x33FC, 0x0000, 0x00E8, 0x004A]);
        code.extend([0x33FC, high, 0x00E8, 0x0048]);
    }
    // loop: addq.l #1,$400000 ; addq.l #1,$600000 ; bra.s loop
    code.extend([0x52B9, 0x0040, 0x0000, 0x52B9, 0x0060, 0x0000, 0x60F2]);
    for (index, word) in code.into_iter().enumerate() {
        rom[8 + index * 2..][..2].copy_from_slice(&word.to_be_bytes());
    }
    rom
}

#[test]
fn a_save_with_two_boards_carries_on_in_a_machine_started_without_them()
-> Result<(), Box<dyn Error>> {
    use emu198x_shell::MachineCore;

    let mut original = a2000_with_boards(&[2048, 512], two_board_program())?;
    run_frames(&mut original, 3)?;
    assert_eq!(
        board_bases(&original),
        [Some(0x0040_0000), Some(0x0060_0000)]
    );
    let counts = |rt: &runtime_commodore_amiga::AmigaA2000CrRev6PalRuntime| {
        [0x0040_0000, 0x0060_0000].map(|addr| {
            u32::from(rt.machine().read_word(addr)) << 16
                | u32::from(rt.machine().read_word(addr + 2))
        })
    };
    let saved_counts = counts(&original);
    assert!(
        saved_counts.iter().all(|&count| count > 1000),
        "{saved_counts:?}"
    );
    let save = original.snapshot()?;

    for started_with in [&[0][..], &[512], &[512, 2048], &[2048, 512]] {
        let mut restored = a2000_with_boards(started_with, two_board_program())?;
        restored.restore(&save)?;
        assert_eq!(restored.config(), original.config());
        assert_eq!(counts(&restored), saved_counts);
        assert_eq!(restored.snapshot()?, save, "from {started_with:?}");
        if started_with == [0] {
            run_frames(&mut original, 3)?;
        }
        run_frames(&mut restored, 3)?;
        assert!(counts(&restored)[1] > saved_counts[1]);
        assert_eq!(restored.snapshot()?, original.snapshot()?);

        // The restored machine still knows about both boards.
        restored.reset(emu198x_shell::ResetKind::Hard);
        assert_eq!(board_bases(&restored), [None, None]);
    }
    Ok(())
}

#[test]
fn a_hard_reset_keeps_two_boards_and_configures_them_again() -> Result<(), Box<dyn Error>> {
    use emu198x_shell::{MachineCore, ResetKind};

    let mut rt = a2000_with_boards(&[2048, 512], two_board_program())?;
    run_frames(&mut rt, 3)?;
    let first = board_bases(&rt);
    assert!(first.iter().all(Option::is_some));
    rt.reset(ResetKind::Hard);
    assert_eq!(board_bases(&rt), [None, None]);
    assert_eq!(
        rt.machine()
            .autoconfig_boards()
            .iter()
            .map(common_commodore_amiga_ocs::AutoconfigBoard::ram_size)
            .collect::<Vec<_>>(),
        [2048 * 1024, 512 * 1024]
    );
    run_frames(&mut rt, 3)?;
    assert_eq!(board_bases(&rt), first);
    Ok(())
}

/// The configuration in a save says how much fast RAM there is in all, so
/// boards that come to anything else don't load.
#[test]
fn a_save_whose_boards_disagree_with_its_configuration_is_refused() -> Result<(), Box<dyn Error>> {
    use common_commodore_amiga_ocs::AutoconfigBoard;
    use emu198x_shell::MachineCore;

    let mut rt = a2000_with_boards(&[512], blank_kickstart())?;
    rt.machine_mut()
        .fit_autoconfig_board(AutoconfigBoard::fast_ram(512));
    let save = rt.snapshot()?;
    let mut fresh = a2000_with_boards(&[512], blank_kickstart())?;
    let before = fresh.snapshot()?;
    let error = fresh.restore(&save).expect_err("a board too many");
    assert!(error.to_string().contains("fast RAM mismatch"), "{error}");
    assert_eq!(fresh.snapshot()?, before);

    // Two boards that add up, but not in a machine that takes only one.
    let mut rt = AmigaA500Rev5PalRuntime::with_config(
        Model::A500OcsPal.config().with_fast_boards(&[1024])?,
        blank_kickstart(),
    )?;
    rt.machine_mut()
        .fit_autoconfig_board(AutoconfigBoard::fast_ram(1024));
    let save = rt.snapshot()?;
    let error = rt.restore(&save).expect_err("one slot").to_string();
    assert!(error.contains("only the A2000"), "{error}");
    Ok(())
}
