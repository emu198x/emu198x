//! Replay vAmigaTS ddf1sh and ddf2sh on the OCS A500.

use std::{collections::HashSet, env, fs, path::PathBuf};

use emu198x_peripheral_commodore_amiga_floppy::Adf;
use emu198x_shell::{HeadlessSession, PixelFormat};
use runtime_commodore_amiga::{AmigaLiveAccess, AmigaRuntimeKind, Model};
use sha2::{Digest, Sha256};

fn sha256(bytes: &[u8]) -> String {
    use std::fmt::Write;

    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(hex, "{byte:02x}").expect("write hash to string");
    }
    hex
}

fn render(rom: &[u8], adf: Vec<u8>) -> Vec<u8> {
    let model = Model::A500OcsPalA501;
    let mut runtime = AmigaRuntimeKind::new(model, rom.to_vec()).expect("boot A500 with A501");
    runtime.insert_floppy0(Adf::from_bytes(adf).expect("read vAmigaTS disk"), false);
    let mut session = HeadlessSession::new(runtime, model.frame_ticks());
    session
        .run_frames(450)
        .expect("run nine seconds of PAL fields");
    let frame = session.latest_frame().expect("completed A500 frame");
    assert_eq!(frame.format, PixelFormat::Rgba8888);
    assert_eq!((frame.width, frame.height), (768, 576));
    frame.pixels.to_vec()
}

#[test]
#[ignore = "FIXTURE: set EMU198X_OCS_SHRES_FIXTURES to a folder with kick13.rom and the vAmigaTS ddf1sh.adf and ddf2sh.adf"]
fn ocs_ignores_superhires_writes_in_the_copper_list() {
    let root = PathBuf::from(
        env::var_os("EMU198X_OCS_SHRES_FIXTURES").expect("set EMU198X_OCS_SHRES_FIXTURES to a folder with kick13.rom and the vAmigaTS Denise/Modes/superhires ddf1sh.adf and ddf2sh.adf"),
    );
    let rom = fs::read(root.join("kick13.rom")).expect("read Kickstart 1.3");
    assert_eq!(
        sha256(&rom),
        "ee05862d8102a08436ac4056da7d549db31625c7d47b24dfb7b3c9a5c113ca53"
    );
    for (name, hash, planes) in [
        (
            "ddf1sh",
            "a97989465a454627bbeab94cdd8bf12ebf6d28d62e509b0096d49440f4f8fbe2",
            0x12,
        ),
        (
            "ddf2sh",
            "153a9317710a5f81e113c54aee6bcce6eab7fe11ffb6c74fc0d4bf7a114e30fd",
            0x22,
        ),
    ] {
        let adf = fs::read(root.join(format!("{name}.adf"))).expect("read original disk");
        assert_eq!(sha256(&adf), hash, "{name}");

        // Clear SHRES in the two BPLCON0 Copper MOVEs in the disk's raw
        // payload. All other writes, including DDFSTRT and DDFSTOP, agree.
        let mut control = adf.clone();
        for offset in [0x56e, 0x7b2] {
            assert_eq!(&control[offset..offset + 4], &[0x01, 0x00, planes, 0x40]);
            control[offset + 3] = 0;
        }

        let expected = render(&rom, control);
        let colors: HashSet<_> = expected.as_chunks::<4>().0.iter().collect();
        assert!(colors.len() >= 3, "{name} must reach the raster test");
        assert!(
            colors.contains(&[0xff, 0, 0, 0xff]),
            "{name} must show the red raster markers"
        );
        let actual = render(&rom, adf);
        let differing_pixels = actual
            .as_chunks::<4>()
            .0
            .iter()
            .zip(expected.as_chunks::<4>().0)
            .filter(|(actual, expected)| actual != expected)
            .count();
        assert_eq!(differing_pixels, 0, "{name}: bit 6 changed rendered pixels");
    }
}
