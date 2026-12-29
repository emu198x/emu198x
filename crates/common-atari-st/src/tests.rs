use super::*;

/// A 192 KB ROM whose reset vectors start a loop at `$FC0008`:
/// `move.w #$2700,sr; bra.s *`.
fn loop_rom() -> Vec<u8> {
    let mut rom = vec![0; 0x3_0000];
    rom[0..4].copy_from_slice(&0x0000_8000u32.to_be_bytes());
    rom[4..8].copy_from_slice(&0x00FC_0008u32.to_be_bytes());
    rom[8..14].copy_from_slice(&[0x46, 0xFC, 0x27, 0x00, 0x60, 0xFE]);
    rom
}

/// Where [`rom_with`] puts its code.
pub(crate) const ROM_START: u32 = 0xFC_0008;

/// A 192 KB ROM that starts running `code` at [`ROM_START`].
pub(crate) fn rom_with(code: &[u16]) -> Vec<u8> {
    let mut rom = loop_rom();
    for (word, bytes) in code.iter().zip(rom[8..].as_chunks_mut::<2>().0) {
        *bytes = word.to_be_bytes();
    }
    rom
}

fn st(model: Model, standard: VideoStandard, monitor: Monitor) -> AtariSt {
    AtariSt::new(model, standard, monitor, loop_rom()).expect("192 KB ROM")
}

#[test]
fn tos_images_must_be_192_or_256_kb() {
    let error = AtariSt::new(
        Model::St520,
        VideoStandard::Pal,
        Monitor::Colour,
        vec![0; 1000],
    )
    .err()
    .expect("refused");
    assert_eq!(error, RomError::Size(1000));
    assert!(error.to_string().contains("1000"));
    let mut rom = loop_rom();
    rom.resize(0x4_0000, 0);
    let machine =
        AtariSt::new(Model::St1040, VideoStandard::Ntsc, Monitor::Mono, rom).expect("256 KB ROM");
    assert_eq!(machine.ram().len(), 1024 * 1024);
    assert_eq!(machine.cpu_hz(), NTSC_MASTER_HZ / 4);
    assert_eq!(machine.master_hz(), NTSC_MASTER_HZ);
    assert_eq!(machine.model(), Model::St1040);
    assert_eq!(machine.standard(), VideoStandard::Ntsc);
    assert_eq!(machine.monitor(), Monitor::Mono);
}

#[test]
fn a_pal_frame_is_313_lines_of_512_cycles() {
    let mut machine = st(Model::St520, VideoStandard::Pal, Monitor::Colour);
    machine.run_frame();
    assert_eq!(machine.run_frame(), 313 * 512);
    assert_eq!(machine.frame_width(), COLOUR_WIDTH);
    assert_eq!(machine.frame_height(), COLOUR_HEIGHT);
    assert_eq!(machine.framebuffer().len(), COLOUR_WIDTH * COLOUR_HEIGHT);
}

#[test]
fn the_reset_vectors_come_from_rom_and_ram_is_mapped() {
    let mut machine = st(Model::St520, VideoStandard::Pal, Monitor::Colour);
    assert_eq!(machine.peek(4), 0x00);
    assert_eq!(machine.peek(5), 0xFC);
    assert_eq!(machine.peek(0xFC_0008), 0x46);
    machine.poke(0x1000, 0xAB);
    assert_eq!(machine.peek(0x1000), 0xAB);
    assert_eq!(machine.peek(0xFF_8800), 0xFF);
    for _ in 0..1000 {
        machine.tick();
    }
    assert_eq!(machine.cycles(), 1000);
}

#[test]
fn the_mono_monitor_pulls_gpip_bit_7_low() {
    let colour = st(Model::St520, VideoStandard::Pal, Monitor::Colour);
    let mono = st(Model::St520, VideoStandard::Pal, Monitor::Mono);
    assert_eq!(
        colour.mfp.peek(emu198x_motorola_mfp_68901::reg::GPIP) & 0x80,
        0x80
    );
    assert_eq!(
        mono.mfp.peek(emu198x_motorola_mfp_68901::reg::GPIP) & 0x80,
        0
    );
}

