//! Frozen continuations re-frozen by approved corrections, in layers.
//!
//! The original input states and observation streams stay untouched and are
//! still restored, migrated and hash-checked. Each approved correction that
//! moves a frozen case adds a layer under `test-data/commodore-amiga/`, with
//! its own record and README. A case's expected continuation is the newest
//! layer that holds it, or the original. Every layer's file must differ from
//! the one beneath it only in the shape its correction documents.
//!
//! - `long-fields/`: LOF selects a long field with or without interlace.
//!   Approved 2026-12-02; see `decisions/amiga-long-fields.md`.
//! - `c1-sync/`: stock 68000 bus cycles synchronise to C1 and meet DMA one
//!   CCK behind. Approved 2026-12-07; see
//!   `decisions/amiga-cpu-bus-cycles-sync-to-c1.md`.
//! - `ipl-sample-point/`: the 68000 takes an interrupt on the level its final
//!   prefetch latched, through the input synchronizer, and a change an
//!   INTENA or INTREQ write makes to Paula's level reaches the pins four
//!   system ticks late. Approved
//!   2026-12-07; see
//!   `decisions/motorola-68000-interrupt-sample-point.md`.
//! - `own-bus-cell/`: a stock 68000 bus cycle uses the cell of the CCK it is
//!   made in, the line number steps two CCKs after the horizontal counter
//!   wraps, Paula delays every interrupt change alike and takes VERTB from
//!   the line strobe, and save version 74 holds the state they need.
//!   Approved 2026-12-16; see
//!   `decisions/amiga-cpu-bus-cycles-sync-to-c1.md` and
//!   `decisions/motorola-68000-interrupt-sample-point.md`.
//! - `chip-bus-word/`: ROM, CIA and Fast RAM transfers leave the last
//!   chip-bus word alone. Approved 2026-12-17; see its README.
//! - `a1200-slot-gap/`: an A1200's processor uses at most one chip-bus slot in
//!   two. Approved 2027-01-01; see `decisions/amiga-chip-bus-register-wait.md`.
//! - `a1000-audio-filter/`: an A1000's sound goes through its own fixed filter.
//!   Approved 2027-01-01; see its README.
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Set to a new directory to capture outputs for the newest layer,
/// create-new-only, for every case whose current expectation fails.
pub const CAPTURE_VARIABLE: &str = "EMU198X_AMIGA_REFREEZE_CAPTURE";

/// One audio packet: timestamp, sample rate, channels and f32 sample bits.
pub type Packet = (u64, u32, u8, Vec<u32>);
/// One field: elapsed ticks, complete-frame SHA-256 and audio packets.
pub type Field = (u64, [u8; 32], Vec<Packet>);

/// Compare a final save with a frozen hash of it, whole. A hash frozen at the
/// current version is checked as it is. Version 75 appends
/// two bytes of sprite-enable history, version 76 one of blitter interrupts
/// in flight, version 77 one of bitplane gate delay and version 78 the 68000's
/// interrupt level history. So a hash frozen at version 77 is checked against
/// the same save without the history, and one frozen at version 74 against it
/// without all four.
pub fn matches_final_save(current: &[u8], expected: [u8; 32]) -> bool {
    let whole: [u8; 32] = Sha256::digest(current).into();
    let Some(v77_body) = current
        .strip_prefix(&[78])
        .and_then(without_interrupt_history)
    else {
        return whole == expected;
    };
    let Some((v74_body, _v75_to_v77)) = v77_body.split_last_chunk::<4>() else {
        return whole == expected;
    };
    let frozen_at = |version: u8, body: &[u8]| -> [u8; 32] {
        Sha256::new()
            .chain_update([version])
            .chain_update(body)
            .finalize()
            .into()
    };
    whole == expected || frozen_at(77, v77_body) == expected || frozen_at(74, v74_body) == expected
}

/// Version 78 ends with the interrupt level history: its levels as a postcard
/// varint of one to five bytes, then one byte of look-back. Every varint byte
/// but the last sets its top bit, and the gate delay byte before them never
/// does, so the history can be found from the end.
fn without_interrupt_history(save: &[u8]) -> Option<&[u8]> {
    let (_lookback, rest) = save.split_last()?;
    let (last, rest) = rest.split_last()?;
    if *last >= 0x80 {
        return None;
    }
    let continued = rest.iter().rev().take_while(|byte| **byte >= 0x80).count();
    (continued <= 4).then(|| &rest[..rest.len() - continued])
}

