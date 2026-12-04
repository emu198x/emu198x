//! Amiga boot-path golden matrix.
//!
//! A table-driven regression net for Amiga boot screens. Each row is
//! a `(Model, Kickstart ROM, optional ADF, settle frame count)`
//! combination; the harness runs the machine for the settle frames,
//! captures Denise's framebuffer, crops to the matrix's historical
//! FS-UAE-sized PAL region, and byte-compares against a regression PNG
//! on disk.
//!
//! # Framing
//!
//! Our emulator renders at **768×576** — full PAL Standard overscan,
//! the same region the runtime shows users. FS-UAE's default PAL
//! output crops 8 px each side horizontally and 2 scan-lines top and
//! bottom to **752×572**. Goldens retain that dimension and the harness
//! applies the same symmetric crop to our 768×576 output before
//! comparison.
//!
//! Rows may declare small ignored rectangles for guest-generated values that
//! are known to vary with the exact observation instant. These exclusions are
//! coordinate-exact and reviewed; they are not a general pixel tolerance.
//!
//! # External artifacts
//!
//! The harness loads firmware and media from the user's private
//! emulator config dir so nothing licensed sits in the repo:
//!
//! - ROMs: `~/.emu198x/roms/commodore-amiga/<name>.rom`
//! - Disks: `~/.emu198x/media/commodore-amiga/<name>.adf`
//!
//! By default, a missing ROM or ADF prints a skip marker so CI without private
//! artifacts remains green. Accuracy-closure runs set
//! `EMU198X_REQUIRE_GOLDEN_ASSETS=1`; in that mode every missing artifact is a
//! test failure rather than a skip.
//!
//! # Capturing / updating goldens
//!
//! The current committed PNGs are Emu198x-produced regression baselines,
//! not independent FS-UAE accuracy references. See
//! `knowledge/processes/golden-image-capture.md` for the provenance rule.
//! `EMU198X_UPDATE_GOLDENS=1` is available only for a reviewed baseline
//! change: establish the cause, compare the changed region with independent
//! evidence, and inspect the complete image before retaining it.
//!
//! On mismatch the harness writes two debug PNGs next to the
//! golden:
//!
//! - `<name>.actual.png` — the frame the emulator produced (cropped)
//! - `<name>.diff.png`   — a pixel mask highlighting differences
//!
//! Both are gitignored so they don't pollute the tree.
//!
//! # Scope
//!
//! OCS — A1000 bootstrap + A500 / A500+A501 with Kickstart-era boot
//! paths, with and without a Workbench ADF inserted. Plus one AGA row:
//! A1200 + Kickstart 3.1 booting Workbench 3.1 to the desktop (issue
//! #42), which locks the FMODE wide-fetch and 68020 EA-decode paths.
//! The full-ECS PAL A500+ row checks the Kickstart 2.04 insert-disk screen.

use std::io::BufReader;
use std::path::{Path, PathBuf};

use emu198x_peripheral_commodore_amiga_floppy::Adf;
use emu198x_shell::{
    HeadlessScript, HeadlessSession, MediaKind, ScriptMediaKind, ScriptStep, read_media_asset,
};
use runtime_commodore_amiga::{
    A500_PAL_FRAME_TICKS, AmigaA1200NtscRuntime, AmigaA1200PalRuntime, AmigaLiveAccess,
    AmigaSessionQueryProvider, DISPLAY_HEIGHT, DISPLAY_WIDTH, Model,
};
use sha2::{Digest, Sha256};

/// One row in the golden matrix.
struct GoldenRow {
    /// Short kebab-case name. Also the PNG filename stem.
    name: &'static str,
    /// Amiga model (carries RAM layout + profile metadata).
    model: Model,
    /// Kickstart ROM filename under `~/.emu198x/roms/commodore-amiga/`.
    kickstart: &'static str,
    /// Boot flow to execute before capturing the frame.
    boot: BootFlow,
    /// Guest-generated volatile regions excluded from the pixel comparison.
    ignored_regions: &'static [FrameRegion],
}

/// One reviewed rectangle in the cropped FS-UAE coordinate space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FrameRegion {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