#[test]
fn supervisor_io_and_bus_errors_follow_the_stf_map() {
    let mut machine = st(Model::St520, VideoStandard::Pal, Monitor::Colour);
    assert_eq!(machine.read(0x40_0000, true, true), None, "past RAM");
    assert_eq!(machine.read(0xFF_8A00, true, true), None, "no blitter");
    assert_eq!(machine.read(0xFF_8240, true, false), None, "user I/O");
    assert_eq!(machine.read(0x400, true, false), None, "user low RAM");
    // The loader of European Demos (1991) relies on this one.
    assert_eq!(machine.read(0, true, false), None, "user reset vector");
    assert_eq!(
        machine.read(0xFA_0000, true, false),
        Some(0xFFFF),
        "cartridge"
    );
    assert_eq!(machine.write(0xFC_0000, true, 0, true), None, "ROM write");
    assert_eq!(
        machine.read(0xFF_820B, false, true),
        Some(0xFF),
        "void byte"
    );
    assert_eq!(machine.read(0xFF_FA00, false, true), None, "MFP even byte");

    // TOS 1.02's search for the Mega ST's clock: no fault, and no clock.
    machine
        .write(0xFF_FC3B, false, 9, true)
        .expect("absent clock");
    machine
        .write(0xFF_FC25, false, 0x0A, true)
        .expect("absent clock");
    let read_back = machine.read(0xFF_FC25, false, true).expect("absent clock");
    assert_ne!(read_back & 0x0F, 0x0A, "nothing holds the pattern");

    machine
        .write(0xFF_8240, true, 0x0777, true)
        .expect("palette");
    assert_eq!(machine.read(0xFF_8240, true, true), Some(0x0777));
    machine
        .write(0xFF_8201, false, 0x12, true)
        .expect("video base high");
    assert_eq!(machine.read(0xFF_8201, false, true), Some(0x12));
    // One long write to $FF8200 sets the whole screen base (Robocop 3).
    machine
        .write(0xFF_8200, true, 0x0007, true)
        .expect("video base, high word");
    machine
        .write(0xFF_8202, true, 0x0080, true)
        .expect("video base, middle word");
    assert_eq!(machine.read(0xFF_8201, false, true), Some(0x07));
    assert_eq!(machine.read(0xFF_8203, false, true), Some(0x80));
    machine
        .write(0xFF_8260, false, 0x01, true)
        .expect("resolution");
    assert_eq!(machine.read(0xFF_8260, false, true).map(|v| v & 3), Some(1));
}

#[test]
fn psg_port_a_selects_the_floppy_drive_and_side() {
    let mut machine = st(Model::St520, VideoStandard::Pal, Monitor::Colour);
    machine
        .write(0xFF_8800, false, 7, true)
        .expect("select mixer");
    machine
        .write(0xFF_8802, false, 0xC0, true)
        .expect("ports out");
    machine
        .write(0xFF_8800, false, 14, true)
        .expect("select port A");
    machine
        .write(0xFF_8802, false, 0x04, true)
        .expect("drive A, side 1");
    assert_eq!(machine.floppy_side, 1);
    machine
        .write(0xFF_8800, false, 14, true)
        .expect("select port A");
    assert_eq!(machine.read(0xFF_8800, false, true), Some(0x04));
}

#[test]
fn disk_images_load_in_either_format() {
    let raw = vec![0u8; 737_280];
    let disk = disk_from_image(&raw).expect(".st");
    assert_eq!(disk.data().len(), 737_280);
    let msa = format198x_atari_st_msa::write(9, 2, &raw).expect("encode .msa");
    let disk = disk_from_image(&msa).expect(".msa");
    assert_eq!(disk.data().len(), 737_280);
    assert_eq!(msa_from_disk(&disk), Some(msa));
    assert_eq!(msa_from_disk(&Disk::new(vec![0; 100], 1, 1, 1, 512)), None);
    assert!(disk_from_image(&[0x0E, 0x0F, 0]).is_err());
    let error = disk_from_st(&[0; 100]).expect_err("too small");
    assert!(!error.to_string().is_empty());

    let mut machine = st(Model::St520, VideoStandard::Pal, Monitor::Colour);
    machine.insert_disk(0, disk);
    assert!(machine.disk(0).is_some());
    machine.reset();
    assert!(machine.disk(0).is_some(), "reset keeps the disk in");
    assert!(machine.eject_disk(0).is_some());
}

