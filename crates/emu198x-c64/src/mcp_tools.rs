//! C64-family MCP tools: `save_disk`, `save_disk9` and `set_port_drive` for
//! the disk drives, `save_tape` for the C64's datasette, and `set_screen` for
//! the C128's 40- and 80-column screens. A tool for hardware the running
//! machine lacks says so rather than doing nothing.
//!
//! The shared registrars cover the machine-agnostic surface (run frames,
//! query, media, capture, reset, …) and, from the profile's
//! `basic-program-load` / `tape-autoload` capabilities, the
//! `load_basic_program` and `autoload_tape` tools over the runtime's
//! `MachineCore` loader hooks. `save_disk` carries the writeback half of
//! the Code198x BASIC-authoring flow; `set_port_drive` exposes the
//! runtime's per-port IEC drive selector.
//! Each serialises its result as JSON text, like the shell's generic
//! `ScriptStepTool`.

use emu198x_runtime_commodore_c64::{
    AsC64Runtime, C64Runtime, C64RuntimeKind, C64SessionQueryProvider, DriveKind,
};
use emu198x_shell::HeadlessSession;
use emu198x_shell::mcp::{Tool, ToolError, ToolRegistry, ToolResponse};
use serde_json::{Value, json};

/// The C64-family MCP session type — the context all its tools run against.
pub type C64Session = HeadlessSession<C64RuntimeKind, C64SessionQueryProvider>;

/// The running C64, or the error a C64-only tool gives on a C128.
fn c64<'a>(session: &'a C64Session, tool: &str) -> Result<&'a C64Runtime, ToolError> {
    session
        .machine()
        .as_c64()
        .ok_or_else(|| ToolError::Execution(format!("{tool}: the C128 has no such hardware yet")))
}

/// The IEC device numbers the C64 serial bus carries.
const IEC_DEVICES: [u8; 4] = [8, 9, 10, 11];

/// The catalogue label for a drive model, used in tool JSON.
const fn drive_kind_label(kind: DriveKind) -> &'static str {
    match kind {
        DriveKind::C1541 => "1541",
        DriveKind::C1571 => "1571",
        DriveKind::C1581 => "1581",
    }
}

/// Parses a drive-model label. `"none"`/`""` map to `None` (empty the port).
fn parse_drive_kind(label: &str) -> Result<Option<DriveKind>, ToolError> {
    match label {
        "1541" => Ok(Some(DriveKind::C1541)),
        "1571" => Ok(Some(DriveKind::C1571)),
        "1581" => Ok(Some(DriveKind::C1581)),
        "none" | "" => Ok(None),
        other => Err(ToolError::InvalidArguments(format!(
            "`kind` must be one of 1541, 1571, 1581, none (got `{other}`)"
        ))),
    }
}

/// The current model on each IEC device, as a JSON object keyed by device
/// number (value `null` for an empty port).
fn port_map(session: &C64Session) -> Value {
    let mut map = serde_json::Map::new();
    for device in IEC_DEVICES {
        let label = session
            .machine()
            .port_drive_kind(device)
            .map(drive_kind_label);
        map.insert(device.to_string(), json!(label));
    }
    Value::Object(map)
}

fn required_str<'a>(arguments: &'a Value, key: &str) -> Result<&'a str, ToolError> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::InvalidArguments(format!("`{key}` (string) is required")))
}

/// `save_disk` — persist drive 8's writable disk to a host `.d64`.
///
/// A SAVE in BASIC lands GCR on the drive's live surface; this decodes the
/// whole surface back to a D64 image and writes it to `path`. The mounted disk
/// must have been loaded with `writable: true`; archive media is never written.
/// See `decisions/disk-save-write-back.md`.
struct SaveDiskTool;

impl Tool<C64Session> for SaveDiskTool {
    fn name(&self) -> &str {
        "save_disk"
    }

    fn description(&self) -> &str {
        "Persist drive 8's disk: write the live drive surface to `path` in its native format — a decoded .d64, or a raw-GCR .g64 when a G64 was mounted. The disk must have been mounted with load_media writable=true (archive disks stay read-only)."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
            },
            "required": ["path"],
        })
    }

    fn call(&self, arguments: Value, session: &mut C64Session) -> Result<ToolResponse, ToolError> {
        let path = required_str(&arguments, "path")?;
        let bytes = session.machine().flush_drive_image(8).ok_or_else(|| {
            ToolError::Execution(
                "save_disk: no writable disk mounted in drive 8 (mount with writable=true)"
                    .to_owned(),
            )
        })?;
        let format = disk_image_format(&bytes);
        reject_disk_extension_mismatch("save_disk", path, format)?;
        let len = bytes.len();
        std::fs::write(path, &bytes).map_err(|err| {
            ToolError::Execution(format!("save_disk: failed to write {path}: {err}"))
        })?;

        let body = json!({ "kind": "save_disk", "path": path, "format": format, "bytes": len })
            .to_string();
        Ok(ToolResponse::success_text(body))
    }
}

