//! Loading disks into the four drives, and saving one the machine has written
//! to, through a script and MCP.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use emu198x_machine_tatung_einstein::Einstein;
use serde_json::{Value, json};

/// Selects drive 0, goes to track 0 and fills sector 0 with `$A5`.
const MOS: [u8; 51] = [
    0x31, 0x00, 0xF0, // LD SP,$F000
    0x3E, 0x01, 0xD3, 0x23, // drive 0
    0x3E, 0x00, 0xD3, 0x18, 0xCD, 0x28, 0x00, // Restore
    0x3E, 0x00, 0xD3, 0x1A, // sector 0
    0x3E, 0xA0, 0xD3, 0x18, // Write Sector
    0xDB, 0x18, 0xCB, 0x47, 0x28, 0x0A, // until it is no longer busy,
    0xCB, 0x4F, 0x28, 0xF6, 0x3E, 0xA5, 0xD3, 0x1B, 0x18, 0xF0, // send a byte
    0x18, 0xFE, // JR $
    0x06, 0x00, 0x10, 0xFE, 0xDB, 0x18, 0xCB, 0x47, 0x20, 0xFA, 0xC9, // wait
];

struct Fixture {
    dir: PathBuf,
    source: Vec<u8>,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let id = std::process::id();
        let dir = std::env::temp_dir().join(format!("emu198x-einstein-{name}-{id}"));
        fs::create_dir(&dir).expect("a new folder");
        let mut mos = MOS.to_vec();
        mos.resize(8 * 1024, 0);
        fs::write(dir.join("mos.rom"), mos).expect("MOS");
        let source = Einstein::blank_cpc_dsk().expect("a disk");
        fs::write(dir.join("source.dsk"), &source).expect("disk");
        Self { dir, source }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_emu198x-tatung-einstein"));
        command.arg("--mos").arg(self.path("mos.rom"));
        command
    }

    fn script(&self, steps: &Value) -> Output {
        let path = self.path("script.json");
        fs::write(&path, steps.to_string()).expect("script");
        let mut command = self.command();
        command.arg("--script").arg(path).output().expect("runs")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn load(path: &Path) -> Value {
    json!({"action":"load_media","slot":"floppy-0","kind":"disk","path":path,"writable":true})
}

fn export(path: &Path) -> Value {
    export_from("floppy-0", path)
}

fn export_from(slot: &str, path: &Path) -> Value {
    json!({"action":"export_media","slot":slot,"format":"dsk","path":path})
}

/// The flags put a disk in each drive, from a file or a zip of one. They go in
/// write-protected, so the MOS that writes to drive 0 doesn't change it.
#[test]
fn the_flags_put_a_disk_in_each_drive() {
    let fixture = Fixture::new("flags");
    // Each disk has another byte in its first sector.
    let disks = [1, 2, 3, 4].map(|byte| {
        let mut disk = fixture.source.clone();
        disk[0x200] = byte;
        disk
    });
    for (drive, disk) in disks.iter().enumerate() {
        fs::write(fixture.path(&format!("{drive}.dsk")), disk).expect("a disk");
    }
    let mut zip = zip::ZipWriter::new(fs::File::create(fixture.path("1.zip")).expect("a zip"));
    zip.start_file("one.dsk", zip::write::SimpleFileOptions::default())
        .expect("a member");
    zip.write_all(&disks[1]).expect("its bytes");
    zip.finish().expect("the zip ends");

    let slots = ["floppy-0", "floppy-1", "floppy-2", "floppy-3"];
    let mut steps = vec![json!({"action":"run_frames","frames":150})];
    steps.extend(slots.map(|slot| export_from(slot, &fixture.path(&format!("{slot}-out.dsk")))));
    let script = fixture.path("script.json");
    fs::write(&script, json!(steps).to_string()).expect("script");
    let mut command = fixture.command();
    for (flag, name) in [
        ("--disk", "0.dsk"),
        ("--disk-1", "1.zip"),
        ("--disk-2", "2.dsk"),
        ("--disk-3", "3.dsk"),
    ] {
        command.arg(flag).arg(fixture.path(name));
    }
    let output = command.arg("--script").arg(script).output().expect("runs");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{error}");
    for (slot, disk) in slots.into_iter().zip(&disks) {
        let export = fs::read(fixture.path(&format!("{slot}-out.dsk"))).expect("an export");
        assert!(export == *disk, "{slot}");
    }
}

#[test]
fn a_script_exports_what_the_machine_wrote() {
    let fixture = Fixture::new("script");
    let (source, saved) = (fixture.path("source.dsk"), fixture.path("saved.dsk"));
    let run = json!({"action":"run_frames","frames":150});
    let output = fixture.script(&json!([load(&source), run, export(&saved)]));
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{error}");

    let mut expected = fixture.source.clone();
    expected[0x200..0x400].fill(0xA5);
    assert!(fs::read(&saved).expect("the export") == expected);
    assert!(fs::read(&source).expect("the source") == fixture.source);

    // Neither file can be written over.
    for taken in [&source, &saved] {
        let before = fs::read(taken).expect("a file");
        let output = fixture.script(&json!([load(&source), run, export(taken)]));
        assert!(!output.status.success(), "{}", taken.display());
        assert!(fs::read(taken).expect("a file") == before);
    }
}

#[test]
fn an_mcp_client_exports_a_disk() {
    let fixture = Fixture::new("mcp");
    let saved = fixture.path("saved.dsk");
    let tool = |id: u32, mut arguments: Value| {
        let name = arguments["action"].take();
        arguments.as_object_mut().expect("steps").remove("action");
        json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
               "params":{"name":name,"arguments":arguments}})
    };
    let mut child = fixture
        .command()
        .arg("--mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the server starts");
    let mut stdin = child.stdin.take().expect("stdin");
    for request in [
        tool(1, load(&fixture.path("source.dsk"))),
        tool(2, json!({"action":"run_frames","frames":150})),
        tool(3, export(&saved)),
    ] {
        writeln!(stdin, "{request}").expect("a request");
    }
    drop(stdin);
    let output = child.wait_with_output().expect("the server ends");
    let replies = String::from_utf8_lossy(&output.stdout);
    assert!(saved.is_file(), "{replies}");
    assert_eq!(
        fs::read(&saved).expect("the export")[0x200..0x400],
        [0xA5; 512]
    );
}
