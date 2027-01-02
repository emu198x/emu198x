//! Frozen complete original v2 saves and continued field output.
use crate::{MegaDriveRuntime, Model};
use emu198x_shell::{AudioCapture, HostIo, MachineCore, MachineTime, NullFrameSink, NullTraceSink};
use std::path::{Path, PathBuf};

fn native_cart() -> Vec<u8> {
    let mut rom = vec![0; 0x1000];
    rom[..4].copy_from_slice(&0x00fffe00u32.to_be_bytes());
    rom[4..8].copy_from_slice(&0x200u32.to_be_bytes());
    rom[0x78..0x7c].copy_from_slice(&0x400u32.to_be_bytes());
    let mut p = Vec::<u16>::new();
    fn long(p: &mut Vec<u16>, v: u32) {
        p.extend([(v >> 16) as u16, v as u16]);
    }
    for (value, addr) in [
        (0x8164u16, 0xc00004),
        (0x8c81, 0xc00004),
        (0x8701, 0xc00004),
    ] {
        p.extend([0x33fc, value]);
        long(&mut p, addr);
    }
    p.push(0x23fc);
    long(&mut p, 0xc0020000);
    long(&mut p, 0xc00004);
    p.extend([0x33fc, 0x000e]);
    long(&mut p, 0xc00000);
    for b in [0x80, 0x01, 0x90] {
        p.extend([0x13fc, b]);
        long(&mut p, 0xc00011);
    }
    p.extend([0x46fc, 0x2000]);
    let loop_pc = 0x200 + 2 * p.len() as u32;
    p.push(0x13f9);
    long(&mut p, 0xa10001);
    long(&mut p, 0xff0010);
    p.push(0x13f9);
    long(&mut p, 0xa10003);
    long(&mut p, 0xff0011);
    p.push(0x5279);
    long(&mut p, 0xff0020);
    p.push(0x4ef9);
    long(&mut p, loop_pc);
    for (i, w) in p.iter().enumerate() {
        rom[0x200 + i * 2..0x202 + i * 2].copy_from_slice(&w.to_be_bytes());
    }
    let handler = [0x5279u16, 0x00ff, 0x0022, 0x4e73];
    for (i, w) in handler.iter().enumerate() {
        rom[0x400 + i * 2..0x402 + i * 2].copy_from_slice(&w.to_be_bytes());
    }
    rom
}
fn sms_cart() -> Vec<u8> {
    let mut rom = vec![0xff; 0x10000];
    // Mode 4, PSG tone, select bank 3 in slot 1, keep a marker and count VBlank.
    let code = [
        0xf3, 0x3e, 4, 0xd3, 0xbf, 0x3e, 0x80, 0xd3, 0xbf, 0x3e, 0x40, 0xd3, 0xbf, 0x3e, 0x81,
        0xd3, 0xbf, 0x3e, 0x80, 0xd3, 0x7f, 0x3e, 1, 0xd3, 0x7f, 0x3e, 0x90, 0xd3, 0x7f, 0x3e, 3,
        0x32, 0xfe, 0xff, 0x3a, 0, 0x40, 0x32, 1, 0xc0, 0xdb, 0xbf, 0x07, 0x30, 0xfb, 0x21, 0,
        0xc0, 0x34, 0x18, 0xf5,
    ];
    rom[..code.len()].copy_from_slice(&code);
    rom[0x7ff0..0x7ff8].copy_from_slice(b"TMR SEGA");
    rom[0xc000] = 0x53;
    rom
}
pub(super) fn specimen(model: Model, pbc: bool) -> MegaDriveRuntime {
    let mut r = MegaDriveRuntime::blank(model);
    if pbc {
        r.insert_master_system_cartridge(sms_cart());
    } else {
        r.insert_mega_drive_cartridge(native_cart());
    }
    for _ in 0..3 {
        frame(&mut r);
    }
    let m = r.machine_mut().expect("machine");
    m.ports_mut()[0].device = crate::Device::SixButton;
    // The frozen saves were made when the second port held a three-button pad.
    m.ports_mut()[1].device = crate::Device::ThreeButton;
    m.ports_mut()[0].write_control(0x40);
    for value in [0x40, 0, 0x40, 0] {
        m.ports_mut()[0].write_data(value);
    }
    m.set_buttons(
        0,
        crate::Buttons {
            up: true,
            a: true,
            ..crate::Buttons::default()
        },
    );
    m.poke(0xff0100, 0x5a);
    for _ in 0..137 {
        m.tick();
    }
    m.take_audio();
    r.time = MachineTime::new(m.mclk());
    r
}
fn frame(r: &mut MegaDriveRuntime) -> Vec<u32> {
    let mut audio = AudioCapture::default();
    r.run_frame(&mut HostIo {
        input_events: &[],
        frame_sink: &mut NullFrameSink,
        audio_sink: &mut audio,
        trace_sink: &mut NullTraceSink,
    })
    .expect("native field");
    audio
        .audio()
        .expect("audio packet")
        .samples
        .iter()
        .map(|s| s.to_bits())
        .collect()
}
fn output(r: &mut MegaDriveRuntime) -> Vec<u8> {
    let mut fields = Vec::new();
    for _ in 0..3 {
        let start = r.time().get();
        let samples = frame(r);
        let m = r.machine().expect("machine");
        fields.push((
            r.time().get() - start,
            r.time().get(),
            m.frame_width(),
            m.frame_height(),
            m.framebuffer().to_vec(),
            samples,
        ));
    }
    postcard::to_allocvec(&(fields, r.snapshot().expect("final state"))).expect("output")
}
/// The boards the saves were made on.
const ORIGINAL: [Model; 3] = [
    Model::MegaDriveJapan,
    Model::Genesis,
    Model::MegaDriveEurope,
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-data/sega-mega-drive/board-split-v2")
}
/// One field: elapsed and absolute clocks, frame size, pixels and samples.
type Field = (u64, u64, u32, u32, Vec<u32>, Vec<u32>);

