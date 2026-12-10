//! VICE VICII testbench — pixel-oracle validation for the VIC-II VC/VCBASE/RC
//! rewrite (Increment 5).
//!
//! The VICE test programs (`~/.emu198x/test-suites/c64-vicii/`, external +
//! env-gated) render patterns whose *correctness is the rendered image*; each
//! ships a reference PNG per chip revision. This harness boots real C64 ROMs,
//! runs a test program, and compares our framebuffer against VICE's PAL 6569
//! reference (`<name>.prg.png`).
//!
//! Gated on both the ROM dir (`~/.emu198x/roms/commodore-c64/`) and the
//! testbench dir; skips cleanly when either is absent. See
//! `docs/plans/2026-06-30-c64-vic-ii-vc-vcbase-rc-rewrite.md` (Increment 5)
//! and the memory note `project_c64_vicii_testbench`.

mod common;

use std::path::PathBuf;

use common::local_rom_firmware;
use emu198x_common_commodore_c64::timing::{TIMING_NTSC_BREADBIN, TIMING_PAL_BREADBIN};
use emu198x_mos_vic_ii::{FB_HEIGHT, FB_WIDTH};
use emu198x_runtime_commodore_c64::{
    C64Runtime, C64SessionQueryProvider, DEFAULT_INTER_CHAR_FRAMES, DEFAULT_KEY_HOLD_FRAMES,
    DEFAULT_TYPE_SETTLE_FRAMES, Model, type_string,
};
use emu198x_shell::HeadlessSession;
use sha2::{Digest, Sha256};

/// The explicitly configured testbench, or the conventional per-user staging
/// directory when no explicit path is supplied.
fn testbench_dir() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("EMU198X_C64_VICII_TESTBENCH_DIR") {
        let path = PathBuf::from(path);
        return path.exists().then_some(path);
    }
    let home = std::env::var("HOME").ok()?;
    let path = PathBuf::from(home).join(".emu198x/test-suites/c64-vicii");
    path.exists().then_some(path)
}

/// True when the real C64 ROM set is staged locally.
fn roms_present() -> bool {
    let rom_dir = std::env::var("EMU198X_C64_ROM_DIR")
        .map(PathBuf::from)
        .or_else(|_| {
            std::env::var("HOME")
                .map(|home| PathBuf::from(home).join(".emu198x/roms/commodore-c64"))
        });
    rom_dir
        .map(|path| {
            ["kernal.rom", "basic.rom", "chargen.rom"]
                .iter()
                .all(|name| path.join(name).is_file())
        })
        .unwrap_or(false)
}

/// Boot real ROMs, load a testbench `.prg` (relative to the testbench dir),
/// RUN it, settle for `settle_frames`, and return the ARGB framebuffer. Sprites
/// render through the draw-stage sequencer (the shipping default).
fn run_testprog(rel_prg: &str, settle_frames: u32) -> Vec<u32> {
    run_testprog_on(
        rel_prg,
        settle_frames,
        Model::C64PalBreadbin,
        TIMING_PAL_BREADBIN.cycles_per_frame,
    )
}

/// As `run_testprog`, but on an explicit model (PAL vs NTSC) + its frame length.
fn run_testprog_on(
    rel_prg: &str,
    settle_frames: u32,
    model: Model,
    cycles_per_frame: u32,
) -> Vec<u32> {
    let mut session = prepare_testprog_on(rel_prg, model, cycles_per_frame);
    session
        .run_frames(settle_frames)
        .expect("settle frames should run");

    session.machine_mut().machine_mut().framebuffer().to_vec()
}

/// Boot, load and start one testbench program without consuming its requested
/// observation interval.
fn prepare_testprog_on(
    rel_prg: &str,
    model: Model,
    cycles_per_frame: u32,
) -> HeadlessSession<C64Runtime, C64SessionQueryProvider> {
    prepare_testprog_on_after_boot(rel_prg, model, cycles_per_frame, 150)
}

fn prepare_testprog_on_after_boot(
    rel_prg: &str,
    model: Model,
    cycles_per_frame: u32,
    boot_frames: u32,
) -> HeadlessSession<C64Runtime, C64SessionQueryProvider> {
    let dir = testbench_dir().expect("testbench dir checked by caller");
    let prg = std::fs::read(dir.join(rel_prg)).expect("testbench .prg should read");

    let firmware = local_rom_firmware();
    let runtime = C64Runtime::from_firmware(model, &firmware)
        .expect("real C64 firmware should construct a runtime");
    let mut session = HeadlessSession::new_with_query_provider(
        runtime,
        u64::from(cycles_per_frame),
        C64SessionQueryProvider,
    );

    // Boot to the READY prompt (real hardware ~2.5 s; 150 PAL frames = 3 s).
    session.run_frames(boot_frames).expect("boot should run");

    // Load the program image into RAM and fix the BASIC end-of-program pointer
    // (VARTAB, $2D/$2E) so RUN finds the program's end and the SYS stub runs.
    let load_addr = session
        .machine_mut()
        .load_prg_bytes(&prg)
        .expect("testbench .prg should load");
    let end = load_addr + (prg.len() as u16 - 2);
    {
        let machine = session.machine_mut().machine_mut();
        machine.cpu_write(0x2D, (end & 0xFF) as u8);
        machine.cpu_write(0x2E, (end >> 8) as u8);
    }

    type_string(
        &mut session,
        "RUN\n",
        DEFAULT_KEY_HOLD_FRAMES,
        DEFAULT_TYPE_SETTLE_FRAMES,
    )
    .expect("typing RUN should succeed");
    session
}

/// Write an ARGB framebuffer as an RGB PNG (calibration aid).
fn write_framebuffer_png(path: &str, fb: &[u32]) {
    let mut rgb = Vec::with_capacity(fb.len() * 3);
    for &px in fb {
        rgb.push((px >> 16) as u8);
        rgb.push((px >> 8) as u8);
        rgb.push(px as u8);
    }
    let file = std::fs::File::create(path).expect("png path should be writable");
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), FB_WIDTH, FB_HEIGHT);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("png header");
    writer.write_image_data(&rgb).expect("png data");
}

/// Crop offset of our 416x312 framebuffer to VICE's 384x272 reference window,
/// derived by `calibrate_gfxfetch_alignment`: 16px extra border, left and top.
const VICE_CROP_X: u32 = 16;
const VICE_CROP_Y: u32 = 16;

/// A decoded reference PNG: RGB pixels + dimensions.
struct RefImage {
    width: u32,
    height: u32,
    color_type: &'static str,
    rgb: Vec<u8>,
}

fn decode_reference_png(path: &PathBuf) -> RefImage {
    let file = std::fs::File::open(path).expect("reference PNG should open");
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    // Sprite split references also include palette-indexed PNGs. Expand
    // those before applying the same C64 colour-index comparison.
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().expect("reference PNG header");
    let mut buf = vec![0u8; reader.output_buffer_size().expect("png buffer size")];
    let info = reader.next_frame(&mut buf).expect("reference PNG frame");
    buf.truncate(info.buffer_size());
    // Reference PNGs are 8-bit; normalise to RGB (drop alpha if present).
    let (color_type, rgb) = match info.color_type {
        png::ColorType::Rgb => ("rgb8", buf),
        png::ColorType::Rgba => (
            "rgba8",
            buf.as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2]])
                .collect(),
        ),
        other => panic!("unexpected reference PNG colour type: {other:?}"),
    };
    RefImage {
        width: info.width,
        height: info.height,
        color_type,
        rgb,
    }
}

