//! Continuations re-frozen for the long-field correction.
//!
//! LOF selects a long field with or without interlace, so a non-interlaced
//! field is 313 PAL or 263 NTSC lines, not 312 or 262. That changes some
//! frozen continuations. Steve approved re-freezing exactly those cases on
//! 2026-12-02; see `knowledge/decisions/amiga-long-fields.md`.
//!
//! The original input states and observation streams stay untouched and are
//! still restored, migrated and hash-checked. For a re-frozen case the
//! expected continuation comes from
//! `test-data/commodore-amiga/long-fields/<suite>/<case>.output`, and every
//! difference from the original must have the documented shape.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Set to a new directory to capture re-frozen outputs, create-new-only.
pub const CAPTURE_VARIABLE: &str = "EMU198X_AMIGA_LONG_FIELD_CAPTURE";

/// One audio packet: timestamp, sample rate, channels and f32 sample bits.
pub type Packet = (u64, u32, u8, Vec<u32>);
/// One field: elapsed ticks, complete-frame SHA-256 and audio packets.
pub type Field = (u64, [u8; 32], Vec<Packet>);

pub fn decode(output: &[u8]) -> (Vec<Field>, [u8; 32]) {
    postcard::from_bytes(output).expect("observation stream")
}

/// Per-suite source of expected continuations.
pub struct Refrozen {
    suite: &'static str,
    root: PathBuf,
    capture: Option<PathBuf>,
    used: BTreeSet<String>,
}

impl Refrozen {
    pub fn open(suite: &'static str) -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../test-data/commodore-amiga/long-fields")
            .join(suite);
        let capture =
            std::env::var_os(CAPTURE_VARIABLE).map(|path| PathBuf::from(path).join(suite));
        Self {
            suite,
            root,
            capture,
            used: BTreeSet::new(),
        }
    }

    /// The continuation `key` must now produce.
    ///
    /// `original` is the untouched frozen output and `actual` what the
    /// continuation just produced. A stored re-frozen output wins. In
    /// capture mode, `unchanged` applies the original comparison; a case it
    /// rejects is captured.
    pub fn expected(
        &mut self,
        key: &str,
        original: &[u8],
        actual: &[u8],
        unchanged: impl FnOnce() -> bool,
    ) -> Vec<u8> {
        let path = self.root.join(format!("{key}.output"));
        if let Ok(refrozen) = std::fs::read(&path) {
            assert!(
                refrozen != original,
                "{}/{key}: a re-frozen output must differ from the original",
                self.suite
            );
            assert_long_field_shape(self.suite, key, original, &refrozen);
            self.used.insert(key.to_owned());
            return refrozen;
        }
        if let Some(directory) = &self.capture
            && !unchanged()
        {
            use std::io::Write;
            describe(self.suite, key, original, actual);
            assert_long_field_shape(self.suite, key, original, actual);
            std::fs::create_dir_all(directory).expect("capture directory");
            std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(directory.join(format!("{key}.output")))
                .expect("new re-frozen output only")
                .write_all(actual)
                .expect("re-frozen bytes");
            self.used.insert(key.to_owned());
            return actual.to_vec();
        }
        original.to_vec()
    }

    pub fn is_refrozen(&self, name: &str) -> bool {
        self.used.contains(name)
    }

    /// Every stored re-frozen output in this run's share of the suite must
    /// belong to a case the run used.
    pub fn finish(&self, in_this_run: impl Fn(&str) -> bool) {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return;
        };
        let stored: BTreeSet<String> = entries
            .map(|entry| {
                let name = entry.expect("re-frozen entry").file_name();
                let name = name.to_string_lossy();
                name.strip_suffix(".output")
                    .unwrap_or_else(|| panic!("{}: unexpected file {name}", self.suite))
                    .to_owned()
            })
            .filter(|name| in_this_run(name))
            .collect();
        let unused: Vec<_> = stored.difference(&self.used).collect();
        assert!(
            unused.is_empty(),
            "{}: re-frozen outputs without a case: {unused:?}",
            self.suite
        );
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