const WB13_FREE_MEMORY_READOUT: &[FrameRegion] = &[FrameRegion {
    x: 270,
    y: 36,
    width: 50,
    height: 18,
}];

const WB12_FREE_MEMORY_READOUT: &[FrameRegion] = &[FrameRegion {
    x: 319,
    y: 36,
    width: 60,
    height: 18,
}];

#[derive(Clone, Copy)]
enum DiskAsset {
    HomeMedia(&'static str),
    A1000KickstartZip,
}

#[derive(Clone, Copy)]
enum BootFlow {
    Direct {
        /// Optional disk image to insert before ticking.
        disk: Option<DiskAsset>,
        /// PAL frames to tick before capture.
        settle_frames: u64,
    },
    A1000KickstartSwap {
        /// Kickstart disk image loaded into DF0 first.
        kickstart_disk: DiskAsset,
        /// Workbench disk swapped into DF0 after WOM lock.
        workbench_disk: DiskAsset,
        /// PAL frames to run after the Workbench disk swap.
        post_swap_frames: u64,
    },
}

/// FS-UAE's default PAL crop — 8 px each side horizontally, 2
/// scan-lines top and bottom of our 768×576 PAL Standard frame.
const FSUAE_W: u32 = 752;
const FSUAE_H: u32 = 572;

const KS204_SHA256: &str = "d0b70e8a1772614b897f92c33cb299bed3fc8e3de488fc12f67f97fc2486eb79";

/// Historical settle-frame count retained by the current regression
/// baselines. The Kickstart 1.2 / 1.3 insert-disk rows capture frame 250.
const KS13_SETTLE_FRAMES: u64 = 250;

const MATRIX: &[GoldenRow] = &[
    GoldenRow {
        name: "a500-ks13-no-disk",
        model: Model::A500OcsPal,
        kickstart: "kick13.rom",
        boot: BootFlow::Direct {
            disk: None,
            settle_frames: KS13_SETTLE_FRAMES,
        },
        ignored_regions: &[],
    },
    GoldenRow {
        name: "a500-ks13-a501-no-disk",
        model: Model::A500OcsPalA501,
        kickstart: "kick13.rom",
        boot: BootFlow::Direct {
            disk: None,
            settle_frames: KS13_SETTLE_FRAMES,
        },
        ignored_regions: &[],
    },
    GoldenRow {
        name: "a500-ks13-wb13",
        model: Model::A500OcsPalA501,
        kickstart: "kick13.rom",
        boot: BootFlow::Direct {
            disk: Some(DiskAsset::HomeMedia("workbench-1.3.adf")),
            // The corrected 112-CCK normal MFM stream reaches this reviewed
            // desktop after frame 3000. Frame 3500 retains a measured margin
            // and remains pixel-exact with the existing regression baseline.
            settle_frames: 3500,
        },
        // Workbench updates this allocator-derived number around the capture
        // boundary. The current and previous frames differ only in these
        // digits; the rest of the 752×572 desktop remains exact.
        ignored_regions: WB13_FREE_MEMORY_READOUT,
    },
    GoldenRow {
        name: "a1000-ks12-no-disk",
        model: Model::A1000OcsPal,
        kickstart: "a1000-bootstrap.rom",
        boot: BootFlow::Direct {
            disk: None,
            settle_frames: KS13_SETTLE_FRAMES,
        },
        ignored_regions: &[],
    },
    GoldenRow {
        name: "a1000-ks12-wb12",
        model: Model::A1000OcsPal,
        kickstart: "a1000-bootstrap.rom",
        boot: BootFlow::A1000KickstartSwap {
            kickstart_disk: DiskAsset::A1000KickstartZip,
            workbench_disk: DiskAsset::HomeMedia("workbench-1.2.adf"),
            post_swap_frames: 3000,
        },
        // As on Workbench 1.3, the allocator-derived free-memory digits may
        // move in 16-byte allocator quanta when the desktop is observed at a
        // nearby instruction boundary. The surrounding title bar remains
        // exact.
        ignored_regions: WB12_FREE_MEMORY_READOUT,
    },
    // AGA: A1200 + Kickstart 3.1 booting Workbench 3.1 to the desktop.
    // Locks the FMODE bitplane wide-fetch and 68020 full-format EA decode
    // paths against regression (issue #42). The bootable disk is "Disk 2
    // (Workbench)" of the WB 3.1 six-disk set.
    GoldenRow {
        name: "a1200-ks31-wb31",
        model: Model::A1200AgaPal,
        kickstart: "kick31a1200.rom",
        boot: BootFlow::Direct {
            disk: Some(DiskAsset::HomeMedia(
                "wb31/Workbench v3.1 rev 40.42 (1996)(ESCOM)(M10)(Disk 2 of 6)(Workbench).adf",
            )),
            settle_frames: 1800,
        },
        ignored_regions: &[],
    },
    GoldenRow {
        name: "a500-plus-pal-ks204-no-disk",
        model: Model::A500PlusEcsPal,
        kickstart: "kick204.rom",
        boot: BootFlow::Direct {
            disk: None,
            settle_frames: 500,
        },
        ignored_regions: &[],
    },
];

fn roms_dir() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("EMU198X_AMIGA_ROM_DIR") {
        return Some(PathBuf::from(path));
    }
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".emu198x/roms/commodore-amiga"))
}

