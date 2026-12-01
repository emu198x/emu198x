//! Runs the stock TR-DOS CAT and LOAD on the Pentagon and Scorpion.
//!
//! The Pentagon's optional ROM resolves at `~/.emu198x/roms/pentagon-128/trdos.rom`.
//! Set `EMU198X_PENTAGON_TRDOS_ROM` to supply an alternate location.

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

fn press(steps: &mut Vec<Value>, keys: &[&str]) {
    steps.push(json!({"action":"press_keys","keys":keys,"hold_frames":4}));
    steps.push(json!({"action":"run_frames","frames":4}));
}

fn marker_image() -> Vec<u8> {
    let mut disk = vec![0; 655_360];
    // A 600-byte CODE file at $8000, starting at logical track 3, sector 15.
    disk[..16].copy_from_slice(b"MARKER  C\x00\x80\x58\x02\x03\x0f\x03");
    disk[0x8e1..0x8e8].copy_from_slice(&[2, 4, 0x16, 1, 0xbe, 0x09, 0x10]);
    disk[0x8ea..0x8f3].fill(b' ');
    disk[0x8f5..0x8fd].copy_from_slice(b"REPLAY  ");
    disk[63 * 256..64 * 256].fill(0x3f);
    disk[64 * 256..65 * 256].fill(0x40);
    disk[65 * 256..65 * 256 + 88].fill(0x41);
    disk
}

#[test]
#[ignore = "FIXTURE: needs real Pentagon and Scorpion BASIC and TR-DOS ROMs"]
fn stock_rom_catalogues_a_trd_and_loads_a_file_across_heads() {
    replay_disk("trd", "REPLAY", &marker_image());
}

#[test]
#[ignore = "FIXTURE: needs real Pentagon and Scorpion BASIC and TR-DOS ROMs"]
fn stock_rom_catalogues_an_scl_and_loads_a_file_across_heads() {
    let mut archive = b"SINCLAIR\x02".to_vec();
    // The filler starts at logical sector 16. MARKER follows at sector 63.
    archive.extend_from_slice(b"FILLER  C\x00\x80\x00\x2f\x2f");
    archive.extend_from_slice(b"MARKER  C\x00\x80\x58\x02\x03");
    archive.resize(archive.len() + 47 * 256, 0);
    let trd = marker_image();
    archive.extend_from_slice(&trd[63 * 256..66 * 256]);
    let checksum: u32 = archive.iter().map(|&byte| u32::from(byte)).sum();
    archive.extend_from_slice(&checksum.to_le_bytes());
    replay_disk("scl", "SCL", &archive);
}

fn replay_disk(extension: &str, title: &str, image: &[u8]) {
    let dir = FixtureDir(std::env::temp_dir().join(format!(
        "emu198x-spectrum-trdos-{}-{extension}",
        std::process::id()
    )));
    fs::create_dir(&dir.0).expect("create fixture directory");
    let disk = dir.0.join(format!("marker.{extension}"));
    fs::write(&disk, image).expect("write source disk");
    let script = dir.0.join("trdos.json");

    for model in ["pentagon_128", "scorpion_zs256"] {
        let query_screen = json!({"action":"query","path":"screen.text.lines"});
        let reads = [
            json!({"action":"memory_read","addr":32768,"len":256}),
            json!({"action":"memory_read","addr":33024,"len":256}),
            json!({"action":"memory_read","addr":33280,"len":88}),
        ];
        let mut steps = vec![json!({"action":"run_frames","frames":350})];
        if model == "scorpion_zs256" {
            for _ in 0..4 {
                press(&mut steps, &["caps", "6"]);
            }
        }
        press(&mut steps, &["enter"]);
        steps.push(json!({"action":"run_frames","frames":460}));
        press(&mut steps, &["caps", "symbol"]);
        press(&mut steps, &["symbol", "9"]);
        press(&mut steps, &["enter"]);
        steps.push(json!({"action":"run_frames","frames":240}));
        steps.push(query_screen.clone());
        steps.extend(reads.clone());

        press(&mut steps, &["j"]);
        press(&mut steps, &["symbol", "p"]);
        for key in ["m", "a", "r", "k", "e", "r"] {
            press(&mut steps, &["caps", key]);
        }
        press(&mut steps, &["symbol", "p"]);
        press(&mut steps, &["caps", "symbol"]);
        press(&mut steps, &["i"]);
        press(&mut steps, &["enter"]);
        steps.push(json!({"action":"run_frames","frames":240}));
        steps.push(query_screen);
        steps.extend(reads);
        fs::write(&script, serde_json::to_vec(&steps).expect("encode replay"))
            .expect("write replay");

        let mut command = Command::new(env!("CARGO_BIN_EXE_emu198x-spectrum"));
        command.args(["--machine", model]);
        if model == "pentagon_128"
            && let Ok(rom) = std::env::var("EMU198X_PENTAGON_TRDOS_ROM")
        {
            command.args(["--rom", &format!("pentagon-trdos-rom={rom}")]);
        }
        let output = command
            .arg("--disk")
            .arg(&disk)
            .arg("--script")
            .arg(&script)
            .output()
            .expect("run the stock TR-DOS replay");
        assert!(
            output.status.success(),
            "{model}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: Value = serde_json::from_slice(&output.stdout).expect("script report");
        let observations = report["observations"].as_array().expect("observations");
        let screens: Vec<_> = observations
            .iter()
            .filter(|observation| observation["kind"] == "query")
            .map(|observation| observation["result"]["value"].to_string())
            .collect();
        assert_eq!(screens.len(), 2, "{model}");
        assert!(
            screens[0].contains(&format!("Title: {title}")),
            "{model} CAT"
        );
        assert!(screens[0].contains("MARKER  <C>"), "{model} filename");
        assert!(screens[1].contains("O.K."), "{model} LOAD");

        let actual: Vec<_> = observations
            .iter()
            .filter(|observation| observation["kind"] == "memory_read")
            .map(|observation| &observation["bytes"])
            .collect();
        let expected = [
            json!(vec![0; 256]),
            json!(vec![0; 256]),
            json!(vec![0; 88]),
            json!(vec![0x3f; 256]),
            json!(vec![0x40; 256]),
            json!(vec![0x41; 88]),
        ];
        assert!(actual.into_iter().eq(&expected), "{model} loaded RAM");
    }
    assert_eq!(fs::read(&disk).expect("read source disk"), image);
}