#[test]
fn a_snapshot_round_trips_without_the_rom() {
    let mut machine = st(Model::St520, VideoStandard::Pal, Monitor::Colour);
    machine.run_frame();
    let json = serde_json::to_string(&machine).expect("serialise");
    let mut restored: AtariSt = serde_json::from_str(&json).expect("deserialise");
    assert!(restored.rom().is_empty());
    restored.finish_restore(loop_rom()).expect("ROM");
    assert_eq!(restored.cycles(), machine.cycles());
    assert_eq!(restored.psg.variant(), Variant::Ym2149);
    assert_eq!(restored.run_frame(), machine.run_frame());
}

#[test]
fn audio_comes_out_at_48_khz() {
    let mut machine = st(Model::St520, VideoStandard::Pal, Monitor::Colour);
    for _ in 0..10 {
        machine.run_frame();
    }
    let samples = machine.take_audio().len() as u64;
    let expected = 10 * 313 * 512 * u64::from(AUDIO_SAMPLE_RATE) / machine.cpu_hz();
    assert!(samples.abs_diff(expected) <= 1, "{samples} vs {expected}");
}

// ---- EmuTOS ----

fn emutos() -> Option<Vec<u8>> {
    let path = std::env::var_os("EMU198X_EMUTOS_ROM")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| {
                std::path::Path::new(&home).join(".emu198x/test-data/emutos/etos192us.img")
            })
        })?;
    std::fs::read(path).ok()
}

/// A formatted 720 KB disk with nothing on it. EmuTOS spends 20 seconds or more
/// retrying an empty drive before it shows the desktop.
fn blank_disk() -> Disk {
    Disk::new(vec![0; 737_280], 80, 2, 9, 512)
}

/// The fraction of `pixels` equal to `colour`.
fn share(pixels: &[u32], colour: u32) -> f64 {
    pixels.iter().filter(|&&p| p == colour).count() as f64 / pixels.len() as f64
}

#[test]
fn emutos_boots_to_the_colour_desktop() {
    let Some(rom) = emutos() else {
        emu198x_test_skip::skip!(
            "EmuTOS 192K image unavailable; set EMU198X_EMUTOS_ROM or use ~/.emu198x/test-data/emutos"
        );
    };
    let mut machine =
        AtariSt::new(Model::St520, VideoStandard::Pal, Monitor::Colour, rom).expect("EmuTOS");
    machine.fdc.insert_disk(0, blank_disk());
    for _ in 0..50 * 12 {
        machine.run_frame();
    }
    if let Some(path) = std::env::var_os("ST_DUMP") {
        dump(&machine, std::path::Path::new(&path));
    }
    let width = machine.frame_width();
    let row = |y: usize| &machine.framebuffer()[y * width..(y + 1) * width];
    // Low resolution, 320 × 200 doubled, inside 64 pixels of border.
    let screen_row = |y: usize| &row(usize::from(BORDER_LINES) + y)[64..64 + 640];
    // The menu bar is white on the top line of text.
    let menu: Vec<u32> = (2..8).flat_map(|y| screen_row(y).to_vec()).collect();
    assert!(share(&menu, 0xFF_FFFF) > 0.5, "menu bar");
    // The desktop beneath is a green and white dither, edge to edge.
    for (left, right) in [(0, 40), (300, 340), (600, 640)] {
        let desk: Vec<u32> = (60..180)
            .flat_map(|y| screen_row(y)[left..right].to_vec())
            .collect();
        let green = share(&desk, 0x00_FF00);
        assert!(
            green > 0.4 && green < 0.6,
            "green desktop at {left}: {green}"
        );
    }
}