fn media_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".emu198x/media/commodore-amiga"))
}

fn a1000_kickstart_disk_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("EMU198X_AMIGA_A1000_KICKSTART_DISK") {
        let path = PathBuf::from(path);
        if path.exists() {
            return Some(path);
        }
    }

    // Current private media workspace, alongside the Workbench disks.
    if let Some(media) = media_dir() {
        let path = media.join("kickstart-1.2.adf");
        if path.exists() {
            return Some(path);
        }
    }

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crate dir should have repo-root parents");
    let sibling_archive = repo_root
        .parent()
        .expect("repo root should have a parent")
        .join("Emu198x-docs-archive-2026-04-19/Reference/amiga/Kickstart-Disks/Kickstart-Disk v1.2 r33.180 (1986)(Commodore)(A1000).zip");
    if sibling_archive.exists() {
        return Some(sibling_archive);
    }

    None
}

fn goldens_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/goldens")
}

/// `true` when the harness should rewrite the golden PNG instead of
/// asserting on a mismatch. Gated on the `EMU198X_UPDATE_GOLDENS`
/// env var so day-to-day runs are strict.
fn update_mode() -> bool {
    std::env::var_os("EMU198X_UPDATE_GOLDENS").is_some_and(|v| !v.is_empty())
}

/// `true` when an explicitly invoked accuracy run requires every matrix asset.
fn require_all_assets() -> bool {
    std::env::var_os("EMU198X_REQUIRE_GOLDEN_ASSETS").is_some_and(|v| !v.is_empty())
}

fn report_missing_artifact(row: &str, message: &str) {
    if require_all_assets() {
        panic!("{row}: {message}");
    }
    emu198x_test_skip::record(&format!("{row}: {message}"));
}

/// Read a single file, returning `None` with a skip message if
/// absent. Used for both ROMs and ADFs.
fn load_optional_artifact(path: &Path, kind: &str, row: &str) -> Option<Vec<u8>> {
    if !path.exists() {
        report_missing_artifact(row, &format!("{kind} missing at {}", path.display()));
        return None;
    }
    Some(std::fs::read(path).unwrap_or_else(|e| panic!("read {kind} at {}: {e}", path.display())))
}

fn disk_asset_path(spec: DiskAsset, row: &str) -> Option<PathBuf> {
    match spec {
        DiskAsset::HomeMedia(name) => {
            let Some(media) = media_dir() else {
                report_missing_artifact(row, "$HOME not set");
                return None;
            };
            Some(media.join(name))
        }
        DiskAsset::A1000KickstartZip => {
            let Some(path) = a1000_kickstart_disk_path() else {
                report_missing_artifact(
                    row,
                    "A1000 Kickstart disk missing; place kickstart-1.2.adf in the private media directory or set EMU198X_AMIGA_A1000_KICKSTART_DISK",
                );
                return None;
            };
            Some(path)
        }
    }
}