/// The machine in a save of `r`'s, without what version 11 added after it.
/// These boards have nothing plugged in, so that is the bus and three absent
/// parts.
fn without_extras(r: &MegaDriveRuntime) -> Vec<u8> {
    let mut bytes = r.snapshot().expect("snapshot");
    assert_eq!(bytes[0], 11, "current writer");
    let bus = r.machine().expect("machine").bus_timing();
    let bus = postcard::to_allocvec(bus).expect("bus");
    bytes.truncate(bytes.len() - bus.len() - 3);
    bytes
}

/// A save in the version-2 layout, without the 68000's prefetch latch.
fn in_v2_layout(r: &MegaDriveRuntime) -> Vec<u8> {
    let mut bytes =
        motorola_68000::snapshot_layout::with_layout_before_prefetch_latch(|| without_extras(r));
    bytes[0] = 2;
    bytes
}

/// A save in the version-3 layout, without the 68000's interrupt level
/// history: the bytes the re-captured fingerprints were taken from.
fn in_v3_layout(r: &MegaDriveRuntime) -> Vec<u8> {
    let mut bytes =
        motorola_68000::snapshot_layout::with_layout_before_interrupt_history(|| without_extras(r));
    bytes[0] = 3;
    bytes
}

/// Clears the parts of the PSG that have changed since the originals were
/// saved, so that everything else can be compared.
///
/// Nothing in the machine reads its per-channel samples. The originals hold
/// every one since power-on; `emu198x-ti-sn76489` 0.1.2 keeps only the newest.
///
/// The noise generator runs even while it is silent, as it is here. Until
/// 0.1.4 its fixed rates were nearly twice too fast (#211), so its counter,
/// shift register and levels have moved on by a different amount.
fn clear_changed_sound_state(r: &mut MegaDriveRuntime) {
    let psg = r.machine_mut().expect("machine").psg_mut();
    let _ = psg.take_channel_buffers();
    let mut registers = Vec::new();
    psg.save_state(&mut registers);
    registers[21..26].fill(0);
    psg.load_state(&registers).expect("PSG registers");
}