/// Nearest C64 colour index (0-15) for an RGB triple, by squared Euclidean
/// distance to our palette. VICE's reference PNGs use a different palette
/// (different RGB byte values for the same 16 colours), so comparison is by
/// colour *index*, not raw RGB.
fn nearest_c64_index(r: u8, g: u8, b: u8) -> u8 {
    let mut best = (u32::MAX, 0u8);
    for (i, &argb) in emu198x_mos_vic_ii::palette::PALETTE.iter().enumerate() {
        let (pr, pg, pb) = ((argb >> 16) as u8, (argb >> 8) as u8, argb as u8);
        let d = (i32::from(r) - i32::from(pr)).pow(2)
            + (i32::from(g) - i32::from(pg)).pow(2)
            + (i32::from(b) - i32::from(pb)).pow(2);
        if (d as u32) < best.0 {
            best = (d as u32, i as u8);
        }
    }
    best.1
}

/// Fraction of pixels whose C64 colour index matches when the reference is
/// placed at (`dx`,`dy`) within our framebuffer.
struct IndexedComparison {
    matched_pixels: usize,
    actual: Vec<u8>,
    reference: Vec<u8>,
}

fn compare_indexed(fb: &[u32], reference: &RefImage, dx: u32, dy: u32) -> IndexedComparison {
    let mut matched_pixels = 0usize;
    let total = (reference.width * reference.height) as usize;
    let mut actual_indices = Vec::with_capacity(total);
    let mut reference_indices = Vec::with_capacity(total);
    for ry in 0..reference.height {
        for rx in 0..reference.width {
            let oi = ((dy + ry) * FB_WIDTH + (dx + rx)) as usize;
            let px = fb[oi];
            let ours = nearest_c64_index((px >> 16) as u8, (px >> 8) as u8, px as u8);
            let ri = ((ry * reference.width + rx) * 3) as usize;
            let theirs = nearest_c64_index(
                reference.rgb[ri],
                reference.rgb[ri + 1],
                reference.rgb[ri + 2],
            );
            actual_indices.push(ours);
            reference_indices.push(theirs);
            if ours == theirs {
                matched_pixels += 1;
            }
        }
    }
    IndexedComparison {
        matched_pixels,
        actual: actual_indices,
        reference: reference_indices,
    }
}

fn match_fraction(fb: &[u32], reference: &RefImage, dx: u32, dy: u32) -> f64 {
    let comparison = compare_indexed(fb, reference, dx, dy);
    comparison.matched_pixels as f64 / comparison.reference.len() as f64
}

fn sha256_hex(bytes: &[u8]) -> String {
    // Formatted by hand rather than with `{:x}`. RustCrypto's digest output
    // stopped implementing `LowerHex` when it moved from `GenericArray` to
    // `hybrid-array`, so the format string fails to compile on sha2 0.11.
    // Iterating the bytes works on both, which keeps this independent of
    // which version is pinned.
    use std::fmt::Write as _;
    Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// Calibration: dump our `gfxfetch` framebuffer and search for the crop offset
/// that best matches VICE's 384x272 reference, reporting the best alignment +
/// match fraction. Drives the constants baked into the real comparison test.
#[test]
#[ignore = "DIAGNOSTIC: calibration aid: derives crop offset + palette match vs VICE reference"]
fn calibrate_gfxfetch_alignment() {
    if !roms_present() || testbench_dir().is_none() {
        emu198x_test_skip::skip!("C64 ROMs or VIC-II testbench not staged");
    }
    let dir = testbench_dir().expect("checked");
    let reference = decode_reference_png(&dir.join("gfxfetch/references/gfxfetch.prg.png"));
    eprintln!("reference {}x{}", reference.width, reference.height);

    let fb = run_testprog("gfxfetch/gfxfetch.prg", 60);
    write_framebuffer_png("/tmp/vicii_gfxfetch_ours.png", &fb);

    // Offset (16,16) established by the full search: our 416x312 buffer has
    // 16px extra border on the left and top vs VICE's 384x272 window.
    let (dx, dy) = (16u32, 16u32);
    eprintln!(
        "match at ({dx},{dy}) = {:.4}%",
        match_fraction(&fb, &reference, dx, dy) * 100.0
    );

    // Dump a diff image: matching pixels in our colour, mismatches in magenta.
    let mut diff = Vec::with_capacity((reference.width * reference.height * 3) as usize);
    for ry in 0..reference.height {
        for rx in 0..reference.width {
            let px = fb[((dy + ry) * FB_WIDTH + (dx + rx)) as usize];
            let ours = nearest_c64_index((px >> 16) as u8, (px >> 8) as u8, px as u8);
            let ri = ((ry * reference.width + rx) * 3) as usize;
            let theirs = nearest_c64_index(
                reference.rgb[ri],
                reference.rgb[ri + 1],
                reference.rgb[ri + 2],
            );
            if ours == theirs {
                diff.extend_from_slice(&[(px >> 16) as u8, (px >> 8) as u8, px as u8]);
            } else {
                diff.extend_from_slice(&[0xFF, 0x00, 0xFF]);
            }
        }
    }
    let file = std::fs::File::create("/tmp/vicii_gfxfetch_diff.png").expect("diff path");
    let mut enc = png::Encoder::new(
        std::io::BufWriter::new(file),
        reference.width,
        reference.height,
    );
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .expect("diff header")
        .write_image_data(&diff)
        .expect("diff data");
    eprintln!("wrote /tmp/vicii_gfxfetch_diff.png (mismatches in magenta)");
}

/// Like `match_fraction`, but tolerant of a reference taller/wider than our
/// framebuffer: reference pixels that fall outside our `fb` (given its
/// `fb_width`×`fb_height`) count as mismatches. Lets the NTSC search run even
/// though VICE's 247-line reference is taller than our 244-line NTSC buffer.
fn match_fraction_bounded(
    fb: &[u32],
    fb_width: u32,
    fb_height: u32,
    reference: &RefImage,
    dx: u32,
    dy: u32,
) -> f64 {
    let mut matched = 0usize;
    let total = (reference.width * reference.height) as usize;
    for ry in 0..reference.height {
        for rx in 0..reference.width {
            let (ox, oy) = (dx + rx, dy + ry);
            if ox >= fb_width || oy >= fb_height {
                continue; // out of our window → mismatch
            }
            let px = fb[(oy * fb_width + ox) as usize];
            let ours = nearest_c64_index((px >> 16) as u8, (px >> 8) as u8, px as u8);
            let ri = ((ry * reference.width + rx) * 3) as usize;
            let theirs = nearest_c64_index(
                reference.rgb[ri],
                reference.rgb[ri + 1],
                reference.rgb[ri + 2],
            );
            if ours == theirs {
                matched += 1;
            }
        }
    }
    matched as f64 / total as f64
}

/// Calibration: find the crop offset that best aligns our **NTSC 6567R8**
/// `gfxfetch` output to VICE's 384x247 NTSC reference, and report it. VICE's
/// NTSC window is the same 384px width as PAL but 247 lines tall (vs our 244),
/// so this quantifies both the crop offset and the vertical-extent gap.
#[test]
#[ignore = "DIAGNOSTIC: calibration aid: NTSC crop offset + match vs VICE 6567R8 reference"]
fn calibrate_ntsc_gfxfetch_alignment() {
    if !roms_present() || testbench_dir().is_none() {
        emu198x_test_skip::skip!("C64 ROMs or VIC-II testbench not staged");
    }
    let dir = testbench_dir().expect("checked");
    let reference = decode_reference_png(&dir.join("gfxfetch/references/gfxfetch_ntsc.prg.png"));
    eprintln!("NTSC reference {}x{}", reference.width, reference.height);

    let fb = run_testprog_on(
        "gfxfetch/gfxfetch_ntsc.prg",
        60,
        Model::C64NtscBreadbin,
        TIMING_NTSC_BREADBIN.cycles_per_frame,
    );
    let fb_height = (fb.len() as u32) / FB_WIDTH;
    eprintln!("our NTSC framebuffer {}x{}", FB_WIDTH, fb_height);

    // Dump our raw NTSC framebuffer for eyeballing vs the reference.
    {
        let mut rgb = Vec::with_capacity(fb.len() * 3);
        for &px in &fb {
            rgb.extend_from_slice(&[(px >> 16) as u8, (px >> 8) as u8, px as u8]);
        }
        let file = std::fs::File::create("/tmp/vicii_ntsc_ours.png").expect("png");
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), FB_WIDTH, fb_height);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()
            .expect("png header")
            .write_image_data(&rgb)
            .expect("png data");
        eprintln!("wrote /tmp/vicii_ntsc_ours.png");
    }

    let max_dy = fb_height.saturating_sub(reference.height) + 24;
    let mut best = (0.0f64, 0u32, 0u32);
    for dy in 0..=max_dy {
        for dx in 0..=(FB_WIDTH - reference.width) {
            let m = match_fraction_bounded(&fb, FB_WIDTH, fb_height, &reference, dx, dy);
            if m > best.0 {
                best = (m, dx, dy);
            }
        }
    }
    eprintln!(
        "best NTSC align dx={} dy={} match={:.3}%",
        best.1,
        best.2,
        best.0 * 100.0
    );
}