fn load_optional_disk_asset(spec: DiskAsset, row: &str) -> Option<Vec<u8>> {
    let path = disk_asset_path(spec, row)?;
    if !path.exists() {
        report_missing_artifact(row, &format!("disk image missing at {}", path.display()));
        return None;
    }
    Some(
        read_media_asset(&path, MediaKind::Disk)
            .unwrap_or_else(|e| panic!("{row}: load disk {}: {e}", path.display()))
            .bytes,
    )
}

/// Tick the runtime for `frames` PAL frames. Uses the machine's
/// `tick()` directly rather than `run_until` so we bypass the
/// frame-sink plumbing — the test only cares about the final
/// framebuffer, not per-frame emission.
fn tick_frames(rt: &mut impl runtime_commodore_amiga::AmigaLiveAccess, frames: u64) {
    for _ in 0..(frames * A500_PAL_FRAME_TICKS) {
        rt.tick();
    }
}

/// Capture the Denise framebuffer, crop to the matrix's historical
/// FS-UAE-sized PAL region, and return the cropped bytes as RGB.
///
/// The crop is a centered `(DISPLAY_WIDTH - FSUAE_W) / 2`-pixel
/// horizontal trim and `(DISPLAY_HEIGHT - FSUAE_H) / 2`-scanline
/// vertical trim, discarding the outer PAL overscan border that
/// FS-UAE doesn't show.
fn capture_fsuae_rgb(rt: &impl runtime_commodore_amiga::AmigaLiveAccess) -> Vec<u8> {
    crop_fsuae_rgb(rt.framebuffer())
}

/// Compare the historical hires reference view of the fixed PAL window.
/// Lisa's native buffer retains twice the horizontal samples; this legacy
/// golden selects its even samples without searching for an alignment.
/// Native 35 ns output is covered separately by the DMA sprite probes.
fn crop_fsuae_rgb(fb: &[u32]) -> Vec<u8> {
    let width = fb.len() as u32 / DISPLAY_HEIGHT;
    assert!(width == DISPLAY_WIDTH || width == DISPLAY_WIDTH * 2);
    let horizontal_step = width / DISPLAY_WIDTH;
    let x_off = (DISPLAY_WIDTH - FSUAE_W) / 2;
    let y_off = (DISPLAY_HEIGHT - FSUAE_H) / 2;
    let mut rgb = Vec::with_capacity((FSUAE_W * FSUAE_H * 3) as usize);
    for y in 0..FSUAE_H {
        let src_row = y_off + y;
        let row_start = (src_row * width + x_off * horizontal_step) as usize;
        for x in 0..FSUAE_W as usize {
            let pixel = fb[row_start + x * horizontal_step as usize];
            rgb.push(((pixel >> 16) & 0xFF) as u8); // R
            rgb.push(((pixel >> 8) & 0xFF) as u8); // G
            rgb.push((pixel & 0xFF) as u8); // B
        }
    }
    rgb
}

/// Encode RGB bytes (no alpha) in the regression baseline's pixel format.
fn encode_rgb_png(rgb: &[u8], w: u32, h: u32) -> Vec<u8> {
    assert_eq!(rgb.len(), (w * h * 3) as usize);
    let mut png_bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png_bytes, w, h);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("png write header");
        writer.write_image_data(rgb).expect("png write data");
    }
    png_bytes
}

/// Write a pixel-level diff mask highlighting differences between
/// `actual` and `expected` RGB frames. Matches: black. Mismatches:
/// red. Kept small and cheap — it's a debug artefact, not a user-
/// facing diff tool.
fn write_diff_mask(path: &Path, actual_rgb: &[u8], expected_rgb: &[u8], w: u32, h: u32) {
    assert_eq!(actual_rgb.len(), expected_rgb.len());
    let mut mask = Vec::with_capacity(actual_rgb.len());
    for (a, e) in actual_rgb
        .as_chunks::<3>()
        .0
        .iter()
        .zip(expected_rgb.as_chunks::<3>().0.iter())
    {
        if a == e {
            mask.extend_from_slice(&[0, 0, 0]);
        } else {
            mask.extend_from_slice(&[0xFF, 0, 0]);
        }
    }
    let file = std::fs::File::create(path).expect("create diff mask");
    let mut encoder = png::Encoder::new(file, w, h);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("diff mask header");
    writer.write_image_data(&mask).expect("diff mask data");
}