#[test]
fn emutos_boots_to_the_mono_desktop() {
    let Some(rom) = emutos() else {
        emu198x_test_skip::skip!(
            "EmuTOS 192K image unavailable; set EMU198X_EMUTOS_ROM or use ~/.emu198x/test-data/emutos"
        );
    };
    let mut machine =
        AtariSt::new(Model::St1040, VideoStandard::Pal, Monitor::Mono, rom).expect("EmuTOS");
    machine.fdc.insert_disk(0, blank_disk());
    for _ in 0..71 * 12 {
        machine.run_frame();
    }
    if let Some(path) = std::env::var_os("ST_DUMP_MONO") {
        dump(&machine, std::path::Path::new(&path));
    }
    assert_eq!(machine.frame_width(), MONO_WIDTH);
    let pixels = machine.framebuffer();
    let black = share(pixels, 0);
    // The menu bar's white runs edge to edge, below its row of text.
    assert_eq!(
        share(&pixels[17 * MONO_WIDTH..18 * MONO_WIDTH], 0xFF_FFFF),
        1.0,
        "menu bar"
    );
    // The desktop is a dither pattern, the menu bar white with black text.
    assert!(black > 0.2 && black < 0.8, "black share {black}");
}

/// Write the framebuffer as a binary PPM, for looking at by eye.
fn dump(machine: &AtariSt, path: &std::path::Path) {
    let mut out = format!(
        "P6 {} {} 255\n",
        machine.frame_width(),
        machine.frame_height()
    )
    .into_bytes();
    for &pixel in machine.framebuffer() {
        out.extend([(pixel >> 16) as u8, (pixel >> 8) as u8, pixel as u8]);
    }
    std::fs::write(path, out).expect("dump");
}

/// A 720 KB disk whose executable boot sector stores `$CAFEBABE` at `$600`.
fn boot_disk() -> Vec<u8> {
    let mut disk = vec![0u8; 737_280];
    let boot = &mut disk[..512];
    boot[0..2].copy_from_slice(&[0x60, 0x3C]);
    boot[0x0B..0x0D].copy_from_slice(&512u16.to_le_bytes());
    boot[0x0D] = 2;
    boot[0x0E..0x10].copy_from_slice(&1u16.to_le_bytes());
    boot[0x10] = 2;
    boot[0x11..0x13].copy_from_slice(&112u16.to_le_bytes());
    boot[0x13..0x15].copy_from_slice(&1440u16.to_le_bytes());
    boot[0x15] = 0xF9;
    boot[0x16..0x18].copy_from_slice(&5u16.to_le_bytes());
    boot[0x18..0x1A].copy_from_slice(&9u16.to_le_bytes());
    boot[0x1A..0x1C].copy_from_slice(&2u16.to_le_bytes());
    // move.l #$CAFEBABE,$600.w; rts
    boot[0x3E..0x48].copy_from_slice(&[0x21, 0xFC, 0xCA, 0xFE, 0xBA, 0xBE, 0x06, 0x00, 0x4E, 0x75]);
    // TOS runs a boot sector whose words sum to $1234.
    let sum = boot[..510].chunks(2).fold(0u16, |sum, w| {
        sum.wrapping_add(u16::from_be_bytes([w[0], w[1]]))
    });
    boot[510..512].copy_from_slice(&0x1234u16.wrapping_sub(sum).to_be_bytes());
    disk
}

#[test]
fn emutos_runs_a_floppy_boot_sector_through_the_dma_chip() {
    let Some(rom) = emutos() else {
        emu198x_test_skip::skip!(
            "EmuTOS 192K image unavailable; set EMU198X_EMUTOS_ROM or use ~/.emu198x/test-data/emutos"
        );
    };
    let mut machine =
        AtariSt::new(Model::St520, VideoStandard::Pal, Monitor::Colour, rom).expect("EmuTOS");
    machine.fdc.insert_disk(0, blank_disk());
    machine.insert_disk(0, disk_from_st(&boot_disk()).expect("720 KB"));
    for _ in 0..50 * 10 {
        machine.run_frame();
        if machine.peek(0x600) == 0xCA {
            break;
        }
    }
    let marker: Vec<u8> = (0x600..0x604).map(|a| machine.peek(a)).collect();
    assert_eq!(marker, [0xCA, 0xFE, 0xBA, 0xBE]);
}

