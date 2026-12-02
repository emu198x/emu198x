//! Spectrum tape waveform replays. Run with cargo test --release -p emu198x-spectrum --test script_load_pzx -- --ignored.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use serde_json::{Value, json};

struct FixtureDir(PathBuf);

impl Drop for FixtureDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "FIXTURE: needs stock Spectrum 48K and 128K ROMs"]
fn pzx_runs_through_the_rom_loader_and_resumes_from_a_snapshot() {
    replay("pzx/marker.pzx", "pzx");
}

#[test]
#[ignore = "FIXTURE: needs stock Spectrum 48K and 128K ROMs"]
fn csw_runs_through_the_rom_loader_and_resumes_from_a_snapshot() {
    replay("csw/marker.csw", "csw");
}

#[test]
#[ignore = "FIXTURE: needs stock Spectrum 48K and 128K ROMs"]
fn csw_v2_rle_runs_through_the_rom_loader_and_resumes_from_a_snapshot() {
    replay("csw/marker-v2-rle.csw", "csw-v2-rle");
}

#[test]
#[ignore = "FIXTURE: needs stock Spectrum 48K and 128K ROMs"]
fn csw_v2_zrle_runs_through_the_rom_loader_and_resumes_from_a_snapshot() {
    replay("csw/marker-v2-zrle.csw", "csw-v2-zrle");
}

fn replay(fixture: &str, format: &str) {
    let dir = FixtureDir(
        std::env::temp_dir().join(format!("emu198x-spectrum-{format}-{}", std::process::id())),
    );
    fs::create_dir(&dir.0).expect("create fixture directory");
    let tape = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../test-data/sinclair/zx-spectrum")
        .join(fixture);
    let script = dir.0.join("replay.json");
    for model in ["spectrum_issue3_48k", "spectrum_128k"] {
        let state = dir.0.join(format!("{model}.emu198x-state"));
        let position = json!({"action":"query","path":"tape.span_index"});
        let countdown = json!({"action":"query","path":"tape.span_countdown"});
        let count = json!({"action":"query","path":"tape.span_count"});
        let playing = json!({"action":"query","path":"tape.playing"});
        let marker = json!({"action":"memory_read","addr":36864,"len":1});
        let finish = json!({"action":"run_frames","frames":1200});
        let steps = json!([
            {"action":"autoload_tape","slot":"tape-1","max_boot_frames":250},
            {"action":"run_frames","frames":80},
            position,
            countdown,
            count,
            playing,
            marker,
            {"action":"save_snapshot","path":state},
            {"action":"media_transport","slot":"tape-1","transport":"stop"},
            position,
            countdown,
            count,
            playing,
            {"action":"media_transport","slot":"tape-1","transport":"start"},
            position,
            countdown,
            count,
            playing,
            finish,
            marker,
            {"action":"load_snapshot","path":state},
            position,
            countdown,
            count,
            playing,
            marker,
            finish,
            marker
        ]);
        fs::write(&script, steps.to_string()).expect("write replay script");
        let output = Command::new(env!("CARGO_BIN_EXE_emu198x-spectrum"))
            .args(["--machine", model, "--tape"])
            .arg(&tape)
            .arg("--script")
            .arg(&script)
            .output()
            .expect("run Spectrum replay");
        assert!(
            output.status.success(),
            "{model}: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let report: Value = serde_json::from_slice(&output.stdout).expect("script report");
        let observations = report["observations"].as_array().expect("observations");
        let queries: Vec<_> = observations
            .iter()
            .filter(|observation| observation["kind"] == "query")
            .map(|observation| &observation["result"])
            .collect();
        assert_eq!(queries.len(), 16, "{model}");
        assert_eq!(queries[..3], queries[4..7], "{model} paused tape");
        assert_eq!(queries[7]["value"], false, "{model} paused motor");
        assert_eq!(queries[..4], queries[8..12], "{model} resumed tape");
        assert_eq!(queries[..4], queries[12..], "{model} restored tape");
        let span = queries[0]["value"].as_u64().expect("span index");
        let count = queries[2]["value"].as_u64().expect("span count");
        assert!(span > 0 && span < count, "{model} saved mid-tape");
        assert_eq!(queries[3]["value"], true, "{model} tape motor");

        let reads: Vec<_> = observations
            .iter()
            .filter(|observation| observation["kind"] == "memory_read")
            .map(|observation| &observation["bytes"])
            .collect();
        assert_eq!(
            reads,
            [&json!([0]), &json!([0xc7]), &json!([0]), &json!([0xc7])],
            "{model} guest results"
        );
    }
}