/// Decode a PNG file into raw RGB pixel bytes, normalising whatever
/// colour format the file happens to be in (RGBA → drop alpha,
/// palette → expand). Panics on I/O or decode failure — both are
/// unrecoverable from a test.
fn decode_png_rgb(path: &Path) -> (Vec<u8>, u32, u32) {
    // png 0.18 requires the underlying reader to implement BufRead, and
    // `output_buffer_size()` now returns Option<usize> (None if the
    // computed size overflows usize).
    let file = std::fs::File::open(path).expect("open golden");
    let decoder = png::Decoder::new(BufReader::new(file));
    let mut reader = decoder.read_info().expect("png read info");
    let mut buf = vec![
        0;
        reader
            .output_buffer_size()
            .expect("png buffer size fits in usize")
    ];
    let info = reader.next_frame(&mut buf).expect("png next frame");
    buf.truncate(info.buffer_size());
    let rgb = match info.color_type {
        png::ColorType::Rgb => buf,
        png::ColorType::Rgba => buf
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|c| [c[0], c[1], c[2]])
            .collect(),
        other => panic!(
            "unsupported golden colour type {:?} at {}",
            other,
            path.display()
        ),
    };
    (rgb, info.width, info.height)
}

/// Count pixel differences outside explicitly ignored guest-volatile regions.
fn count_unignored_differences(
    actual_rgb: &[u8],
    expected_rgb: &[u8],
    width: u32,
    height: u32,
    ignored_regions: &[FrameRegion],
) -> usize {
    assert_eq!(actual_rgb.len(), expected_rgb.len());
    assert_eq!(actual_rgb.len(), (width * height * 3) as usize);
    for region in ignored_regions {
        assert!(region.width > 0 && region.height > 0);
        assert!(region.x.saturating_add(region.width) <= width);
        assert!(region.y.saturating_add(region.height) <= height);
    }

    actual_rgb
        .as_chunks::<3>()
        .0
        .iter()
        .zip(expected_rgb.as_chunks::<3>().0.iter())
        .enumerate()
        .filter(|(index, (actual, expected))| {
            if actual == expected {
                return false;
            }
            let index = *index as u32;
            let x = index % width;
            let y = index / width;
            !ignored_regions.iter().any(|region| {
                x >= region.x
                    && x < region.x + region.width
                    && y >= region.y
                    && y < region.y + region.height
            })
        })
        .count()
}