#[test]
fn the_display_origin_is_where_the_first_pixel_lands() {
    // Low resolution's pixel is two framebuffer pixels wide, medium's one.
    for (resolution, width) in [(0u16, 2), (1, 1)] {
        let mut machine = st(Model::St520, VideoStandard::Pal, Monitor::Colour);
        let mut io = |address, is_word, value| {
            machine
                .write(address, is_word, value, true)
                .expect("I/O write");
        };
        io(0xFF_8201, false, 0x01); // the screen at $10000
        io(0xFF_8203, false, 0x00);
        io(0xFF_8240, true, 0x000);
        io(0xFF_8242, true, 0x777);
        io(0xFF_8260, false, resolution);
        // The screen's first pixel, alone, in colour 1.
        machine.poke(0x1_0000, 0x80);
        machine.run_frame();
        machine.run_frame();
        let frame_width = machine.frame_width();
        let lit: Vec<(usize, usize)> = machine
            .framebuffer()
            .iter()
            .enumerate()
            .filter(|&(_, &pixel)| pixel == 0xFF_FFFF)
            .map(|(i, _)| (i % frame_width, i / frame_width))
            .collect();
        let (x, y) = machine.display_origin();
        let expected: Vec<(usize, usize)> = (x..x + width).map(|x| (x, y)).collect();
        assert_eq!(lit, expected, "resolution {resolution}");
    }
}

#[test]
fn line_a_init_needs_a_handler() {
    // The loop ROM installs no line-A handler: the vector is zero.
    let mut machine = st(Model::St520, VideoStandard::Pal, Monitor::Colour);
    machine.run_frame();
    assert_eq!(machine.line_a_base(), None);
}

#[test]
fn emutos_answers_line_a_init_and_its_vdi_follows_the_mouse() {
    let Some(rom) = emutos() else {
        emu198x_test_skip::skip!(
            "EmuTOS 192K image unavailable; set EMU198X_EMUTOS_ROM or use ~/.emu198x/test-data/emutos"
        );
    };
    let mut machine =
        AtariSt::new(Model::St520, VideoStandard::Pal, Monitor::Colour, rom).expect("EmuTOS");
    machine.fdc.insert_disk(0, blank_disk());
    for _ in 0..50 * 12 {
        machine.run_frame();
    }
    let base = machine.line_a_base().expect("$A000 answered");
    let ram_before = machine.ram().to_vec();
    assert_eq!(machine.line_a_base(), Some(base), "the same base again");
    assert!(
        machine.ram() == ram_before.as_slice(),
        "asking changed nothing"
    );
    // GCURX and GCURY, 602 and 600 bytes below the base.
    let cursor = |m: &AtariSt| {
        let word = |at: u32| i16::from_be_bytes([m.peek(at), m.peek(at + 1)]);
        (word(base - 602), word(base - 600))
    };
    let before = cursor(&machine);
    machine.mouse_move(10, -7);
    for _ in 0..2 {
        machine.run_frame();
    }
    assert_eq!(cursor(&machine), (before.0 + 10, before.1 - 7));
}

/// Read the addressed sector through the same controller the ST mounts it in.
fn sector_at(disk: Disk, track: u8, side: u8, sector: u8) -> Vec<u8> {
    let mut fdc = Wd1770::new();
    fdc.insert_disk(0, disk);
    fdc.set_drive(0);
    fdc.set_side(side);
    fdc.write(3, track);
    fdc.write(0, 0x10); // Seek.
    assert!((0..1024).any(|_| {
        fdc.tick();
        fdc.intrq()
    }));
    assert_eq!(fdc.head_track(), track);
    fdc.read(0);

    fdc.write(2, sector);
    fdc.write(0, 0x80); // Read Sector.
    assert!(
        (0..1024).any(|_| {
            fdc.tick();
            fdc.drq()
        }),
        "sector {track}/{side}/{sector} is readable (status {:02x})",
        fdc.peek_status()
    );
    (0..512).map(|_| fdc.read(3)).collect()
}