/// The on-disk format of flushed drive bytes: `"g64"` for a raw-GCR surface
/// (the G64 signature), otherwise the decoded sector format `"d64"`.
fn disk_image_format(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"GCR-1541") {
        "g64"
    } else {
        "d64"
    }
}

/// Reject a save whose target path carries a disk extension that contradicts
/// the actual format, so a raw-GCR surface is never written to a `.d64` path
/// (or vice versa) under a mislabel. A non-disk / absent extension is left to
/// the caller.
fn reject_disk_extension_mismatch(tool: &str, path: &str, format: &str) -> Result<(), ToolError> {
    if let Some(ext) = std::path::Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
    {
        let ext = ext.to_ascii_lowercase();
        if (ext == "d64" || ext == "g64") && ext != format {
            return Err(ToolError::Execution(format!(
                "{tool}: the drive holds a {format} surface; save it to a .{format} path, not {path}"
            )));
        }
    }
    Ok(())
}

/// `save_disk9` — persist the 1581 disk on device 9 (`.d81`), mirroring
/// `save_disk` for the device-8 drive.
struct SaveDisk9Tool;

impl Tool<C64Session> for SaveDisk9Tool {
    fn name(&self) -> &str {
        "save_disk9"
    }

    fn description(&self) -> &str {
        "Persist the 1581 disk on device 9: write its live surface to `path` as a .d81. The disk must have been mounted writable (a read-only original has nothing to write back)."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
            },
            "required": ["path"],
        })
    }

    fn call(&self, arguments: Value, session: &mut C64Session) -> Result<ToolResponse, ToolError> {
        let path = required_str(&arguments, "path")?;
        let machine = session.machine();
        let bytes = (machine.port_drive_kind(9) == Some(DriveKind::C1581))
            .then(|| machine.flush_drive_image(9))
            .flatten()
            .ok_or_else(|| {
                ToolError::Execution(
                    "save_disk9: no writable 1581 disk on device 9 (mount with writable=true)"
                        .to_owned(),
                )
            })?;
        let len = bytes.len();
        std::fs::write(path, &bytes).map_err(|err| {
            ToolError::Execution(format!("save_disk9: failed to write {path}: {err}"))
        })?;

        let body = json!({ "kind": "save_disk9", "path": path, "bytes": len }).to_string();
        Ok(ToolResponse::success_text(body))
    }
}

/// `save_tape` — persist the recorded SAVE tape (`.tap`) laid onto a writable
/// datasette work image, riding the same write-back model as `save_disk`.
struct SaveTapeTool;

impl Tool<C64Session> for SaveTapeTool {
    fn name(&self) -> &str {
        "save_tape"
    }

    fn description(&self) -> &str {
        "Persist the datasette tape: write the recorded SAVE pulses to `path` as a .tap. Requires a writable tape (a read-only original has nothing to write back)."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
            },
            "required": ["path"],
        })
    }

    fn call(&self, arguments: Value, session: &mut C64Session) -> Result<ToolResponse, ToolError> {
        let path = required_str(&arguments, "path")?;
        let bytes = c64(session, "save_tape")?
            .flush_tape_image()
            .map_err(|message| ToolError::Execution(format!("save_tape: {message}")))?
            .ok_or_else(|| {
                ToolError::Execution("save_tape: no writable tape mounted".to_owned())
            })?;
        let len = bytes.len();
        std::fs::write(path, &bytes).map_err(|err| {
            ToolError::Execution(format!("save_tape: failed to write {path}: {err}"))
        })?;

        let body = json!({ "kind": "save_tape", "path": path, "bytes": len }).to_string();
        Ok(ToolResponse::success_text(body))
    }
}

/// `set_port_drive` — choose the disk-drive model on an IEC device (8–11), or
/// empty the port. The serial bus carries devices 8–11 and each port can
/// hold a 1541, 1571, or 1581; this is the live per-port selector. The chosen
/// model's DOS ROM must have been supplied at startup.
struct SetPortDriveTool;