pub fn decode(output: &[u8]) -> (Vec<Field>, [u8; 32]) {
    postcard::from_bytes(output).expect("observation stream")
}

/// One approved re-freeze: its directory and the only differences it may
/// make to the continuation beneath it.
struct Layer {
    directory: &'static str,
    shape: fn(&str, &str, &[u8], &[u8]),
}

/// Oldest first. A new correction appends its layer.
const LAYERS: [Layer; 7] = [
    Layer {
        directory: "long-fields",
        shape: assert_long_field_shape,
    },
    Layer {
        directory: "c1-sync",
        shape: assert_guest_progress_shape,
    },
    Layer {
        directory: "ipl-sample-point",
        shape: assert_guest_progress_shape,
    },
    Layer {
        directory: "own-bus-cell",
        shape: assert_guest_progress_shape,
    },
    Layer {
        directory: "chip-bus-word",
        shape: assert_final_save_shape,
    },
    Layer {
        directory: "a1200-slot-gap",
        shape: assert_guest_progress_shape,
    },
    Layer {
        directory: "a1000-audio-filter",
        shape: assert_a1000_sound_shape,
    },
];

/// Per-suite source of expected continuations.
pub struct Refrozen {
    suite: &'static str,
    roots: Vec<PathBuf>,
    capture: Option<PathBuf>,
    used: Vec<BTreeSet<String>>,
}

impl Refrozen {
    pub fn open(suite: &'static str) -> Self {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-data/commodore-amiga");
        let capture =
            std::env::var_os(CAPTURE_VARIABLE).map(|path| PathBuf::from(path).join(suite));
        Self {
            suite,
            roots: LAYERS
                .iter()
                .map(|layer| base.join(layer.directory).join(suite))
                .collect(),
            capture,
            used: vec![BTreeSet::new(); LAYERS.len()],
        }
    }

    /// The continuation `key` must now produce.
    ///
    /// `original` is the untouched frozen output and `actual` what the
    /// continuation just produced. Each stored layer replaces the
    /// expectation beneath it. In capture mode, `unchanged` applies the
    /// comparison against the current expectation, told whether that
    /// expectation is re-frozen; a case it rejects is captured for the
    /// newest layer.
    pub fn expected(
        &mut self,
        key: &str,
        original: &[u8],
        actual: &[u8],
        unchanged: impl FnOnce(&[u8], bool) -> bool,
    ) -> Vec<u8> {
        let mut expected = original.to_vec();
        for (index, layer) in LAYERS.iter().enumerate() {
            let path = self.roots[index].join(format!("{key}.output"));
            if let Ok(refrozen) = std::fs::read(&path) {
                assert!(
                    refrozen != expected,
                    "{}/{}/{key}: a re-frozen output must differ from the one beneath it",
                    layer.directory,
                    self.suite
                );
                (layer.shape)(self.suite, key, &expected, &refrozen);
                self.used[index].insert(key.to_owned());
                expected = refrozen;
            }
        }
        let newest = LAYERS.len() - 1;
        if let Some(directory) = &self.capture
            && !self.used[newest].contains(key)
            && !unchanged(&expected, self.is_refrozen(key))
        {
            use std::io::Write;
            describe(self.suite, key, &expected, actual);
            (LAYERS[newest].shape)(self.suite, key, &expected, actual);
            std::fs::create_dir_all(directory).expect("capture directory");
            std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(directory.join(format!("{key}.output")))
                .expect("new re-frozen output only")
                .write_all(actual)
                .expect("re-frozen bytes");
            self.used[newest].insert(key.to_owned());
            return actual.to_vec();
        }
        expected
    }

    /// Whether any layer holds `key`.
    pub fn is_refrozen(&self, key: &str) -> bool {
        self.used.iter().any(|used| used.contains(key))
    }