/// NTSC 6567R8 `gfxfetch` against VICE's 384x247 reference, at the calibrated
/// crop (dx=16 — identical to PAL — dy=28). Locks NTSC content correctness as a
/// regression floor.
///
/// Matches ~94.4% overall; on the non-wrapped rows that is ~99.3%, on par with
/// the PAL floor (99.33%). The residual to 100% is **not** a rendering error:
/// VICE's NTSC visible window wraps the frame boundary, so its last ~12
/// reference rows are top-of-frame content that we render at the top of the
/// full frame instead of the bottom of a cropped window. We render every raster
/// line (like PAL) and leave cropping to the consumer.
#[test]
#[ignore = "FIXTURE: requires ~/.emu198x/roms/commodore-c64 + ~/.emu198x/test-suites/c64-vicii"]
fn ntsc_gfxfetch_matches_vice_reference() {
    if !roms_present() || testbench_dir().is_none() {
        emu198x_test_skip::skip!("C64 ROMs or VIC-II testbench not staged");
    }
    let dir = testbench_dir().expect("checked");
    let reference = decode_reference_png(&dir.join("gfxfetch/references/gfxfetch_ntsc.prg.png"));
    let fb = run_testprog_on(
        "gfxfetch/gfxfetch_ntsc.prg",
        60,
        Model::C64NtscBreadbin,
        TIMING_NTSC_BREADBIN.cycles_per_frame,
    );
    let fb_height = (fb.len() as u32) / FB_WIDTH;
    let m = match_fraction_bounded(&fb, FB_WIDTH, fb_height, &reference, 16, 28);
    assert!(
        m >= 0.94,
        "NTSC gfxfetch regressed vs VICE 6567R8: {:.3}% < 94%",
        m * 100.0
    );
}

/// `gfxfetch` — the in-line graphics-fetch timing test — rendered against
/// VICE's PAL 6569 reference, compared by C64 colour index (VICE's PNG uses a
/// different palette, so raw RGB won't match).
///
/// The engine matches every classified pixel. The last 0.7% (a full-width
/// raster stripe and the VSP test row) closed when the CPU-visible raster
/// edge and the colour stage moved to VICE's phase (stage 3a of the C64
/// accuracy closure campaign).
#[test]
#[ignore = "FIXTURE: requires ~/.emu198x/roms/commodore-c64 + ~/.emu198x/test-suites/c64-vicii"]
fn gfxfetch_matches_vice_reference() {
    if !roms_present() || testbench_dir().is_none() {
        emu198x_test_skip::skip!("C64 ROMs or VIC-II testbench not staged");
    }
    let dir = testbench_dir().expect("checked");
    let reference = decode_reference_png(&dir.join("gfxfetch/references/gfxfetch.prg.png"));
    let fb = run_testprog("gfxfetch/gfxfetch.prg", 60);
    let comparison = compare_indexed(&fb, &reference, VICE_CROP_X, VICE_CROP_Y);
    let mismatches = indexed_mismatches(&comparison, &reference);
    assert!(
        mismatches.is_empty(),
        "gfxfetch must match VICE 6569 exactly: {} disagreements, first {:?}",
        mismatches.len(),
        &mismatches[..mismatches.len().min(24)]
    );
}

/// Diagnostic: dump one program's framebuffer to `/tmp/vicii_dump.png`. The
/// program path (relative to the testbench dir) comes from `VICII_DUMP_PRG`.
#[test]
#[ignore = "DIAGNOSTIC: diagnostic: dumps framebuffer for the VICII_DUMP_PRG program"]
fn dump_prg_framebuffer() {
    if !roms_present() || testbench_dir().is_none() {
        emu198x_test_skip::skip!("C64 ROMs or VIC-II testbench not staged");
    }
    let Ok(rel) = std::env::var("VICII_DUMP_PRG") else {
        eprintln!("set VICII_DUMP_PRG=<category/name.prg>");
        return;
    };
    let fb = run_testprog(&rel, 60);
    write_framebuffer_png("/tmp/vicii_dump.png", &fb);
    eprintln!("wrote /tmp/vicii_dump.png for {rel}");
}

/// `sequencer-bug`'s CPU runs at VICE's phase through its stable-raster
/// handler, the sprite-DMA stall and both `$D011` stores. VICE x64sc 3.10's
/// monitor (`trace exec` / `trace store`, 2026-10-06) reports an opcode one
/// cycle before the engine cycle that fetches it, and a store at the engine
/// cycle that writes it.
#[test]
#[ignore = "FIXTURE: sequencer-bug CPU phases require C64 ROMs + VIC-II testbench"]
fn sequencer_bug_cpu_phases_match_vice() {
    if !roms_present() || testbench_dir().is_none() {
        emu198x_test_skip::skip!("C64 ROMs or VIC-II testbench not staged");
    }
    // (pc, VICE monitor line, VICE monitor cycle)
    const VICE_EXEC: &[(u16, u16, u8)] = &[
        (0x0941, 48, 11),
        (0x096D, 49, 9),
        (0x0994, 50, 1),
        (0x09B7, 50, 54),
        (0x09BA, 51, 14),
        (0x09CE, 51, 50),
    ];
    // (value, VICE monitor line, VICE monitor cycle)
    const VICE_D011: &[(u8, u16, u8)] = &[(0x3B, 51, 54), (0x3C, 53, 55)];

    let mut session = prepare_testprog_on(
        "sequencer-bug/bug.prg",
        Model::C64PalBreadbin,
        TIMING_PAL_BREADBIN.cycles_per_frame,
    );
    session.run_frames(60).expect("steady raster loop");

    let mut execs: Vec<(u16, u16, u8)> = Vec::new();
    let mut stores: Vec<(u8, u16, u8)> = Vec::new();
    for _ in 0..TIMING_PAL_BREADBIN.cycles_per_frame {
        let machine = session.machine_mut().machine_mut();
        let cpu = machine.cpu();
        let (line, cycle) = (machine.raster_line(), machine.cycle_in_line());
        let (addr, value, rw, sync, total) =
            (cpu.addr, cpu.data, cpu.rw, cpu.sync, cpu.total_cycles);
        machine.tick();
        let advanced = machine.cpu().total_cycles != total;
        if sync
            && VICE_EXEC.iter().any(|&(pc, _, _)| pc == addr)
            && !execs.iter().any(|&(pc, _, _)| pc == addr)
        {
            // VICE reports the cycle before the fetch.
            execs.push((addr, line, cycle - 1));
        }
        if !rw && addr == 0xD011 && advanced && matches!(value, 0x3B | 0x3C) {
            stores.push((value, line, cycle));
        }
        if execs.len() == VICE_EXEC.len() && stores.len() == VICE_D011.len() {
            break;
        }
    }
    assert_eq!(execs, VICE_EXEC, "opcode fetches should match VICE");
    assert_eq!(stores, VICE_D011, "$D011 stores should match VICE");
}