impl Tool<C64Session> for SetPortDriveTool {
    fn name(&self) -> &str {
        "set_port_drive"
    }

    fn description(&self) -> &str {
        "Choose the disk-drive model on an IEC device (8-11): `kind` is 1541, 1571, 1581, or none (empty the port). The model's DOS ROM must be present. Returns the resulting port map."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "device": {"type": "integer", "minimum": 8, "maximum": 11},
                "kind": {"type": "string", "enum": ["1541", "1571", "1581", "none"]},
            },
            "required": ["device", "kind"],
        })
    }

    fn call(&self, arguments: Value, session: &mut C64Session) -> Result<ToolResponse, ToolError> {
        let device = arguments
            .get("device")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                ToolError::InvalidArguments("`device` (integer 8-11) is required".into())
            })?;
        let device = u8::try_from(device).map_err(|_| {
            ToolError::InvalidArguments(format!("`device` {device} out of range (8-11)"))
        })?;
        let kind = parse_drive_kind(required_str(&arguments, "kind")?)?;

        session
            .machine_mut()
            .set_port_drive(device, kind)
            .map_err(|err| ToolError::Execution(format!("set_port_drive: {err}")))?;

        let body = json!({
            "kind": "set_port_drive",
            "device": device,
            "drive": kind.map(drive_kind_label),
            "ports": port_map(session),
        })
        .to_string();
        Ok(ToolResponse::success_text(body))
    }
}

/// `set_screen` — show the C128's 40-column (VIC-IIe) or 80-column (VDC)
/// screen in the frames, screenshots and recordings the session captures.
/// This is the monitor the user is looking at, not the 40/80 key: the key
/// picks the screen the KERNAL uses at reset, and is pressed with
/// `press_key` as `40/80`.
struct SetScreenTool;

impl Tool<C64Session> for SetScreenTool {
    fn name(&self) -> &str {
        "set_screen"
    }

    fn description(&self) -> &str {
        "C128 only: show the 40-column VIC-IIe screen or the 80-column VDC screen (`columns` 40 or 80) in captured frames. The 40/80 key, which picks the screen BASIC uses at reset, is pressed with press_key as `40/80`."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "columns": {"type": "integer", "enum": [40, 80]},
            },
            "required": ["columns"],
        })
    }

    fn call(&self, arguments: Value, session: &mut C64Session) -> Result<ToolResponse, ToolError> {
        let eighty = match arguments.get("columns").and_then(Value::as_u64) {
            Some(40) => false,
            Some(80) => true,
            _ => {
                return Err(ToolError::InvalidArguments(
                    "`columns` must be 40 or 80".to_owned(),
                ));
            }
        };
        if session.machine().as_c128().is_none() {
            return Err(ToolError::Execution(
                "set_screen: only the C128 has an 80-column screen".to_owned(),
            ));
        }
        session.machine_mut().set_alternate_screen(eighty);
        let body =
            json!({ "kind": "set_screen", "columns": if eighty { 80 } else { 40 } }).to_string();
        Ok(ToolResponse::success_text(body))
    }
}

/// Registers the C64-specific tools on the registry, after the shared
/// `register_common_tools`. `press_key` / `type_string` now come from the
/// shared keyboard tier (`register_keyboard_tools`, registered in `app.rs`)
/// over the C64's `KeyboardTarget` impl. RULES.md #30.
pub fn register_c64_tools(registry: &mut ToolRegistry<C64Session>) {
    registry.register(Box::new(SaveDiskTool));
    registry.register(Box::new(SaveDisk9Tool));
    registry.register(Box::new(SaveTapeTool));
    registry.register(Box::new(SetPortDriveTool));
    registry.register(Box::new(SetScreenTool));
}

#[cfg(test)]
mod tests {
    use super::{SaveDiskTool, SaveTapeTool, SetPortDriveTool, SetScreenTool, register_c64_tools};
    use emu198x_runtime_commodore_c64::{
        C64Runtime, C64RuntimeKind, C64SessionQueryProvider, C128Model, Model,
    };
    use emu198x_shell::mcp::{JsonRpcId, JsonRpcRequest, Server, ServerInfo, Tool, ToolContent};
    use emu198x_shell::mcp_tools::register_tools_for;
    use emu198x_shell::{
        FamilyRuntime, FirmwareImage, FirmwareSet, HeadlessSession, MediaImage, MediaKind, MediaSet,
    };
    use serde_json::{Value, json};

