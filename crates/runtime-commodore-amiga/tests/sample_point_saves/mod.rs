//! Final saves re-captured for the 68000 interrupt sample point.
//!
//! Taking interrupts at the final prefetch, through the input synchronizer
//! and Paula's output stage, moves when the guest CPU takes some interrupts.
//! In the frozen cases listed here that changes the guest's registers and
//! counters at the end of the continuation, so the final save differs. Every
//! picture, audio packet and per-field clock still matches the original, and
//! the tests check those before they look here. See
//! `knowledge/decisions/motorola-68000-interrupt-sample-point.md`.
//!
//! `test-data/commodore-amiga/interrupt-sample-point/<suite>.txt` holds one
//! `<case> <sha256>` line per re-captured case: the SHA-256 of the case's
//! final save encoded in the v68 layout, the same bytes the original final
//! save is compared with.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Set to print the line for every case whose final save no longer matches.
pub const CAPTURE_VARIABLE: &str = "EMU198X_AMIGA_SAMPLE_POINT_CAPTURE";

pub struct SamplePointSaves {
    suite: &'static str,
    hashes: BTreeMap<String, [u8; 32]>,
    capture: bool,
    used: BTreeSet<String>,
}

fn parse_hex(hex: &str) -> [u8; 32] {
    assert_eq!(hex.len(), 64, "SHA-256 in hex");
    let mut bytes = [0; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).expect("hex digit");
    }
    bytes
}

fn hex(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl SamplePointSaves {
    pub fn open(suite: &'static str) -> Self {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../test-data/commodore-amiga/interrupt-sample-point")
            .join(format!("{suite}.txt"));
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let mut hashes = BTreeMap::new();
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let (case, digest) = line.split_once(' ').expect("<case> <sha256>");
            assert!(
                hashes
                    .insert(case.to_owned(), parse_hex(digest.trim()))
                    .is_none(),
                "{suite}: {case} listed twice"
            );
        }
        Self {
            suite,
            hashes,
            capture: std::env::var_os(CAPTURE_VARIABLE).is_some(),
            used: BTreeSet::new(),
        }
    }

    /// Check a final save whose fields have already matched.
    ///
    /// A listed case must hash to its re-captured value and must no longer
    /// pass `original`, the comparison with the original final save. An
    /// unlisted case must pass it. In capture mode an unlisted case that
    /// fails prints its line instead of failing.
    pub fn check(
        &mut self,
        case: &str,
        final_save_sha256: [u8; 32],
        original: impl FnOnce() -> bool,
    ) {
        if let Some(expected) = self.hashes.get(case) {
            self.used.insert(case.to_owned());
            assert!(
                !original(),
                "{}/{case}: listed, but the original final save still matches",
                self.suite
            );
            assert_eq!(
                &final_save_sha256, expected,
                "{}/{case}: re-captured final save",
                self.suite
            );
            return;
        }
        if original() {
            return;
        }
        assert!(
            self.capture,
            "{}/{case}: final save differs from the original and is not re-captured",
            self.suite
        );
        eprintln!(
            "SAMPLE-POINT-CAPTURE {} {case} {}",
            self.suite,
            hex(&final_save_sha256)
        );
    }

    /// Check a re-frozen long-field case's final save against its stored
    /// output, whose fields have already matched. In capture mode a changed
    /// hash writes `actual`, the complete observation stream, to
    /// `<capture>/<suite>/<case>.output` (create-new only) for review.
    pub fn check_refrozen(
        &self,
        case: &str,
        actual: &[u8],
        actual_sha256: [u8; 32],
        stored_sha256: [u8; 32],
    ) {
        if actual_sha256 == stored_sha256 {
            return;
        }
        let Some(directory) = std::env::var_os(CAPTURE_VARIABLE) else {
            panic!("{}/{case}: re-frozen final save", self.suite);
        };
        use std::io::Write;
        let directory = std::path::PathBuf::from(directory).join(self.suite);
        std::fs::create_dir_all(&directory).expect("capture directory");
        std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(directory.join(format!("{case}.output")))
            .expect("new capture only")
            .write_all(actual)
            .expect("captured output");
        eprintln!("SAMPLE-POINT-REFROZEN {} {case}", self.suite);
    }

    /// Every listed case in this run's share of the suite must have been
    /// checked.
    pub fn finish(&self, in_this_run: impl Fn(&str) -> bool) {
        let unused: Vec<_> = self
            .hashes
            .keys()
            .filter(|case| in_this_run(case) && !self.used.contains(*case))
            .collect();
        assert!(
            unused.is_empty(),
            "{}: re-captured final saves without a case: {unused:?}",
            self.suite
        );
    }
}