/// One CPU bus write observed during a settled frame: the raster line and
/// engine cycle of the VIC-II tick it follows, and the byte written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CpuStore {
    line: u16,
    cycle: u8,
    value: u8,
}

/// Every CPU bus write to `addr` during the frame after `settle` frames of
/// `rel`. RMW instructions drive the unmodified byte and then the modified
/// byte on consecutive cycles, so both appear.
///
/// The engine cycle is the one VICE's monitor reports for the same store
/// (`trace store <addr>`): `colorfetchbug`'s readme puts its `$D011` store
/// in cycle 15 counted from zero, and VICE x64sc reports it at cycle 16.
fn cpu_stores_to(rel: &str, model: Model, addr: u16, settle: u32) -> Vec<CpuStore> {
    let cycles_per_frame = match model {
        Model::C64PalBreadbin | Model::C64cPal => TIMING_PAL_BREADBIN.cycles_per_frame,
        Model::C64NtscBreadbin | Model::C64cNtsc => TIMING_NTSC_BREADBIN.cycles_per_frame,
    };
    let mut session = prepare_testprog_on(rel, model, cycles_per_frame);
    session.run_frames(settle).expect("steady raster loop");

    let mut stores = Vec::new();
    for _ in 0..cycles_per_frame {
        let machine = session.machine_mut().machine_mut();
        let cpu = machine.cpu();
        let (line, cycle) = (machine.raster_line(), machine.cycle_in_line());
        let (bus_addr, value, rw, total_cycles) = (cpu.addr, cpu.data, cpu.rw, cpu.total_cycles);
        machine.tick();
        if !rw && bus_addr == addr && machine.cpu().total_cycles != total_cycles {
            stores.push(CpuStore { line, cycle, value });
        }
    }
    stores
}

/// Diagnostic: report every CPU bus write to `VICII_STORE_ADDR` (hex,
/// default `D020`) during one settled frame of `VICII_STORE_PRG` (default
/// `colorfetchbug/main.prg`), for comparison with a VICE store trace.
#[test]
#[ignore = "DIAGNOSTIC: diagnostic: reports CPU store phases for one register"]
fn cpu_store_cycle_boundary() {
    if !roms_present() || testbench_dir().is_none() {
        emu198x_test_skip::skip!("C64 ROMs or VIC-II testbench not staged");
    }
    let rel =
        std::env::var("VICII_STORE_PRG").unwrap_or_else(|_| "colorfetchbug/main.prg".to_owned());
    let addr = std::env::var("VICII_STORE_ADDR")
        .ok()
        .map(|hex| u16::from_str_radix(&hex, 16).expect("VICII_STORE_ADDR is hex"))
        .unwrap_or(0xD020);
    let stores = cpu_stores_to(&rel, Model::C64PalBreadbin, addr, 60);
    eprintln!("${addr:04X} stores (line, engine cycle, value):");
    for store in &stores {
        eprintln!("{store:?}");
    }
    assert!(
        !stores.is_empty(),
        "settled frame should store to ${addr:04X}"
    );
}

/// A PAL stabiliser has two steady phases on 65-cycle NTSC lines (#1629).
/// Native VICE reproduces both: comparing opposite 8562 phases gives exactly
/// the reported 521 pixels, without changing its CPU or VIC-II. Match the
/// complete trace and image for the observed phase, and require both phases.
#[test]
#[ignore = "FIXTURE: NTSC greydot phases require C64 ROMs + VIC-II testbench"]
fn ntsc_greydot_matches_both_native_launch_phases() {
    if !roms_present() || testbench_dir().is_none() {
        emu198x_test_skip::skip!("C64 ROMs or VIC-II testbench not staged");
    }
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../test-data/commodore/c64/ntsc-greydot");
    let traces: Vec<Vec<CpuStore>> = [15, 16]
        .iter()
        .map(|cycle| {
            let bytes = std::fs::read(fixtures.join(format!("cycle{cycle}-stores.bin")))
                .expect("native store trace");
            assert_eq!(bytes.len(), 408 * 4);
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|row| CpuStore {
                    line: u16::from_le_bytes([row[0], row[1]]),
                    cycle: row[2],
                    value: row[3],
                })
                .collect()
        })
        .collect();
    for (model, chip, opposite_phase_pixels) in [
        (Model::C64NtscBreadbin, "6567r8", 49),
        (Model::C64cNtsc, "8562", 521),
    ] {
        let references: Vec<_> = [15, 16]
            .iter()
            .map(|cycle| {
                let reference =
                    decode_reference_png(&fixtures.join(format!("{chip}-cycle{cycle}.png")));
                assert_eq!((reference.width, reference.height), (384, 247));
                reference
            })
            .collect();
        let mut phases_seen = [false; 2];
        for boot_frames in 150..156 {
            let mut session = prepare_testprog_on_after_boot(
                "greydot/greydot.prg",
                model,
                TIMING_NTSC_BREADBIN.cycles_per_frame,
                boot_frames,
            );
            session.run_frames(60).expect("settled greydot");
            let mut stores = Vec::new();
            for _ in 0..TIMING_NTSC_BREADBIN.cycles_per_frame {
                let machine = session.machine_mut().machine_mut();
                let cpu = machine.cpu();
                let (addr, value, rw, total) = (cpu.addr, cpu.data, cpu.rw, cpu.total_cycles);
                let (line, cycle) = (machine.raster_line(), machine.cycle_in_line());
                machine.tick();
                if !rw && addr == 0xD021 && machine.cpu().total_cycles != total {
                    stores.push(CpuStore { line, cycle, value });
                }
            }
            assert_eq!(stores.len(), 408, "{model:?}, boot {boot_frames}");
            let phase = match stores[0] {
                CpuStore {
                    line: 110,
                    cycle: 15,
                    value: 0,
                } => 0,
                CpuStore {
                    line: 110,
                    cycle: 16,
                    value: 0,
                } => 1,
                other => panic!("unrecognised native phase: {other:?}"),
            };
            phases_seen[phase] = true;
            assert_eq!(stores, traces[phase], "{model:?}, boot {boot_frames}");
            let fb = session.machine().machine().framebuffer();
            assert_eq!(fb.len(), FB_WIDTH as usize * 263);
            // VICE's NTSC screenshot starts at raster 28 and wraps to 0.
            let window: Vec<u32> = fb
                .as_chunks::<{ FB_WIDTH as usize }>()
                .0
                .iter()
                .cycle()
                .skip(28)
                .take(247)
                .flatten()
                .copied()
                .collect();
            let matching = compare_indexed(&window, &references[phase], 16, 0);
            assert_eq!(
                matching.matched_pixels,
                384 * 247,
                "{model:?}, boot {boot_frames}, phase {phase}"
            );
            // The original false discrepancy must still be detectable.
            let opposite = compare_indexed(&window, &references[1 - phase], 16, 0);
            assert_eq!(384 * 247 - opposite.matched_pixels, opposite_phase_pixels);
        }
        assert_eq!(
            phases_seen,
            [true, true],
            "{model:?}: exercise both native phases"
        );
    }
}