/// Run one row end-to-end: build runtime, tick to settle, compare
/// frame against golden, or rewrite golden in update mode.
///
/// Skip (return early) cases: missing ROM, missing disk. Failure
/// cases: byte mismatch in strict mode.
fn run_row(row: &GoldenRow) {
    let Some(roms) = roms_dir() else {
        report_missing_artifact(row.name, "set EMU198X_AMIGA_ROM_DIR or HOME");
        return;
    };
    let rom_path = roms.join(row.kickstart);
    let Some(rom_bytes) = load_optional_artifact(&rom_path, "Kickstart ROM", row.name) else {
        return;
    };

    let a500_plus_ks204 = row.model == Model::A500PlusEcsPal;
    if a500_plus_ks204 {
        assert_eq!(
            Sha256::digest(&rom_bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>(),
            KS204_SHA256,
            "{}: expected Kickstart 2.04 revision 37.175",
            row.name
        );
    }

    let actual_rgb = match row.boot {
        BootFlow::Direct {
            disk,
            settle_frames,
        } if row.model.is_aga() => {
            // AGA (A1200) boots through the Lisa chip stack, so it needs
            // the AGA runtime rather than the OCS one. The boot shape is
            // otherwise identical to the OCS Direct path: optional disk,
            // tick to settle, then select the registered historical hires view.
            macro_rules! capture_aga {
                ($runtime:expr) => {{
                    let mut rt =
                        $runtime.unwrap_or_else(|e| panic!("{}: build runtime: {e:?}", row.name));
                    if let Some(spec) = disk {
                        let Some(bytes) = load_optional_disk_asset(spec, row.name) else {
                            return;
                        };
                        let adf = Adf::from_bytes(bytes)
                            .unwrap_or_else(|e| panic!("{}: decode ADF: {e}", row.name));
                        rt.machine_mut().insert_adf(adf);
                    }
                    for _ in 0..(settle_frames * A500_PAL_FRAME_TICKS) {
                        rt.machine_mut().tick();
                    }
                    crop_fsuae_rgb(rt.machine().denise().framebuffer())
                }};
            }
            if row.model.is_ntsc() {
                capture_aga!(AmigaA1200NtscRuntime::new(row.model, rom_bytes))
            } else {
                capture_aga!(AmigaA1200PalRuntime::new(row.model, rom_bytes))
            }
        }
        BootFlow::Direct {
            disk,
            settle_frames,
        } => {
            let mut rt = runtime_commodore_amiga::AmigaRuntimeKind::new(row.model, rom_bytes)
                .unwrap_or_else(|e| panic!("{}: build runtime: {e:?}", row.name));
            if let Some(spec) = disk {
                let Some(bytes) = load_optional_disk_asset(spec, row.name) else {
                    return;
                };
                let adf = Adf::from_bytes(bytes)
                    .unwrap_or_else(|e| panic!("{}: decode ADF: {e}", row.name));
                runtime_commodore_amiga::AmigaLiveAccess::insert_floppy0(&mut rt, adf, false);
            }
            tick_frames(&mut rt, settle_frames);
            if a500_plus_ks204 {
                let pc = rt.cpu_pc();
                assert!(
                    (0xf8_0000..=0xff_ffff).contains(&pc),
                    "{}: expected the CPU to be executing Kickstart at the insert-disk screen, PC=${pc:06X}",
                    row.name
                );
            }
            capture_fsuae_rgb(&rt)
        }
        BootFlow::A1000KickstartSwap {
            kickstart_disk,
            workbench_disk,
            post_swap_frames,
        } => {
            let Some(kickstart_path) = disk_asset_path(kickstart_disk, row.name) else {
                return;
            };
            let Some(workbench_path) = disk_asset_path(workbench_disk, row.name) else {
                return;
            };
            let runtime = runtime_commodore_amiga::AmigaRuntimeKind::new(row.model, rom_bytes)
                .unwrap_or_else(|e| panic!("{}: build runtime: {e:?}", row.name));
            let mut session = HeadlessSession::new_with_query_provider(
                runtime,
                A500_PAL_FRAME_TICKS,
                AmigaSessionQueryProvider,
            );
            let script = HeadlessScript {
                steps: vec![
                    ScriptStep::LoadMedia {
                        slot: "floppy-0".to_owned(),
                        kind: ScriptMediaKind::Disk,
                        path: kickstart_path,
                        writable: false,
                        cart_type: None,
                    },
                    ScriptStep::WaitForQueryBool {
                        path: "a1000.wom_locked".to_owned(),
                        value: true,
                        max_frames: 1800,
                    },
                    ScriptStep::WaitForQueryBool {
                        path: "disk.motor_spinning".to_owned(),
                        value: false,
                        max_frames: 600,
                    },
                    ScriptStep::LoadMedia {
                        slot: "floppy-0".to_owned(),
                        kind: ScriptMediaKind::Disk,
                        path: workbench_path,
                        writable: false,
                        cart_type: None,
                    },
                    ScriptStep::RunFrames {
                        frames: post_swap_frames
                            .try_into()
                            .expect("post-swap frame count should fit in u32"),
                    },
                ],
            };
            script
                .execute_collect(&mut session)
                .unwrap_or_else(|e| panic!("{}: execute scripted boot flow: {e}", row.name));
            capture_fsuae_rgb(session.machine())
        }
    };

    let golden_path = goldens_dir().join(format!("{}.png", row.name));
    std::fs::create_dir_all(goldens_dir()).expect("create goldens dir");

    if update_mode() {
        let png = encode_rgb_png(&actual_rgb, FSUAE_W, FSUAE_H);
        std::fs::write(&golden_path, &png)
            .unwrap_or_else(|e| panic!("write golden {}: {e}", golden_path.display()));
        eprintln!(
            "wrote golden for {} ({} bytes) at {}",
            row.name,
            png.len(),
            golden_path.display()
        );
        return;
    }

    if !golden_path.exists() {
        // First-run safety: a missing reviewed regression baseline must not
        // be invented silently.
        panic!(
            "{}: golden missing at {}. \
             See knowledge/processes/golden-image-capture.md.",
            row.name,
            golden_path.display()
        );
    }

    let (expected_rgb, gw, gh) = decode_png_rgb(&golden_path);
    if gw != FSUAE_W || gh != FSUAE_H {
        panic!(
            "{}: golden dimensions {}×{} do not match matrix geometry {}×{} at {}",
            row.name,
            gw,
            gh,
            FSUAE_W,
            FSUAE_H,
            golden_path.display()
        );
    }
    let differing = count_unignored_differences(
        &actual_rgb,
        &expected_rgb,
        FSUAE_W,
        FSUAE_H,
        row.ignored_regions,
    );
    if differing == 0 {
        return;
    }

    // Mismatch: dump actual + diff mask and panic with pointers.
    let actual_path = goldens_dir().join(format!("{}.actual.png", row.name));
    std::fs::write(&actual_path, encode_rgb_png(&actual_rgb, FSUAE_W, FSUAE_H))
        .unwrap_or_else(|e| panic!("write actual {}: {e}", actual_path.display()));

    let diff_path = goldens_dir().join(format!("{}.diff.png", row.name));
    write_diff_mask(&diff_path, &actual_rgb, &expected_rgb, FSUAE_W, FSUAE_H);

    let total_px = (FSUAE_W * FSUAE_H) as usize;
    panic!(
        "{}: framebuffer doesn't match golden ({}/{} px differ, {:.1}%).\n  \
         golden:  {}\n  actual:  {}\n  diff:    {}",
        row.name,
        differing,
        total_px,
        100.0 * differing as f64 / total_px as f64,
        golden_path.display(),
        actual_path.display(),
        diff_path.display()
    );
}

#[test]
fn ignored_frame_regions_exclude_only_their_own_pixels() {
    const WIDTH: u32 = 4;
    const HEIGHT: u32 = 3;

    let expected = vec![0; (WIDTH * HEIGHT * 3) as usize];
    let mut actual = expected.clone();
    let ignored = FrameRegion {
        x: 1,
        y: 1,
        width: 2,
        height: 1,
    };

    for (x, value) in [(1_u32, 0x11_u8), (2, 0x22)] {
        let offset = ((WIDTH + x) * 3) as usize;
        actual[offset] = value;
    }
    assert_eq!(
        count_unignored_differences(&actual, &expected, WIDTH, HEIGHT, &[ignored]),
        0
    );

    actual[0] = 0x33;
    assert_eq!(
        count_unignored_differences(&actual, &expected, WIDTH, HEIGHT, &[ignored]),
        1
    );
}

#[test]
fn workbench_masks_cover_only_the_allocator_readouts() {
    assert_eq!(
        MATRIX
            .iter()
            .filter(|row| !row.ignored_regions.is_empty())
            .map(|row| row.name)
            .collect::<Vec<_>>(),
        ["a500-ks13-wb13", "a1000-ks12-wb12"]
    );
    assert_eq!(
        WB13_FREE_MEMORY_READOUT,
        [FrameRegion {
            x: 270,
            y: 36,
            width: 50,
            height: 18,
        }]
    );
    assert_eq!(
        WB12_FREE_MEMORY_READOUT,
        [FrameRegion {
            x: 319,
            y: 36,
            width: 60,
            height: 18,
        }]
    );
}

#[test]
fn a500_ks13_no_disk() {
    run_row(&MATRIX[0]);
}

#[test]
fn a500_ks13_a501_no_disk() {
    run_row(&MATRIX[1]);
}

#[test]
fn a500_ks13_wb13() {
    run_row(&MATRIX[2]);
}

#[test]
fn a1000_ks12_no_disk() {
    run_row(&MATRIX[3]);
}

#[test]
fn a1000_ks12_wb12() {
    run_row(&MATRIX[4]);
}

#[test]
fn a1200_ks31_wb31() {
    run_row(&MATRIX[5]);
}

#[test]
fn a500_plus_pal_ks204_no_disk() {
    run_row(&MATRIX[6]);
}