    type C64Session = HeadlessSession<C64RuntimeKind, C64SessionQueryProvider>;

    fn stub_session() -> C64Session {
        let runtime = C64RuntimeKind::blank(Model::C64PalBreadbin.into());
        HeadlessSession::new_with_query_provider(runtime, 1, C64SessionQueryProvider)
    }

    /// A session whose runtime has a (stub) 1541 DOS ROM on device 8 — enough
    /// to exercise the port selector's success path without real firmware.
    fn stub_session_with_1541() -> C64Session {
        let runtime = C64Runtime::new(
            Model::C64PalBreadbin,
            vec![0; 0x2000],
            vec![0; 0x2000],
            vec![0; 0x1000],
            Some(vec![0xEA; 0x4000]),
        )
        .expect("stub ROMs (incl. a 1541 DOS ROM) construct a runtime");
        HeadlessSession::new_with_query_provider(
            C64RuntimeKind::C64(runtime),
            1,
            C64SessionQueryProvider,
        )
    }

    fn response_json(resp: &emu198x_shell::mcp::ToolResponse) -> Value {
        match &resp.content[0] {
            ToolContent::Text { text } => {
                serde_json::from_str(text).expect("tool response is JSON text")
            }
        }
    }

    #[test]
    fn registers_the_basic_authoring_tools() {
        let mut server: Server<C64Session> = Server::new(ServerInfo::new("emu198x-c64", "test"));
        let session = stub_session();
        register_tools_for(server.registry_mut(), &session);
        register_c64_tools(server.registry_mut());

        for name in [
            "load_basic_program",
            "press_key",
            "type_string",
            "save_disk",
            "save_disk9",
            "save_tape",
            "set_port_drive",
            "set_screen",
        ] {
            assert!(
                server.registry().get(name).is_some(),
                "C64 tool `{name}` was not registered"
            );
        }
    }

    #[test]
    fn disk_format_detection_and_extension_guard() {
        use super::{disk_image_format, reject_disk_extension_mismatch};

        assert_eq!(disk_image_format(b"GCR-1541\0\0\0\0"), "g64");
        assert_eq!(disk_image_format(&[0u8; 16]), "d64");

        // A matching or unknown extension is accepted; a contradicting disk
        // extension is rejected so a G64 surface is never mislabelled as .d64.
        assert!(reject_disk_extension_mismatch("save_disk", "work.d64", "d64").is_ok());
        assert!(reject_disk_extension_mismatch("save_disk", "work.g64", "g64").is_ok());
        assert!(reject_disk_extension_mismatch("save_disk", "work.bin", "g64").is_ok());
        assert!(reject_disk_extension_mismatch("save_disk", "work.d64", "g64").is_err());
        assert!(reject_disk_extension_mismatch("save_disk", "work.g64", "d64").is_err());
    }

    #[test]
    fn set_port_drive_tool_reports_the_default_layout() {
        let tool = SetPortDriveTool;
        let mut session = stub_session_with_1541();

        // Clearing device 8 empties the only occupied port; the returned map
        // shows every device null.
        let resp = tool
            .call(json!({"device": 8, "kind": "none"}), &mut session)
            .expect("clear device 8");
        let body = response_json(&resp);
        assert_eq!(body["device"], 8);
        assert!(body["drive"].is_null());
        assert!(body["ports"]["8"].is_null());
        assert!(body["ports"]["11"].is_null());

        // Putting the 1541 back on device 8 shows in the map.
        let resp = tool
            .call(json!({"device": 8, "kind": "1541"}), &mut session)
            .expect("restore the 1541 on device 8");
        assert_eq!(response_json(&resp)["ports"]["8"], "1541");
    }

    #[test]
    fn set_port_drive_tool_rejects_bad_input_and_missing_roms() {
        let tool = SetPortDriveTool;
        let mut session = stub_session_with_1541();

        // Out-of-range device.
        assert!(
            tool.call(json!({"device": 12, "kind": "none"}), &mut session)
                .is_err()
        );
        // Unknown model label.
        assert!(
            tool.call(json!({"device": 8, "kind": "9999"}), &mut session)
                .is_err()
        );
        // A model whose DOS ROM was never supplied (only the 1541 ROM exists).
        assert!(
            tool.call(json!({"device": 9, "kind": "1571"}), &mut session)
                .is_err()
        );
    }