/// An original version-2 save without that state.
fn without_changed_sound_state(model: Model, save: &[u8]) -> Vec<u8> {
    let mut r = MegaDriveRuntime::blank(model);
    r.restore(save).expect("original save");
    clear_changed_sound_state(&mut r);
    in_v2_layout(&r)
}

#[test]
fn original_market_boards_keep_v2_bytes_pixels_clocks_and_stereo_samples() {
    let mut recaptured = Recaptured::open(&root());
    if let Some(dir) = std::env::var_os("EMU198X_MEGA_DRIVE_CAPTURE") {
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir).expect("directory");
        for (name, rom) in [
            ("native.bin", native_cart()),
            ("power-base.sms", sms_cart()),
        ] {
            use std::io::Write;
            std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(dir.join(name))
                .expect("new cartridge capture")
                .write_all(&rom)
                .expect("cartridge");
        }
    }

    for model in ORIGINAL {
        for pbc in [false, true] {
            let name = format!(
                "{}-{}",
                model.variant_id(),
                if pbc { "pbc" } else { "native" }
            );
            let mut r = specimen(model, pbc);
            clear_changed_sound_state(&mut r);
            let state = r.snapshot().expect("snapshot");
            let state_v2 = in_v2_layout(&r);
            let state_v3 = in_v3_layout(&r);
            let out = output(&mut r);
            clear_changed_sound_state(&mut r);
            let final_v2 = in_v2_layout(&r);
            let final_v3 = in_v3_layout(&r);
            if let Some(dir) = std::env::var_os("EMU198X_MEGA_DRIVE_CAPTURE") {
                let dir = PathBuf::from(dir);
                std::fs::create_dir_all(&dir).expect("directory");
                for (suffix, bytes) in [("state", &state), ("output", &out)] {
                    use std::io::Write;
                    std::fs::OpenOptions::new()
                        .create_new(true)
                        .write(true)
                        .open(dir.join(format!("{name}.{suffix}")))
                        .expect("new capture only")
                        .write_all(bytes)
                        .expect("capture");
                }
                continue;
            }
            let saved =
                std::fs::read(root().join(format!("{name}.state"))).expect("original state");
            let expected =
                std::fs::read(root().join(format!("{name}.output"))).expect("original output");
            let (expected_fields, expected_final): (Vec<Field>, Vec<u8>) =
                postcard::from_bytes(&expected).expect("original fields");
            let expected_state = without_changed_sound_state(model, &saved);
            let expected_final = without_changed_sound_state(model, &expected_final);

            // Direct path: the specimen was built on this engine.
            let (fields, _): (Vec<Field>, Vec<u8>) =
                postcard::from_bytes(&out).expect("direct fields");
            assert!(
                fields == expected_fields,
                "{name}: pixels, clocks and stereo samples"
            );
            recaptured.check(
                &format!("{name}.state"),
                &state_v3,
                &state_v2,
                &expected_state,
            );
            recaptured.check(
                &format!("{name}.final"),
                &final_v3,
                &final_v2,
                &expected_final,
            );

            // Restored path: the original v2 envelope migrates byte-exactly.
            let mut restored = MegaDriveRuntime::blank(model);
            restored.restore(&saved).expect("original save");
            assert_eq!(restored.snapshot().expect("current save")[0], 11);
            assert!(in_v2_layout(&restored) == saved, "{name}: reencoded save");
            let out = output(&mut restored);
            let (fields, _): (Vec<Field>, Vec<u8>) =
                postcard::from_bytes(&out).expect("restored fields");
            assert!(
                fields == expected_fields,
                "{name}: restored pixels, clocks and stereo samples"
            );
            clear_changed_sound_state(&mut restored);
            let final_v2 = in_v2_layout(&restored);
            let final_v3 = in_v3_layout(&restored);
            recaptured.check(
                &format!("{name}.restored-final"),
                &final_v3,
                &final_v2,
                &expected_final,
            );
        }
    }
    recaptured.finish();
}