#[test]
fn stale_one_sided_bpb_does_not_hide_the_second_side() {
    let mut bytes = vec![0; 82 * 2 * 9 * 512];
    for (at, value) in [(0x0B, 512u16), (0x13, 82 * 9), (0x18, 9), (0x1A, 1)] {
        bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    let last = bytes.len() - 512;
    bytes[last..].fill(0x76);
    // The file codec preserves junk after the sectors. The ST drive mounts
    // sectors only, as it always has.
    bytes.extend_from_slice(b"tail");
    let disk = disk_from_st(&bytes).expect("mount .st");
    assert_eq!(sector_at(disk.clone(), 81, 1, 9), vec![0x76; 512]);
    assert_eq!(disk.data(), &bytes[..bytes.len() - 4]);
}

#[test]
fn msa_export_keeps_the_mounted_geometry_without_a_bpb() {
    // 80 x 2 x 8 sectors has the same size as 64 x 2 x 10. The bytes
    // cannot tell those layouts apart, but the archive header can.
    let mut raw = vec![0; 80 * 2 * 8 * 512];
    let last = raw.len() - 512;
    raw[last..].fill(0xA6);
    let original = format198x_atari_st_msa::write(8, 2, &raw).expect("encode .msa fixture");
    let disk = disk_from_msa(&original).expect("mount the original .msa");
    assert_eq!(sector_at(disk.clone(), 79, 1, 8), vec![0xA6; 512]);

    let encoded = msa_from_disk(&disk).expect("export using mounted geometry");
    assert_eq!(&encoded[..10], &[0x0E, 0x0F, 0, 8, 0, 1, 0, 0, 0, 79]);
    let restored = disk_from_msa(&encoded).expect("remount");
    assert_eq!(restored.data(), raw);
    assert_eq!(sector_at(restored, 79, 1, 8), vec![0xA6; 512]);
}

#[test]
fn msa_export_rejects_a_disk_that_would_lose_its_geometry() {
    for disk in [
        Disk::new(vec![0; 512], 1, 1, 1, 512).with_first_sector_id(0),
        Disk::new(vec![0; 1024], 1, 1, 1, 1024),
        Disk::new(vec![0; 1024], 2, 1, 2, 512),
        Disk::new(vec![0; 1024], 1, 1, 1, 512),
        Disk::new(vec![0; 1536], 1, 3, 1, 512),
        Disk::new(vec![0; 512], usize::MAX, 2, 1, 512),
    ] {
        assert_eq!(msa_from_disk(&disk), None);
    }
}

/// Every wire of the four-player adapter, read back through the chips as the
/// 68000 sees them: YM2149 ports B and A, then the MFP's GPIP.
#[test]
fn printer_port_joysticks_ground_the_lines_games_read() {
    let mut machine = st(Model::St520, VideoStandard::Pal, Monitor::Colour);
    let read = |machine: &mut AtariSt| {
        machine.psg.select_register(15);
        let b = machine.psg.read_data();
        machine.psg.select_register(14);
        let gpip = machine.mfp.peek(emu198x_motorola_mfp_68901::reg::GPIP);
        (b, machine.psg.read_data(), gpip & 1)
    };
    machine.joystick(2, Stick(Stick::UP));
    assert_eq!(read(&mut machine), (0xFF, 0xFF, 1), "no adapter");

    machine.set_printer_joysticks(Some([Stick::default(); 2]));
    for (port, stick, expected) in [
        (2, Stick::UP, (0xFE, 0xFF, 1)),
        (2, Stick::DOWN, (0xFD, 0xFF, 1)),
        (2, Stick::LEFT, (0xFB, 0xFF, 1)),
        (2, Stick::RIGHT, (0xF7, 0xFF, 1)),
        (2, Stick::FIRE, (0xFF, 0xDF, 1)),
        (3, Stick::UP, (0xEF, 0xFF, 1)),
        (3, Stick::DOWN, (0xDF, 0xFF, 1)),
        (3, Stick::LEFT, (0xBF, 0xFF, 1)),
        (3, Stick::RIGHT, (0x7F, 0xFF, 1)),
        (3, Stick::FIRE, (0xFF, 0xFF, 0)),
    ] {
        machine.joystick(port, Stick(stick));
        assert_eq!(read(&mut machine), expected, "port {port}, {stick:#04x}");
        machine.reset();
        assert_eq!(read(&mut machine), expected, "a reset leaves the switches");
        machine.joystick(port, Stick::default());
        assert_eq!(read(&mut machine), (0xFF, 0xFF, 1));
    }
}

/// *Gauntlet II* waits for the WD1772 to stop the motor before it goes on.
#[test]
fn the_floppy_motor_stops_after_nine_idle_revolutions() {
    const MOTOR_ON: u8 = 0x80;
    for standard in [VideoStandard::Pal, VideoStandard::Ntsc] {
        let mut machine = st(Model::St520, standard, Monitor::Colour);
        machine.reset();
        machine.finish_restore(loop_rom()).expect("192 KB ROM");
        machine.fdc.write(0, 0x08); // Restore, without waiting for the motor.
        let revolution = machine.cpu_hz() / 5;
        let mut run = |revolutions: u64| {
            for _ in 0..revolutions * revolution {
                machine.fdc.tick();
            }
            machine.fdc.peek_status() & MOTOR_ON != 0
        };
        assert!(run(8), "{standard:?}: still turning");
        assert!(!run(2), "{standard:?}: stopped");
    }
}

/// *Froggies Over the Fence* sends a seek, and only then enables the interrupt
/// it waits for. The motor takes six turns to start and each track 6 ms.
#[test]
fn a_seek_takes_as_long_as_the_drive_does() {
    for standard in [VideoStandard::Pal, VideoStandard::Ntsc] {
        let mut machine = st(Model::St520, standard, Monitor::Colour);
        for restored in [false, true] {
            if restored {
                machine.finish_restore(loop_rom()).expect("192 KB ROM");
            } else {
                machine.reset();
            }
            let ms = machine.cpu_hz() / 1000;
            let mut seek = |track: u8| {
                machine.fdc.read(0);
                machine.fdc.write(3, track);
                machine.fdc.write(0, 0x10);
                (1..100_000_000u64)
                    .find(|_| {
                        machine.fdc.tick();
                        machine.fdc.intrq()
                    })
                    .expect("the seek finishes")
                    / ms
            };
            if !restored {
                assert_eq!(seek(0), 1200, "{standard:?}: from a stopped motor");
            }
            assert_eq!(seek(10), 60, "{standard:?}, restored: {restored}");
            assert_eq!(seek(0), 60, "{standard:?}, restored: {restored}");
        }
    }
}

/// *Strider* (1989) hangs if a seek always ends at the same point between
/// TOS's reads of the drive's status, so a verify ends wherever the disk is.
/// Reset leaves the disk turning, and a saved state carries on exactly.
#[test]
fn a_verify_ends_where_the_disk_is_after_a_reset_and_a_restore() {
    let verify = |machine: &mut AtariSt| {
        machine.fdc.write(0, 0x04);
        (1..20_000_000u32)
            .find(|_| {
                machine.tick();
                machine.fdc.intrq()
            })
            .expect("the verify ends")
    };
    let started_after = |ticks: u32| {
        let mut machine = st(Model::St520, VideoStandard::Pal, Monitor::Colour);
        machine.insert_disk(0, blank_disk());
        for _ in 0..ticks {
            machine.tick();
        }
        machine.reset();
        let json = serde_json::to_string(&machine).expect("serialise");
        let mut restored: AtariSt = serde_json::from_str(&json).expect("deserialise");
        restored.finish_restore(loop_rom()).expect("ROM");
        let taken = verify(&mut machine);
        assert_eq!(verify(&mut restored), taken);
        taken
    };
    assert_eq!(started_after(1_000) - started_after(6_000), 5_000);
}

/// WSDETECT 1.0 by Troed of SYNC (2015, CC0), which tells a real ST's four
/// wakestates apart by the length of one line. It locks to the video counter,
/// then changes the sync and resolution registers at counted cycles, some of
/// them two off the four-cycle rhythm. The program and its expected lengths
/// are the author's; `wsdetect.s` adds only a start-up and stores the result.
#[test]
fn wsdetect_finds_each_wakestate() {
    use emu198x_atari_st_glue_mmu::Wakestate;
    let program = include_bytes!("wsdetect.bin");
    for (state, bytes) in [
        (Wakestate::One, 162),
        (Wakestate::Two, 54),
        (Wakestate::Three, 206),
        (Wakestate::Four, 204),
    ] {
        let mut rom = vec![0; 0x3_0000];
        rom[..program.len()].copy_from_slice(program);
        let mut machine =
            AtariSt::new(Model::St1040, VideoStandard::Pal, Monitor::Colour, rom).expect("ROM");
        machine.glue.set_wakestate(state);
        for _ in 0..5 {
            machine.run_frame();
        }
        let length = u16::from_be_bytes([machine.peek(0x600), machine.peek(0x601)]);
        assert_eq!(length, bytes, "{state:?}");
    }
}

const MOVE_B: u8 = 0x10;
const MOVE_L: u8 = 0x20;

/// The CPU cycles one pass of `move address.w,d0; bra.s` takes.
fn read_loop_cycles(size: u8, address: u16) -> u64 {
    let mut rom = loop_rom();
    rom[8..14].copy_from_slice(&[size, 0x38, (address >> 8) as u8, address as u8, 0x60, 0xFA]);
    let mut machine =
        AtariSt::new(Model::St520, VideoStandard::Pal, Monitor::Colour, rom).expect("192 KB ROM");
    let mut passes = Vec::new();
    let mut starts = 0;
    while passes.len() < 6 {
        machine.tick();
        let cpu = &machine.cpu;
        if cpu.instruction_starts != starts {
            starts = cpu.instruction_starts;
            if cpu.instr_start_pc == 0xFC_0008 {
                passes.push(machine.cycles());
            }
        }
    }
    passes[5] - passes[4]
}

/// Dark Side of the Spoon and Syntax Terror decrypt their loaders with the
/// video counter while they read the MFP. Only four extra cycles give code.
#[test]
fn the_mfp_answers_four_cycles_later_than_ram() {
    assert_eq!(
        read_loop_cycles(MOVE_B, 0xFA09),
        read_loop_cycles(MOVE_B, 0x0100) + 4
    );
}

/// The sound chip takes one cycle longer than RAM for each access, and the
/// next instruction waits for the four-cycle rhythm. So a long access costs no
/// more than a byte, which the full-screen loop of Dark Side of the Spoon needs.
#[test]
fn the_sound_chip_answers_one_cycle_later_than_ram() {
    for size in [MOVE_B, MOVE_L] {
        assert_eq!(
            read_loop_cycles(size, 0x8800),
            read_loop_cycles(size, 0x0100) + 4
        );
    }
}

/// How late, in cycles, the handler for `vector` starts each time a program
/// waits for it with `STOP`, from the first of the latest onwards.
fn blank_interrupt_delays(vector: u32, mask: u8) -> Vec<u16> {
    const HANDLER: u32 = 0xFC_0020;
    let mut rom = loop_rom();
    // loop: stop #mask; bra.s loop
    rom[8..14].copy_from_slice(&[0x4E, 0x72, mask, 0x00, 0x60, 0xFA]);
    rom[0x20..0x22].copy_from_slice(&[0x4E, 0x73]); // rte
    let mut machine =
        AtariSt::new(Model::St520, VideoStandard::Pal, Monitor::Colour, rom).expect("192 KB ROM");
    for vector in [0x68, 0x70] {
        for (address, byte) in (vector..).zip(HANDLER.to_be_bytes()) {
            machine.poke(address, byte);
        }
    }
    let mut entries = Vec::new();
    let mut starts = 0;
    while entries.len() < 16 {
        machine.tick();
        let cpu = &machine.cpu;
        if cpu.instruction_starts != starts {
            starts = cpu.instruction_starts;
            let (line, cycle) = machine.glue.position();
            // Line 0 has both interrupts, so the line one skips it.
            if cpu.instr_start_pc == HANDLER && (line == 0) == (vector == 0x70) {
                entries.push(cycle);
            }
        }
    }
    let earliest = *entries.iter().min().expect("entries");
    let mut delays: Vec<u16> = entries.iter().map(|entry| entry - earliest).collect();
    let first = delays.iter().position(|&cycles| cycles == 8).expect("8");
    delays.drain(..first);
    delays.truncate(10);
    delays
}

/// The 68000 waits for its E clock before it takes a blank interrupt, and
/// neither a line nor a frame is a whole number of E cycles. On a real ST the
/// delay after a `STOP` repeats 8, 0, 4, 0, 4 (atari-forum.com, post 78364):
/// the vertical blank's order here. The horizontal blank's delays are the same
/// five in the order a 512-cycle line gives.
#[test]
fn blank_interrupts_wait_for_the_e_clock() {
    assert_eq!(
        blank_interrupt_delays(0x70, 0x23),
        [8, 0, 4, 0, 4, 8, 0, 4, 0, 4]
    );
    assert_eq!(
        blank_interrupt_delays(0x68, 0x21),
        [8, 4, 4, 0, 0, 8, 4, 4, 0, 0]
    );
}