    #[test]
    fn tools_list_exposes_the_capture_surface() {
        let mut server: Server<C64Session> = Server::new(ServerInfo::new("emu198x-c64", "test"));
        let mut session = stub_session();
        register_tools_for(server.registry_mut(), &session);
        register_c64_tools(server.registry_mut());

        let req = JsonRpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(JsonRpcId::Number(1)),
            method: "tools/list".to_string(),
            params: Some(json!({})),
        };
        let resp = server
            .handle(req, &mut session)
            .expect("tools/list request carries an id");
        let result = resp.result.expect("tools/list returns a result");
        let names: Vec<&str> = result
            .get("tools")
            .and_then(Value::as_array)
            .expect("tools array")
            .iter()
            .filter_map(|t| t.get("name").and_then(Value::as_str))
            .collect();

        for name in [
            "load_basic_program",
            "press_key",
            "type_string",
            "set_port_drive",
            "run_frames",
            "query",
            "save_screenshot",
            "reset",
            "wait_for_boot",
        ] {
            assert!(names.contains(&name), "tools/list missing `{name}`");
        }
    }

    #[test]
    fn set_screen_switches_a_c128_and_refuses_a_c64() {
        let tool = SetScreenTool;
        let runtime = C64RuntimeKind::blank(C128Model::C128Pal.into());
        let mut session =
            HeadlessSession::new_with_query_provider(runtime, 1, C64SessionQueryProvider);
        let resp = tool
            .call(json!({"columns": 80}), &mut session)
            .expect("80 columns");
        assert_eq!(response_json(&resp)["columns"], 80);
        assert!(session.machine().alternate_screen());
        tool.call(json!({"columns": 40}), &mut session)
            .expect("40 columns");
        assert!(!session.machine().alternate_screen());
        assert!(tool.call(json!({"columns": 132}), &mut session).is_err());

        let mut c64 = stub_session();
        assert!(tool.call(json!({"columns": 80}), &mut c64).is_err());
    }

    #[test]
    fn the_c64_only_tools_explain_themselves_on_a_c128() {
        let runtime = C64RuntimeKind::blank(C128Model::C128Pal.into());
        let mut session =
            HeadlessSession::new_with_query_provider(runtime, 1, C64SessionQueryProvider);
        let err = SaveTapeTool
            .call(json!({"path": "unused.tap"}), &mut session)
            .expect_err("no datasette");
        assert!(format!("{err:?}").contains("C128"), "{err:?}");
    }

    #[test]
    fn the_drive_tools_work_on_a_c128() {
        let images = [
            ("commodore-c128-kernal-rom", vec![0; 0x4000]),
            ("commodore-c128-basic-lo-rom", vec![0; 0x4000]),
            ("commodore-c128-basic-hi-rom", vec![0; 0x4000]),
            ("commodore-c128-character-rom", vec![0; 0x2000]),
            ("commodore-1541-dos-rom", vec![0xEA; 0x4000]),
        ];
        let mut firmware = FirmwareSet::new();
        for (id, bytes) in &images {
            firmware.push(FirmwareImage::new(*id, bytes));
        }
        let runtime = C64RuntimeKind::from_firmware(C128Model::C128Pal.into(), &firmware)
            .expect("made-up ROMs");
        let mut session =
            HeadlessSession::new_with_query_provider(runtime, 1, C64SessionQueryProvider);
        let resp = SetPortDriveTool
            .call(json!({"device": 10, "kind": "1541"}), &mut session)
            .expect("a second 1541");
        assert_eq!(response_json(&resp)["ports"]["8"], "1541");
        assert_eq!(response_json(&resp)["ports"]["10"], "1541");

        let path = std::env::temp_dir().join(format!("c128-disk-{}.d64", std::process::id()));
        let arguments = json!({"path": path});
        assert!(
            SaveDiskTool.call(arguments.clone(), &mut session).is_err(),
            "no disk yet"
        );
        let disk = vec![0; 174_848];
        let mut media = MediaSet::new();
        media.push(MediaImage::new("drive-8", MediaKind::Disk, &disk).writable(true));
        session.load_media(&media).expect("insert");
        SaveDiskTool
            .call(arguments, &mut session)
            .expect("the disk is written");
        let saved = std::fs::read(&path).expect("the file");
        std::fs::remove_file(&path).expect("tidy up");
        assert_eq!(saved.len(), disk.len());
    }
}