    /// Every stored re-frozen output in this run's share of the suite must
    /// belong to a case the run used.
    pub fn finish(&self, in_this_run: impl Fn(&str) -> bool) {
        for ((layer, root), used) in LAYERS.iter().zip(&self.roots).zip(&self.used) {
            let Ok(entries) = std::fs::read_dir(root) else {
                continue;
            };
            let stored: BTreeSet<String> = entries
                .map(|entry| {
                    let name = entry.expect("re-frozen entry").file_name();
                    let name = name.to_string_lossy();
                    name.strip_suffix(".output")
                        .unwrap_or_else(|| {
                            panic!("{}/{}: unexpected file {name}", layer.directory, self.suite)
                        })
                        .to_owned()
                })
                .filter(|name| in_this_run(name))
                .collect();
            let unused: Vec<_> = stored.difference(used).collect();
            assert!(
                unused.is_empty(),
                "{}/{}: re-frozen outputs without a case: {unused:?}",
                layer.directory,
                self.suite
            );
        }
    }
}

/// Ticks in one PAL line, and in a short or long NTSC line.
const LINE_TICKS: [u64; 2] = [227 * 2, 228 * 2];

/// The only differences the long fields may make to a continuation.
///
/// Every field keeps its packet count. On the restored path each field is
/// one line longer, 227 CCKs on PAL and 227 or 228 on NTSC, and the audio
/// is the original stream with that time appended. On the fresh path the
/// specimen's own fields were longer too, so the continuation starts later
/// in the guest's waveform: after the first field, whose length depends on
/// where the specimen was cut, each field is one line longer. Pictures are
/// recorded by hash only; the decision record describes their difference.
pub fn assert_long_field_shape(suite: &str, key: &str, original: &[u8], current: &[u8]) {
    let (original, _) = decode(original);
    let (current, _) = decode(current);
    assert_eq!(original.len(), current.len(), "{suite}/{key}: field count");
    let line_ticks: &[u64] = if key.contains("-ntsc-") {
        &LINE_TICKS
    } else {
        &LINE_TICKS[..1]
    };
    let fresh = key.ends_with(".fresh");
    for (index, (original, current)) in original.iter().zip(&current).enumerate() {
        assert_eq!(
            original.2.len(),
            current.2.len(),
            "{suite}/{key}: field {index} audio packets"
        );
        if fresh && index == 0 {
            continue;
        }
        assert!(
            line_ticks.contains(&(current.0.wrapping_sub(original.0))),
            "{suite}/{key}: field {index} is one line longer: {} -> {}",
            original.0,
            current.0
        );
    }
    if !fresh {
        let stream = |fields: &[Field]| -> Vec<u32> {
            fields
                .iter()
                .flat_map(|field| &field.2)
                .flat_map(|packet| packet.3.iter().copied())
                .collect()
        };
        let original = stream(&original);
        let current = stream(&current);
        assert!(
            current.len() > original.len() && current[..original.len()] == original[..],
            "{suite}/{key}: the original audio continues unchanged into the longer fields"
        );
    }
}

/// The only differences a change to the guest CPU's progress may make to a
/// continuation: C1 synchronisation, the interrupt sample point, and the cell
/// a bus cycle uses.
///
/// The guest's 68000 makes different progress per field, and nothing in the
/// probe's picture, audio or field timing depends on that progress. On the
/// restored path every field is identical and only the final save differs.
/// On the fresh path a debugger cut ends the specimen's first field at a CPU
/// boundary, which moves with that progress. That field keeps its picture
/// and packet headers; its audio packet ends at the cut, so a field with
/// fewer clocks may hold fewer output frames, and the shorter stream is the
/// longer one without its extra leading samples. Every later field is
/// identical.
pub fn assert_guest_progress_shape(suite: &str, key: &str, previous: &[u8], current: &[u8]) {
    let (previous, previous_final) = decode(previous);
    let (current, current_final) = decode(current);
    assert_eq!(previous.len(), current.len(), "{suite}/{key}: field count");
    let Some(case) = key.strip_suffix(".fresh") else {
        assert!(previous == current, "{suite}/{key}: every field identical");
        assert!(
            previous_final != current_final,
            "{suite}/{key}: only the final save differs"
        );
        return;
    };
    assert_eq!(current_final, [0; 32], "{suite}/{key}: no fresh final save");
    for (index, (previous, current)) in previous.iter().zip(&current).enumerate() {
        if index > 0 || !case.ends_with("-debug-cut") {
            assert!(
                previous == current,
                "{suite}/{key}: field {index} identical"
            );
            continue;
        }
        assert_eq!(previous.1, current.1, "{suite}/{key}: field 0 picture");
        let headers = |field: &Field| -> Vec<(u64, u32, u8)> {
            field
                .2
                .iter()
                .map(|packet| (packet.0, packet.1, packet.2))
                .collect()
        };
        assert_eq!(
            headers(previous),
            headers(current),
            "{suite}/{key}: field 0 audio packets"
        );
        let samples = |field: &Field| -> Vec<u32> {
            field
                .2
                .iter()
                .flat_map(|packet| packet.3.iter().copied())
                .collect()
        };
        let (previous_samples, current_samples) = (samples(previous), samples(current));
        let (shorter, longer) = if current_samples.len() <= previous_samples.len() {
            (&current_samples, &previous_samples)
        } else {
            (&previous_samples, &current_samples)
        };
        assert!(
            shorter[..] == longer[longer.len() - shorter.len()..],
            "{suite}/{key}: field 0 audio, aligned at the cut"
        );
        let samples_order = current_samples.len().cmp(&previous_samples.len());
        assert!(
            samples_order.is_eq() || samples_order == current.0.cmp(&previous.0),
            "{suite}/{key}: the field with fewer clocks holds no more audio"
        );
    }
}