/// Saves re-captured for the 68000 interrupt sample point.
///
/// Taking interrupts at the final prefetch, through the input synchronizer,
/// changes the guest CPU's registers and counters in some cases while every
/// picture, sample and clock stays exact (the tests check those first). A
/// save that differs from its original in the older layout must be listed in
/// `interrupt-sample-point.txt` beside the originals, as `<case> <length>
/// <FNV-1a 64>` of its complete bytes in the version-3 layout, before the
/// interrupt level history joined it. A save that still matches must
/// not be listed. See
/// `decisions/motorola-68000-interrupt-sample-point.md`.
struct Recaptured {
    expected: std::collections::BTreeMap<String, (usize, u64)>,
    used: std::collections::BTreeSet<String>,
    capture: bool,
}

/// FNV-1a, 64 bits: a fixed, dependency-free fingerprint for fixture bytes.
fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

impl Recaptured {
    fn open(root: &Path) -> Self {
        let text =
            std::fs::read_to_string(root.join("interrupt-sample-point.txt")).unwrap_or_default();
        let mut expected = std::collections::BTreeMap::new();
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let mut words = line.split_whitespace();
            let case = words.next().expect("case").to_owned();
            let length = words.next().expect("length").parse().expect("length");
            let hash = u64::from_str_radix(words.next().expect("hash"), 16).expect("hash");
            assert!(
                expected.insert(case, (length, hash)).is_none(),
                "{line}: listed twice"
            );
        }
        Self {
            expected,
            used: std::collections::BTreeSet::new(),
            capture: std::env::var_os("EMU198X_SAMPLE_POINT_CAPTURE").is_some(),
        }
    }

    /// `current` is the save as written now, `older_layout` the same save in
    /// the original's layout and `original` the frozen bytes.
    fn check(&mut self, case: &str, current: &[u8], older_layout: &[u8], original: &[u8]) {
        let found = (current.len(), fnv1a64(current));
        if let Some(listed) = self.expected.get(case) {
            self.used.insert(case.to_owned());
            assert!(
                older_layout != original,
                "{case}: listed, but the original still matches"
            );
            assert_eq!(&found, listed, "{case}: re-captured save");
        } else if older_layout != original {
            assert!(
                self.capture,
                "{case}: save differs from the original and is not re-captured"
            );
            eprintln!("SAMPLE-POINT-CAPTURE {case} {} {:016x}", found.0, found.1);
        }
    }

    fn finish(&self) {
        let unused: Vec<_> = self
            .expected
            .keys()
            .filter(|case| !self.used.contains(*case))
            .collect();
        assert!(
            unused.is_empty(),
            "re-captured saves without a case: {unused:?}"
        );
    }
}

/// A version-3 save, made before the 68000 saved its interrupt level history,
/// still loads, and every byte it held is kept.
#[test]
fn a_version_3_save_loads_without_the_interrupt_level_history() {
    for model in ORIGINAL {
        let live = specimen(model, false);
        let legacy = in_v3_layout(&live);
        let mut restored = MegaDriveRuntime::blank(model);
        restored.restore(&legacy).expect("version-3 restore");
        assert!(
            in_v3_layout(&restored) == legacy,
            "every saved byte survives the migration"
        );
    }
}

/// Version 4 is version 7 without the PSG's noise clock, which an older save
/// restores low.
#[test]
fn a_version_4_save_restores_what_it_held() {
    for model in ORIGINAL {
        let saved = std::fs::read(root().join(format!("{}-native.state", model.variant_id())))
            .expect("original state");
        let mut original = MegaDriveRuntime::blank(model);
        original.restore(&saved).expect("version-2 restore");
        let current = original.snapshot().expect("current save");
        let mut legacy = current.clone();
        legacy[0] = 4;
        let mut restored = MegaDriveRuntime::blank(model);
        restored.restore(&legacy).expect("version-4 restore");
        assert!(restored.snapshot().expect("resave") == current);
    }
}