/// The cycles at which test programs store to the VIC-II, as VICE x64sc 3.10
/// reports them with `trace store` (2026-10-06, `colorsplit` 2026-10-07;
/// method in Stage 3a of `decisions/c64-accuracy-closure-campaign.md`).
/// `greydot` and `colorsplit` are timed by the raster IRQ and
/// `colorfetchbug` by a CIA timer read.
/// `sequencer-bug` is not listed here: its main loop's phase depends on the
/// sprite DMA VICE performs on lines 306-35, which stage B models. Each entry is (program, register, first matching line's store
/// cycles in order).
const VICE_STORE_PHASES: &[(&str, u16, &[u8])] = &[
    // `sta $d021` ten times per dot row.
    (
        "greydot/greydot.prg",
        0xD021,
        &[17, 21, 25, 29, 33, 37, 41, 45, 49, 53],
    ),
    // `inc $d020` / `dec $d020`: the modified bytes land on 55 and 61.
    ("colorfetchbug/main.prg", 0xD020, &[55, 61]),
    ("colorfetchbug/main.prg", 0xD011, &[16]),
    // The mid-line XSCROLL write, in column 5's g-access cycle.
    ("colorsplit/colorsplit.prg", 0xD016, &[21]),
];

/// Programs timed by the raster IRQ store at VICE's cycles. The CPU sees the
/// raster-line edge and the raster IRQ on cycle 1 of the line, not on the
/// engine's relabelled cycle 0, and a CIA-timed program is unaffected.
#[test]
#[ignore = "FIXTURE: CPU store phases require C64 ROMs + VIC-II testbench"]
fn cpu_store_phases_match_vice() {
    if !roms_present() || testbench_dir().is_none() {
        emu198x_test_skip::skip!("C64 ROMs or VIC-II testbench not staged");
    }
    let mut failures = Vec::new();
    for &(rel, addr, vice) in VICE_STORE_PHASES {
        let stores = cpu_stores_to(rel, Model::C64PalBreadbin, addr, 60);
        // The modified byte of an RMW pair and every plain store: drop the
        // first of two stores on consecutive cycles.
        let effective: Vec<_> = stores
            .iter()
            .enumerate()
            .filter(|&(i, store)| {
                stores
                    .get(i + 1)
                    .is_none_or(|next| next.line != store.line || next.cycle != store.cycle + 1)
            })
            .map(|(_, store)| store)
            .collect();
        let Some(first) = effective.first() else {
            failures.push(format!("{rel} ${addr:04X}: no stores"));
            continue;
        };
        let line: Vec<u8> = effective
            .iter()
            .filter(|store| store.line == first.line)
            .map(|store| store.cycle)
            .take(vice.len())
            .collect();
        if line != vice {
            failures.push(format!(
                "{rel} ${addr:04X} line {}: engine {line:?}, VICE {vice:?}",
                first.line
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "store phases differ from VICE:\n{}",
        failures.join("\n")
    );
}

/// Rewrite-relevant testbench cases: (label, program, reference PNG). The
/// selection covers 13 PAL 6569 categories and broadens the colour-fetch-bug
/// category to all five programs. All references are 384x272.
const SURVEY: &[(&str, &str, &str)] = &[
    (
        "gfxfetch",
        "gfxfetch/gfxfetch.prg",
        "gfxfetch/references/gfxfetch.prg.png",
    ),
    (
        "dmadelay",
        "dmadelay/test1-2a-03.prg",
        "dmadelay/references/test1-2a-03.prg.png",
    ),
    (
        "colorfetchbug",
        "colorfetchbug/bitmap.prg",
        "colorfetchbug/references/bitmap.prg.png",
    ),
    (
        "colorfetchbug-main",
        "colorfetchbug/main.prg",
        "colorfetchbug/references/main.prg.png",
    ),
    (
        "colorfetchbug-main2",
        "colorfetchbug/main2.prg",
        "colorfetchbug/references/main2.prg.png",
    ),
    (
        "colorfetchbug-main3",
        "colorfetchbug/main3.prg",
        "colorfetchbug/references/main3.prg.png",
    ),
    (
        "colorfetchbug-main4",
        "colorfetchbug/main4.prg",
        "colorfetchbug/references/main4.prg.png",
    ),
    (
        "sequencer-bug",
        "sequencer-bug/bug.prg",
        "sequencer-bug/references/bug.prg.png",
    ),
    (
        "greydot",
        "greydot/greydot.prg",
        "greydot/references/greydot.prg.png",
    ),
    (
        "spritecrunch",
        "spritecrunch/spritecrunch-3b-00.prg",
        "spritecrunch/references/spritecrunch-3b-00.prg.png",
    ),
    (
        "spritedma",
        "spritedma/d017-54.prg",
        "spritedma/references/d017-54.prg.png",
    ),
    (
        "spritefetchbug",
        "spritefetchbug/test-136-2a.prg",
        "spritefetchbug/references/test-136-2a.prg.png",
    ),
    (
        "sb_sprite_fetch",
        "sb_sprite_fetch/sbsprf24-163.prg",
        "sb_sprite_fetch/references/sbsprf24-163.prg.png",
    ),
    (
        "vicii_timing",
        "vicii_timing/vicii_reg_timing-a5.prg",
        "vicii_timing/references/vicii_reg_timing-a5.prg.png",
    ),
    (
        "videomode",
        "videomode/rmwtest.prg",
        "videomode/references/rmwtest.prg.png",
    ),
    (
        "border",
        "border/border-250.prg",
        "border/references/border-250.prg.png",
    ),
    (
        "screenpos",
        "screenpos/screenpos.prg",
        "screenpos/references/screenpos.prg.png",
    ),
];

/// Breadth survey: run each category and report its match % against VICE
/// (worst first). Reveals whether `gfxfetch`'s residual is isolated or a
/// systematic sub-cycle offset. Not a pass/fail — a measurement dashboard.
#[test]
#[ignore = "DIAGNOSTIC: survey aid: measures match % across VICII testbench categories"]
fn survey_testbench_categories() {
    let result_path = std::env::var("EMU198X_C64_VICII_SURVEY_RESULT")
        .ok()
        .map(PathBuf::from);
    if !roms_present() || testbench_dir().is_none() {
        assert!(
            result_path.is_none(),
            "report-mode VIC-II survey requires the configured C64 ROM set and testbench"
        );
        emu198x_test_skip::skip!("C64 ROMs or VIC-II testbench not staged");
    }
    let dir = testbench_dir().expect("checked");
    let mut rows: Vec<(f64, &str)> = Vec::new();
    let mut cases = Vec::with_capacity(SURVEY.len());
    for (label, prg, refpng) in SURVEY {
        let refpath = dir.join(refpng);
        if !refpath.exists() {
            assert!(
                result_path.is_none(),
                "report-mode VIC-II survey is missing reference {refpng}"
            );
            eprintln!("{label:16} MISSING reference");
            continue;
        }
        let reference = decode_reference_png(&refpath);
        let fb = run_testprog(prg, 60);
        let comparison = compare_indexed(&fb, &reference, VICE_CROP_X, VICE_CROP_Y);
        let total_pixels = comparison.reference.len();
        let fraction = comparison.matched_pixels as f64 / total_pixels as f64;
        rows.push((fraction, label));
        cases.push(serde_json::json!({
            "id": label,
            "program": prg,
            "reference": refpng,
            "reference_width": reference.width,
            "reference_height": reference.height,
            "reference_color_type": reference.color_type,
            "reference_indexed_sha256": sha256_hex(&comparison.reference),
            "actual_indexed_sha256": sha256_hex(&comparison.actual),
            "matched_pixels": comparison.matched_pixels,
            "total_pixels": total_pixels,
        }));
    }
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    eprintln!("\n=== VICII survey vs VICE 6569 (match %, worst first) ===");
    for (m, label) in &rows {
        eprintln!("{:7.3}%  {label}", m * 100.0);
    }

    if let Some(result_path) = result_path {
        let revision = std::env::var("EMU198X_ACCURACY_GIT_REVISION")
            .expect("report-mode survey requires EMU198X_ACCURACY_GIT_REVISION");
        let dirty = match std::env::var("EMU198X_ACCURACY_GIT_DIRTY").as_deref() {
            Ok("true") => true,
            Ok("false") => false,
            _ => panic!("report-mode survey requires EMU198X_ACCURACY_GIT_DIRTY=true|false"),
        };
        let result = serde_json::json!({
            "schema": "org.198x.emu198x.c64-vicii-survey-producer.v1",
            "revision": revision,
            "dirty": dirty,
            "runtime_contract": {
                "model": "c64-pal-breadbin",
                "vic_model": "6569",
                "boot_frames": 150,
                "key_hold_frames": DEFAULT_KEY_HOLD_FRAMES,
                "inter_char_frames": DEFAULT_INTER_CHAR_FRAMES,
                "type_settle_frames": DEFAULT_TYPE_SETTLE_FRAMES,
                "settle_frames": 60,
                "program_load": "direct-prg-with-basic-vartab-update",
                "typed_command": "RUN\n",
                "framebuffer_width": FB_WIDTH,
                "framebuffer_height": FB_HEIGHT,
                "framebuffer": {
                    "width": FB_WIDTH,
                    "height": FB_HEIGHT,
                },
            },
            "comparison_contract": {
                "method": "nearest-c64-palette-index-squared-rgb-v1",
                "reference_width": 384,
                "reference_height": 272,
                "crop_x": VICE_CROP_X,
                "crop_y": VICE_CROP_Y,
                "crop": {
                    "x": VICE_CROP_X,
                    "y": VICE_CROP_Y,
                    "width": 384,
                    "height": 272,
                },
                "palette_argb": emu198x_mos_vic_ii::palette::PALETTE,
                "assertion_boundary": "digital-colour-index-output-not-analogue-colour",
            },
            "cases": cases,
        });
        let encoded = serde_json::to_vec_pretty(&result)
            .expect("VIC-II survey producer result should encode");
        std::fs::write(&result_path, encoded).expect("VIC-II survey producer result should write");
        eprintln!("wrote structured VIC-II survey result");
    }
}

/// All five PAL 6569 colour-fetch-bug programs exactly match their registered
/// indexed reference planes. Together they cover the disconnected `$FF`
/// matrix byte, the CPU-side colour nibble, line-buffer leakage and the first
/// valid access after the three-cycle BA-to-AEC handover.
#[test]
#[ignore = "FIXTURE: strict colour-fetch parity requires C64 ROMs + VIC-II testbench"]
fn colorfetchbug_cases_match_vice_references_exactly() {
    if !roms_present() || testbench_dir().is_none() {
        emu198x_test_skip::skip!("C64 ROMs or VIC-II testbench not staged");
    }
    let dir = testbench_dir().expect("checked");
    let cases: Vec<_> = SURVEY
        .iter()
        .filter(|(label, _, _)| label.starts_with("colorfetchbug"))
        .collect();
    assert_eq!(cases.len(), 5, "the strict lane must retain all five cases");
    let mut failures = Vec::new();

    for &&(label, prg, refpng) in &cases {
        let reference = decode_reference_png(&dir.join(refpng));
        let framebuffer = run_testprog(prg, 60);
        let comparison = compare_indexed(&framebuffer, &reference, VICE_CROP_X, VICE_CROP_Y);
        let total = comparison.reference.len();
        let actual_hash = sha256_hex(&comparison.actual);
        let reference_hash = sha256_hex(&comparison.reference);
        if comparison.matched_pixels != total || actual_hash != reference_hash {
            failures.push(format!(
                "{label}: {}/{} pixels, actual {actual_hash}, reference {reference_hash}",
                comparison.matched_pixels, total
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "colour-fetch exact lane disagrees:\n{}",
        failures.join("\n")
    );
}

/// Every reference pixel whose classified colour differs, as
/// `(x, y, actual, expected)` in reference coordinates.
fn indexed_mismatches(
    comparison: &IndexedComparison,
    reference: &RefImage,
) -> Vec<(u32, u32, u8, u8)> {
    comparison
        .actual
        .iter()
        .zip(&comparison.reference)
        .enumerate()
        .filter(|(_, (actual, expected))| actual != expected)
        .map(|(index, (&actual, &expected))| {
            let index = index as u32;
            (
                index % reference.width,
                index / reference.width,
                actual,
                expected,
            )
        })
        .collect()
}

/// `sequencer-bug` matches its VICE reference exactly. It used to retain 30
/// pixels: a character outline at the far-edge forced badline and two dots
/// at colour-register changes. Both came from the CPU seeing the raster edge
/// two cycles early (Stage 3a of the C64 accuracy closure campaign).
#[test]
#[ignore = "FIXTURE: strict sequencer-bug parity requires C64 ROMs + VIC-II testbench"]
fn sequencer_bug_matches_vice_reference_exactly() {
    if !roms_present() || testbench_dir().is_none() {
        emu198x_test_skip::skip!("C64 ROMs or VIC-II testbench not staged");
    }
    let dir = testbench_dir().expect("checked");
    let reference = decode_reference_png(&dir.join("sequencer-bug/references/bug.prg.png"));
    let framebuffer = run_testprog("sequencer-bug/bug.prg", 60);
    let comparison = compare_indexed(&framebuffer, &reference, VICE_CROP_X, VICE_CROP_Y);
    let mismatches = indexed_mismatches(&comparison, &reference);
    assert!(
        mismatches.is_empty(),
        "sequencer-bug: {} disagreements, first {:?}",
        mismatches.len(),
        &mismatches[..mismatches.len().min(24)]
    );
    assert_eq!(
        sha256_hex(&comparison.actual),
        sha256_hex(&comparison.reference)
    );
}

/// Fraction of a single reference row (`ry`) whose C64 colour index matches our
/// framebuffer when the reference is placed at (`dx`,`dy`).
fn row_match_fraction(fb: &[u32], reference: &RefImage, dx: u32, dy: u32, ry: u32) -> f64 {
    let mut matched = 0usize;
    for rx in 0..reference.width {
        let oi = ((dy + ry) * FB_WIDTH + (dx + rx)) as usize;
        let px = fb[oi];
        let ours = nearest_c64_index((px >> 16) as u8, (px >> 8) as u8, px as u8);
        let ri = ((ry * reference.width + rx) * 3) as usize;
        let theirs = nearest_c64_index(
            reference.rgb[ri],
            reference.rgb[ri + 1],
            reference.rgb[ri + 2],
        );
        if ours == theirs {
            matched += 1;
        }
    }
    matched as f64 / f64::from(reference.width)
}

/// `spritedma`, the sprite-render anchor, matches VICE's PAL 6569 reference
/// exactly since the border covers sprites in the colour stage (it was 99.998%
/// before). Guards against a future sprite-path change regressing it.
#[test]
#[ignore = "FIXTURE: sequencer: spritedma floor vs VICE (requires ROMs + testbench)"]
fn sprite_sequencer_spritedma_parity() {
    if !roms_present() || testbench_dir().is_none() {
        emu198x_test_skip::skip!("C64 ROMs or VIC-II testbench not staged");
    }
    let dir = testbench_dir().expect("checked");
    let reference = decode_reference_png(&dir.join("spritedma/references/d017-54.prg.png"));
    let sequencer = run_testprog("spritedma/d017-54.prg", 60);

    let m_seq = match_fraction(&sequencer, &reference, VICE_CROP_X, VICE_CROP_Y);
    eprintln!("spritedma: sequencer {:.3}% vs VICE", m_seq * 100.0);

    assert!(
        (m_seq - 1.0).abs() < f64::EPSILON,
        "spritedma must match VICE exactly: {:.3}%",
        m_seq * 100.0
    );
}

/// Colour-register pipeline programs, each run on the PAL chip its reference
/// was made for: the 6569 in the breadbin, the 8565 in the C64C.
/// `colorsplit` also rewrites `$D016` mid-line on the first line of each of
/// its 16 text-mode tests, so it checks that XSCROLL reaches the graphics
/// sequencer at its next load, not once per line.
const COLOUR_PIPELINE_CASES: &[(&str, Model, &str, &str)] = &[
    (
        "greydot 6569",
        Model::C64PalBreadbin,
        "greydot/greydot.prg",
        "greydot/references/greydot.prg.png",
    ),
    (
        "greydot 8565",
        Model::C64cPal,
        "greydot/greydot.prg",
        "greydot/references/greydot.prg-8565.png",
    ),
    (
        "colorsplit 6569",
        Model::C64PalBreadbin,
        "colorsplit/colorsplit.prg",
        "colorsplit/references/colorsplit.prg.png",
    ),
    (
        "colorsplit 8565",
        Model::C64cPal,
        "colorsplit/colorsplit.prg",
        "colorsplit/references/colorsplit.prg-8565.png",
    ),
];

/// A colour-register write reaches the screen through the colour stage, and
/// the first dot of the cell it changes is chip-specific. The 6569 keeps the
/// old colour there, because it resolves that dot one cycle early. The 8565
/// shows light grey (`$F`): the grey dot. Every program matches its chip's
/// reference exactly.
#[test]
#[ignore = "FIXTURE: colour-register pipeline parity requires C64 ROMs + VIC-II testbench"]
fn colour_register_pipeline_matches_vice_references() {
    if !roms_present() || testbench_dir().is_none() {
        emu198x_test_skip::skip!("C64 ROMs or VIC-II testbench not staged");
    }
    let dir = testbench_dir().expect("checked");
    let mut failures = Vec::new();
    for &(label, model, prg, refpng) in COLOUR_PIPELINE_CASES {
        let reference = decode_reference_png(&dir.join(refpng));
        let framebuffer = run_testprog_on(prg, 60, model, TIMING_PAL_BREADBIN.cycles_per_frame);
        let comparison = compare_indexed(&framebuffer, &reference, VICE_CROP_X, VICE_CROP_Y);
        let mismatches = indexed_mismatches(&comparison, &reference);
        if !mismatches.is_empty() {
            failures.push(format!(
                "{label}: {} disagreements; first (x, y, actual, expected): {:?}",
                mismatches.len(),
                &mismatches[..mismatches.len().min(24)]
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "colour pipeline disagrees:\n{}",
        failures.join("\n")
    );
}

/// Per-scanline oracle for the sprite-chain rebuild. For the category named in
/// `VICII_DIFF_CAT` (default `sequencer-bug`), print the match % of every
/// reference row that falls below `VICII_DIFF_THRESH` (default 98 %), tagged
/// with the engine raster line it maps to. This localises *where* a sprite (or
/// any effect) diverges — height, position, a wrapped copy — so each chain step
/// can be pinned to specific rows instead of one aggregate number.
#[test]
#[ignore = "DIAGNOSTIC: oracle: per-scanline match % vs VICE for VICII_DIFF_CAT (sprite-chain rebuild)"]
fn diff_by_row() {
    if !roms_present() || testbench_dir().is_none() {
        emu198x_test_skip::skip!("C64 ROMs or VIC-II testbench not staged");
    }
    let cat = std::env::var("VICII_DIFF_CAT").unwrap_or_else(|_| "sequencer-bug".to_string());
    let thresh: f64 = std::env::var("VICII_DIFF_THRESH")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.98);
    let Some(&(_, prg, refpng)) = SURVEY.iter().find(|(l, _, _)| *l == cat) else {
        eprintln!("unknown category {cat:?}; pick one from SURVEY");
        return;
    };
    let dir = testbench_dir().expect("checked");
    let reference = decode_reference_png(&dir.join(refpng));
    let fb = run_testprog(prg, 60);
    let comparison = compare_indexed(&fb, &reference, VICE_CROP_X, VICE_CROP_Y);
    eprintln!(
        "aggregate match: {:.3}%",
        comparison.matched_pixels as f64 / comparison.reference.len() as f64 * 100.0
    );
    let mismatch_count = comparison.reference.len() - comparison.matched_pixels;
    if mismatch_count <= 128 {
        let mismatches: Vec<_> = comparison
            .actual
            .iter()
            .zip(&comparison.reference)
            .enumerate()
            .filter_map(|(index, (&actual, &expected))| {
                (actual != expected).then_some((
                    index as u32 % reference.width,
                    index as u32 / reference.width,
                    actual,
                    expected,
                ))
            })
            .collect();
        eprintln!("indexed mismatches (x, y, actual, expected): {mismatches:?}");
    }

    eprintln!(
        "\n=== {cat}: rows below {:.0}% (ref-y → engine line {}+ref-y) ===",
        thresh * 100.0,
        VICE_CROP_Y
    );
    let mut worst = (1.0f64, 0u32);
    let mut below = 0u32;
    for ry in 0..reference.height {
        let m = row_match_fraction(&fb, &reference, VICE_CROP_X, VICE_CROP_Y, ry);
        if m < worst.0 {
            worst = (m, ry);
        }
        if m < thresh {
            below += 1;
            eprintln!(
                "  ref-y {ry:3} (line {:3}): {:6.2}%",
                ry + VICE_CROP_Y,
                m * 100.0
            );
        }
    }
    eprintln!(
        "{below} of {} rows below threshold; worst = ref-y {} ({:.2}%)",
        reference.height,
        worst.1,
        worst.0 * 100.0
    );
}

/// Measure all 17 staged sprite split programs on both PAL chip families.
/// This records residuals, not a conformance pass: two reverse-transition
/// 8565 references differ from native VICE 3.10 by 44 pixels. See issue #1630.
/// `SPRITE_SURVEY_OUTPUT` retains image identities and mismatch coordinates.
#[test]
#[ignore = "DIAGNOSTIC: measure sprite split references across chip models"]
fn survey_sprite_multicolour_models() {
    assert!(roms_present(), "C64 ROMs required");
    let dir = testbench_dir().expect("VIC-II testbench required");
    let mut paths: Vec<_> = std::fs::read_dir(dir.join("spritesplit/references"))
        .expect("references")
        .map(|p| p.expect("entry").path())
        .filter(|p| p.to_string_lossy().ends_with(".prg-8565.png"))
        .collect();
    paths.sort();
    assert_eq!(paths.len(), 17);
    let mut rows = Vec::new();
    for path in paths {
        let name = path
            .file_name()
            .expect("name")
            .to_str()
            .expect("utf8")
            .strip_suffix(".prg-8565.png")
            .expect("suffix");
        for (model, suffix) in [(Model::C64PalBreadbin, ""), (Model::C64cPal, "-8565")] {
            let reference = decode_reference_png(
                &dir.join(format!("spritesplit/references/{name}.prg{suffix}.png")),
            );
            let fb = run_testprog_on(
                &format!("spritesplit/{name}.prg"),
                60,
                model,
                TIMING_PAL_BREADBIN.cycles_per_frame,
            );
            let comparison = compare_indexed(&fb, &reference, VICE_CROP_X, VICE_CROP_Y);
            let mismatches = indexed_mismatches(&comparison, &reference);
            eprintln!("{name}{suffix}: {}", mismatches.len());
            rows.push(serde_json::json!({"name":name,"model":suffix,"mismatches":mismatches,
                "actual_sha256":sha256_hex(&comparison.actual),"reference_sha256":sha256_hex(&comparison.reference)}));
        }
    }
    if let Ok(path) = std::env::var("SPRITE_SURVEY_OUTPUT") {
        std::fs::write(path, serde_json::to_vec_pretty(&rows).expect("json")).expect("write");
    }
}

/// Match the upstream testbench's `split-tests/lightpen/makeref.c` preparation
/// step. Pre-R03 dumps duplicated the penultimate delay sample. The R04 guest
/// embeds corrected `.bin` references, not the original `.prg` payloads.
fn normalise_light_pen_hardware_dump(data: &mut [u8]) {
    assert_eq!(data.len(), 1280, "five complete measurement pages");
    if data[0x2fe] == data[0x2fd] {
        let step = data[0x2ff].wrapping_sub(data[0x2fe]);
        for page in [0, 0x100, 0x200, 0x300, 0x400] {
            data[page + 0xfe] = data[page + 0xff];
        }
        data[0x2ff] = data[0x2fe].wrapping_add(step);
    }
}

#[test]
#[ignore = "FIXTURE: light-pen normalization requires VIC-II physical dumps"]
fn light_pen_reference_normalization_matches_upstream() {
    let Some(dir) = testbench_dir() else {
        emu198x_test_skip::skip!("VIC-II testbench not staged");
    };
    let guest = std::fs::read(dir.join("split-tests/lightpen/lightpen.prg"))
        .expect("R04 measurement guest");
    for chip in ["6569", "8565", "6567", "8562r4"] {
        let raw = std::fs::read(dir.join(format!("split-tests/lightpen/dumps/dump{chip}.prg")))
            .expect("physical dump");
        assert_eq!(raw.len(), 1282);
        assert_eq!(&raw[..2], &[0, 0x40]);
        let mut corrected = raw[2..].to_vec();
        normalise_light_pen_hardware_dump(&mut corrected);
        let reference = std::fs::read(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join(format!("../../test-data/commodore/c64/lightpen/{chip}.bin")),
        )
        .expect("native capture, independently identical to compiled makeref output");
        assert_eq!(corrected, reference, "{chip}: compiled upstream conversion");
        assert!(
            guest[2..].windows(1280).any(|window| window == corrected),
            "{chip}: the R04 guest embeds the prepared hardware reference"
        );
        let prepared = corrected.clone();
        normalise_light_pen_hardware_dump(&mut corrected);
        assert_eq!(
            corrected, prepared,
            "{chip}: an R03+ reference must pass through"
        );
    }
}

/// The upstream 256-delay measurement includes the final raster line and frame
/// wrap. Compare every byte with native VICE and the physical dumps prepared
/// by the upstream pre-R03 correction. No sample is excluded.
#[test]
#[ignore = "FIXTURE: light-pen native parity requires C64 ROMs and VIC-II testbench"]
fn light_pen_measurement_matches_native_reference() {
    if !roms_present() || testbench_dir().is_none() {
        emu198x_test_skip::skip!("C64 ROMs or VIC-II testbench not staged");
    }
    let dir = testbench_dir().expect("checked");
    let mut failures = Vec::new();
    for (model, dump, timing) in [
        (Model::C64PalBreadbin, "6569", TIMING_PAL_BREADBIN),
        (Model::C64cPal, "8565", TIMING_PAL_BREADBIN),
        (Model::C64NtscBreadbin, "6567", TIMING_NTSC_BREADBIN),
        (Model::C64cNtsc, "8562r4", TIMING_NTSC_BREADBIN),
    ] {
        let mut session = prepare_testprog_on(
            "split-tests/lightpen/lightpen.prg",
            model,
            timing.cycles_per_frame,
        );
        let machine = session.machine_mut().machine_mut();
        let mut complete = false;
        for _ in 0..u64::from(timing.cycles_per_frame) * 2600 {
            let cpu = machine.cpu();
            let done = !cpu.rw && cpu.addr == 0xd7ff;
            let cycles = cpu.total_cycles;
            machine.tick();
            if done && machine.cpu().total_cycles != cycles {
                complete = true;
                break;
            }
        }
        assert!(complete, "{model:?}: measurement did not finish");
        let actual: Vec<_> = (0x4000..0x4500).map(|addr| machine.peek(addr)).collect();
        let expected =
            std::fs::read(dir.join(format!("split-tests/lightpen/dumps/dump{dump}.prg")))
                .expect("physical chip dump");
        assert_eq!(expected.len(), 1282);
        assert_eq!(&expected[..2], &[0, 0x40]);
        let mut hardware = expected[2..].to_vec();
        normalise_light_pen_hardware_dump(&mut hardware);
        let differences: Vec<_> = actual
            .iter()
            .zip(&hardware)
            .enumerate()
            .filter_map(|(i, (&a, &e))| (a != e).then_some((i, a, e)))
            .collect();
        eprintln!(
            "{model:?}: {} / 1280 bytes disagree: {:?}",
            differences.len(),
            &differences[..differences.len().min(20)]
        );
        if let Ok(out) = std::env::var("LIGHTPEN_DUMP_OUTPUT") {
            std::fs::write(PathBuf::from(out).join(format!("{dump}.bin")), &actual)
                .expect("write measurement");
        }
        let native = std::fs::read(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join(format!("../../test-data/commodore/c64/lightpen/{dump}.bin")),
        )
        .expect("native VICE measurement");
        assert_eq!(native.len(), 1280);
        assert_eq!(
            native, hardware,
            "{model:?}: native and prepared hardware references"
        );
        let mismatches = actual.iter().zip(&native).filter(|(a, e)| a != e).count();
        eprintln!("{model:?}: {mismatches} / 1280 bytes disagree with native VICE");
        if mismatches != 0 {
            failures.push(format!("{model:?}: {mismatches} native bytes"));
        }
    }
    assert!(
        failures.is_empty(),
        "light-pen measurement differs from native VICE: {}",
        failures.join(", ")
    );
}