/// The only difference a saved value that the guest never reads may make to a
/// continuation: the final save. Every field is identical, and a fresh path
/// keeps no final save, so it has nothing to re-freeze.
pub fn assert_final_save_shape(suite: &str, key: &str, previous: &[u8], current: &[u8]) {
    assert!(
        !key.ends_with(".fresh"),
        "{suite}/{key}: a fresh path cannot change"
    );
    let (previous, previous_final) = decode(previous);
    let (current, current_final) = decode(current);
    assert!(previous == current, "{suite}/{key}: every field identical");
    assert!(
        previous_final != current_final,
        "{suite}/{key}: only the final save differs"
    );
}

/// The only differences the A1000's own audio filter may make to a
/// continuation: the values of its audio samples, and the filter history in the
/// final save. Every picture, clock and packet header stays, and so does the
/// number of samples.
pub fn assert_a1000_sound_shape(suite: &str, key: &str, previous: &[u8], current: &[u8]) {
    assert!(key.contains("-a1000-"), "{suite}/{key}: an A1000 only");
    let silent = |output: &[u8]| {
        let (mut fields, _) = decode(output);
        for packet in fields.iter_mut().flat_map(|field| &mut field.2) {
            packet.3.fill(0);
        }
        fields
    };
    assert!(
        silent(previous) == silent(current),
        "{suite}/{key}: only the sound differs"
    );
}

/// Whether an original comparison still passes; capture mode only.
pub fn passes(check: impl FnOnce()) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(check)).is_ok()
}

/// Print how a continuation differs from its original.
pub fn describe(suite: &str, name: &str, original: &[u8], current: &[u8]) {
    let (o, o_final) = decode(original);
    let (c, c_final) = decode(current);
    for (index, (o, c)) in o.iter().zip(&c).enumerate() {
        let o_samples: Vec<usize> = o.2.iter().map(|p| p.3.len()).collect();
        let c_samples: Vec<usize> = c.2.iter().map(|p| p.3.len()).collect();
        let mut differing = 0;
        for (o, c) in o.2.iter().zip(&c.2) {
            for (o, c) in o.3.iter().zip(&c.3) {
                differing += usize::from(o != c);
            }
        }
        eprintln!(
            "{suite}/{name}: field {index}: clocks {} -> {} ({:+}), picture exact={}, \
             audio packets {} -> {}, samples {o_samples:?} -> {c_samples:?}, \
             timestamps {:?} -> {:?}, differing shared samples={differing}",
            o.0,
            c.0,
            c.0 as i64 - o.0 as i64,
            o.1 == c.1,
            o.2.len(),
            c.2.len(),
            o.2.iter().map(|p| p.0).collect::<Vec<_>>(),
            c.2.iter().map(|p| p.0).collect::<Vec<_>>(),
        );
    }
    eprintln!(
        "{suite}/{name}: fields {} -> {}, final save exact={}",
        o.len(),
        c.len(),
        o_final == c_final
    );
}
