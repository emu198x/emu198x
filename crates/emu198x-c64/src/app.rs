//! The Commodore 64 family as a [`MachineApp`]: its flags, firmware
//! resolution, runtime construction, and MCP tool set. The family is the four
//! C64 models and the C128, held as a [`C64RuntimeKind`] so one
//! session can start on any of them and `set_machine` can swap between them.
//!
//! Script mode is the bespoke runner in `script.rs`, reached through
//! [`MachineApp::run_script`]: its report carries boot detection, printed
//! queries, screen text and traces that the shared loop has no shape for.
//! MCP mode is the launcher's default server with the C64 tools registered
//! on top. Windowed mode builds its runtime here — firmware, snapshot,
//! expansions, media, autoload, program import — and `ui.rs` supplies the
//! window.

use std::fs;
use std::path::{Path, PathBuf};

use emu198x_runtime_commodore_c64::{
    AsC64Runtime, C64FamilyMachine, C64FamilyRuntime, C64RuntimeKind, C64SessionQueryProvider,
    C64Variant, C128_TAPE_AUTOLOAD_BOOT_FRAMES, DEFAULT_DISK_AUTOLOAD_SLOT,
    DEFAULT_DISK_AUTOLOAD_WAIT_FRAMES, DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES,
    DEFAULT_TAPE_AUTOLOAD_SLOT, DEFAULT_TAPE_AUTOLOAD_WAIT_FRAMES, Model, UserPortJoysticks,
    autoload_basic_disk, autoload_basic_disk_and_run, autoload_basic_tape,
    file_loader::load_host_file,
};
use emu198x_shell::launch::{Args, CommonCli, LaunchError, MachineApp};
use emu198x_shell::mcp::ToolRegistry;
use emu198x_shell::mcp_tools::register_tools_for;
use emu198x_shell::{
    BootArtifacts, ControlCommand, FamilyRuntime, FirmwareImage, FirmwareOverrides, FirmwareSet,
    HeadlessSession, HostIo, MachineCore, MachineError, MediaImage, MediaKind, MediaSet,
    MediaTransportAction, MediaTransportCommand, NullAudioSink, NullFrameSink, NullTraceSink,
    boot_machine, read_firmware, read_media_asset, read_program_asset,
};
use serde_json::{Map, Value};

use crate::mcp_tools::register_c64_tools;

pub(crate) const KERNAL_ID: &str = "commodore-c64-kernal-rom";
pub(crate) const BASIC_ID: &str = "commodore-c64-basic-rom";
pub(crate) const CHARACTER_ID: &str = "commodore-c64-character-rom";
pub(crate) const C128_KERNAL_ID: &str = "commodore-c128-kernal-rom";
pub(crate) const C128_CHARACTER_ID: &str = "commodore-c128-character-rom";
pub(crate) const DEFAULT_IMPORT_BOOT_FRAMES: u32 = 200;
pub(crate) const DEFAULT_TRACE_LIMIT: usize = 512;
pub(crate) const DEFAULT_TAPE_SLOT: &str = "tape-1";
pub(crate) const DEFAULT_DISK_SLOT: &str = "drive-8";
pub(crate) const CARTRIDGE_SLOT: &str = "cartridge-1";
/// The function ROM socket inside a C128.
pub(crate) const INTERNAL_ROM_SLOT: &str = "internal-rom";

/// Baud the emulated modem answers at unless `--esp-at-baud` says otherwise.
///
/// A user-port modem is whatever rate the two ends agree on, and clients differ:
/// the Rachel C64 client bit-bangs 2400, its VIC-20 sibling 9600. Guessing wrong
/// does not fail loudly — the line simply decodes as garbage.
const ESP_AT_DEFAULT_BAUD: u64 = 9600;

/// RUBP's fixed frame size, which the bridge reassembles TCP reads into.
const ESP_AT_FRAME_SIZE: usize = 64;

#[derive(Debug)]
pub(crate) struct LoadedFirmware {
    pub(crate) id: &'static str,
    pub(crate) bytes: Vec<u8>,
}

#[derive(Debug)]
pub(crate) struct LoadedProgram {
    pub(crate) name: String,
    pub(crate) bytes: Vec<u8>,
}

/// What is plugged into the two controller ports.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Controllers {
    /// A joystick in each.
    #[default]
    Joysticks,
    /// A pair of paddles in each, the first turned by the mouse.
    Paddles,
}

/// The machine configuration the flags build up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct C64 {
    pub model: C64Variant,
    /// Hold the C128's 40/80 key down from power-on and show the VDC's
    /// 80-column screen.
    pub eighty_column: bool,
    /// Hold the C128's Commodore key down at power-on and at each reset, so
    /// that its ROMs start C64 mode.
    pub c64_mode: bool,
    pub rom_dir: Option<PathBuf>,
    pub kernal: Option<PathBuf>,
    pub basic: Option<PathBuf>,
    pub chargen: Option<PathBuf>,
    pub load: Option<PathBuf>,
    pub disk: Option<PathBuf>,
    /// Let the machine write to `--disk` in memory. The window does; it can
    /// export the result. The file is never changed.
    pub disk_writable: bool,
    pub tape: Option<PathBuf>,
    /// `--cart PATH`: a cartridge to start with.
    pub cart: Option<PathBuf>,
    /// `--function-rom PATH`: a ROM for the C128's internal socket.
    pub function_rom: Option<PathBuf>,
    pub autoload_disk: bool,
    pub autoload_run: bool,
    pub autoload_tape: bool,
    pub start_tape: bool,
    /// Open the window with the tape fast-forwarding. The real load runs,
    /// without waiting between frames.
    pub turbo_tape: bool,
    pub georam_kb: Option<usize>,
    pub reu_kb: Option<usize>,
    /// The CMD ROM image for a SuperCPU, which fits the board.
    pub supercpu_rom: Option<PathBuf>,
    /// SuperRAM for the SuperCPU, in megabytes.
    pub superram_mb: Option<usize>,
    pub mouse_1351_port: Option<u8>,
    /// `--input`: what the window's mouse and gamepads stand in for.
    pub controllers: Controllers,
    /// The adapter for joysticks 3 and 4 in the user port.
    pub user_port_joysticks: Option<UserPortJoysticks>,
    pub esp_at_tcp: bool,
    pub esp_at_baud: Option<u64>,
    pub ultimate_net: bool,
    pub load_snapshot: Option<PathBuf>,
    pub save_snapshot: Option<PathBuf>,
    pub wait_for_boot: Option<u32>,
    pub wait_for_tape_stop: Option<u32>,
    pub print_queries: Vec<String>,
    pub print_screen_text: bool,
    pub trace_vic_colours: bool,
    pub trace_drive_rom_window: Option<(u16, u16)>,
    pub trace_limit: usize,
}

impl Default for C64 {
    fn default() -> Self {
        Self {
            model: C64Variant::C64(Model::C64PalBreadbin),
            eighty_column: false,
            c64_mode: false,
            rom_dir: None,
            kernal: None,
            basic: None,
            chargen: None,
            load: None,
            disk: None,
            disk_writable: false,
            tape: None,
            cart: None,
            function_rom: None,
            autoload_disk: false,
            autoload_run: false,
            autoload_tape: false,
            start_tape: false,
            turbo_tape: false,
            georam_kb: None,
            reu_kb: None,
            supercpu_rom: None,
            superram_mb: None,
            mouse_1351_port: None,
            controllers: Controllers::default(),
            user_port_joysticks: None,
            esp_at_tcp: false,
            esp_at_baud: None,
            ultimate_net: false,
            load_snapshot: None,
            save_snapshot: None,
            wait_for_boot: None,
            wait_for_tape_stop: None,
            print_queries: Vec::new(),
            print_screen_text: false,
            trace_vic_colours: false,
            trace_drive_rom_window: None,
            trace_limit: DEFAULT_TRACE_LIMIT,
        }
    }
}

impl MachineApp for C64 {
    type Runtime = C64RuntimeKind;
    type Query = C64SessionQueryProvider;

    const BIN_NAME: &'static str = "emu198x-c64";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");
    /// Headless-only flags; their presence routes to script mode, so
    /// `--wait-for-boot 200 --print-query boot.reason` runs without an
    /// explicit `--headless`. Media, autoload, snapshot-restore and hardware
    /// flags are shared with the window and do not.
    const SCRIPT_FLAGS: &'static [&'static str] = &[
        "--save-snapshot",
        "--print-query",
        "--print-screen-text",
        "--trace-drive-rom",
        "--trace-limit",
        "--trace-vic-colours",
        "--wait-for-boot",
        "--wait-for-tape-stop",
    ];
    const MACHINE_OPTIONS: &'static str =
        "    --rom-dir DIR        directory containing Commodore ROM images; default
                         EMU198X_C64_ROM_DIR, ~/.emu198x/roms/commodore-c64, or
                         ~/.emu198x/roms/c64, holding a MAME set zip, TOSEC
                         files, or kernal.rom, basic.rom, chargen.rom and the
                         optional 1541/1571/1581 DOS ROMs.
                         A C128 reads VICE's C128 ROMs (kernal-318020-05.bin,
                         basiclo-318018-04.bin, basichi-318019-04.bin,
                         chargen-390059-01.bin) there, from a c128/ inside it,
                         or from a commodore-c128/ next to it, and the same
                         drives' DOS ROMs as a C64. Its drive-8 is a 1571, or a
                         1541 without the 1571's ROM. With the C64's own BASIC
                         and KERNAL it has C64 mode too
    --kernal PATH        override KERNAL ROM path
    --basic PATH         override BASIC ROM path (C64 only)
    --chargen PATH       override character ROM path
    --model MODEL        pal, ntsc, c64c-pal, c64c-ntsc, c128-pal, or c128-ntsc
                         [default: pal] (c64c models fit the MOS 8580 SID;
                         breadbins the 6581)
    --80-column          C128: hold the 40/80 key down from power-on, so BASIC
                         comes up on the VDC, and show the 80-column screen
    --c64-mode           C128: hold the Commodore key down at power-on and at
                         each reset, so the machine starts in C64 mode. Needs
                         the C64's BASIC and KERNAL ROMs; GO64 does too
    --load PATH          import a program after boot: .prg, .bas, .t64, .d64,
                         or .p00 (PC64 container)
    --disk PATH          insert one D64 image into drive-8 at startup
    --tape PATH          insert one TAP image into datasette slot at startup
    --cart PATH          start with this cartridge (.crt) plugged in. A C128
                         goes to C64 mode for a C64 one, and takes its own too,
                         as .crt or as the bare ROM
    --function-rom PATH  C128: fit this bare 16 or 32 KB ROM in the socket inside
                         the machine
    --autoload-disk      wait for READY. and type LOAD\"*\",8,1 for drive-8
                         (C64 only; a C128 starts a boot disk by itself)
    --autoload-run       after --autoload-disk loads, wait for it and type RUN
    --autoload-tape      wait for READY., load and run the first program on the
                         tape, and start tape-1
    --start-tape         start the inserted tape immediately at startup
    --turbo-tape         in the window, run without waiting while a tape plays;
                         Cmd/Ctrl+Shift+F turns it off. Headless always does
    --georam KB          attach a GeoRAM RAM expansion (512, 1024, or 2048 KiB)
    --reu KB             attach a 17xx REU RAM expansion (128, 256, or 512 KiB).
                         C128 BASIC uses it with STASH, FETCH and SWAP
    --supercpu PATH      fit a CMD SuperCPU, booting from the CMD ROM at PATH
    --superram MB        SuperRAM on the SuperCPU (0, 1, 4, 8 or 16) [default: 0]
    --mouse-1351 PORT    plug a 1351 proportional mouse into control port 1 or 2
    --input NAME         joysticks or paddles, what is in the two control ports
                         of a C64 or C128 [default: joysticks]
    --user-port-joysticks ADAPTER
                         plug an adapter for joysticks 3 and 4 into the user
                         port: protovision, hitmen (Digital Excess/Hitmen),
                         kingsoft (Bug Bomber) or starbyte (Tie Break). The
                         game must support the one you choose
    --esp-at-tcp         plug a WiFi modem into the user port; dialling opens a
                         real TCP connection (64-byte frame reassembly). Speaks
                         both ESP-AT (AT+CIPSTART) and Hayes (ATD), latching
                         whichever the client uses first
    --esp-at-baud N      user-port line rate [default: 9600]
    --ultimate-net       fit an Ultimate Command Interface, giving the machine
                         the buffered network device a 1541 Ultimate-II or
                         Ultimate 64 provides. Preferred over --esp-at-tcp: no
                         line rate, no framing
    --load-snapshot PATH restore a runtime snapshot before starting
    --save-snapshot PATH write a runtime snapshot after running (headless)
    --wait-for-boot N    run up to N frames until boot.detected is true (headless)
    --wait-for-tape-stop N
                         run up to N frames until c64.tape.playing has started
                         and then stops (headless)
    --print-query PATH   resolve one query path after running (repeatable, headless)
    --print-screen-text  print decoded screen-text lines after running (headless)
    --trace-vic-colours  trace D020/D021 changes during autoload and the --frames
                         run (headless)
    --trace-drive-rom S E
                         trace a 1541's ROM activity on drive-8 for the inclusive
                         hex window S..E during autoload and the --frames run (headless)
    --trace-limit N      maximum traced events to retain [default: 512] (headless)";
    const CONTROLS: &'static str = "    Close window    quit (or use the platform Quit shortcut)
    Cmd/Ctrl+T           start / stop tape
    Cmd/Ctrl+Shift+F     toggle tape turbo
    Cmd/Ctrl+Shift+R     hard reset
    Cmd/Ctrl+P           pause / resume
    Cmd/Ctrl+S / +L      quick save / load state
    Page Up              toggle arrow/space joystick mode for gameport 2
    Arrow keys           C64 cursor keys
    Arrow keys + Space   joystick gameport 2 when Page Up mode is enabled
    F1-F8                C64 function keys
    Alt / Command        Commodore key
    Tab                  Run/Stop
    F12                  RESTORE
    Gamepads             the first used is gameport 2, the second gameport 1
    Paddles (with --input paddles)
      Mouse              paddle 1: left and right across the picture turn it,
                         the left button is its button
      Gamepads           paddles 1 to 4 in order: left stick, and any face
                         button. 1 and 2 are in control port 1, 3 and 4 in
                         port 2
    Page Down            C128: show the 40- or the 80-column screen
    Escape, number pad   C128: the same keys
    F9 / F10 / F11       C128: TAB, HELP, and CAPS LOCK on or off
    Right Alt            C128: ALT
    Pause / Insert       C128: NO SCROLL and LINE FEED
    Machine menu         switch between the C64 models and the C128 live";

    fn firmware_help() -> String {
        emu198x_shell::firmware_help::<Self::Runtime>()
    }

    fn parse_flag(&mut self, flag: &str, args: &mut Args) -> Result<bool, LaunchError> {
        match flag {
            "--rom-dir" => self.rom_dir = Some(args.path(flag)?),
            "--kernal" => self.kernal = Some(args.path(flag)?),
            "--basic" => self.basic = Some(args.path(flag)?),
            "--chargen" => self.chargen = Some(args.path(flag)?),
            "--model" => {
                let value = args.value(flag)?;
                self.model = C64Variant::from_variant_id(&value)
                    .ok_or_else(|| LaunchError::Usage(MODEL_USAGE.to_owned()))?;
            }
            "--80-column" => self.eighty_column = true,
            "--c64-mode" => self.c64_mode = true,
            "--load" => self.load = Some(args.path(flag)?),
            "--disk" => self.disk = Some(args.path(flag)?),
            "--tape" => self.tape = Some(args.path(flag)?),
            "--cart" | "--cartridge" => self.cart = Some(args.path(flag)?),
            "--function-rom" => self.function_rom = Some(args.path(flag)?),
            "--autoload-disk" => self.autoload_disk = true,
            "--autoload-run" => self.autoload_run = true,
            "--autoload-tape" => self.autoload_tape = true,
            "--start-tape" => self.start_tape = true,
            "--turbo-tape" => self.turbo_tape = true,
            "--georam" => self.georam_kb = Some(parse_georam_size(&args.value(flag)?)?),
            "--reu" => self.reu_kb = Some(parse_reu_size(&args.value(flag)?)?),
            "--supercpu" => self.supercpu_rom = Some(args.path(flag)?),
            "--superram" => self.superram_mb = Some(parse_superram_size(&args.value(flag)?)?),
            "--mouse-1351" => self.mouse_1351_port = Some(parse_mouse_port(&args.value(flag)?)?),
            "--input" => {
                self.controllers = match args.value(flag)?.as_str() {
                    "joysticks" => Controllers::Joysticks,
                    "paddles" => Controllers::Paddles,
                    other => {
                        return Err(LaunchError::Usage(format!(
                            "--input expects joysticks|paddles, got {other}"
                        )));
                    }
                };
            }
            "--user-port-joysticks" => {
                self.user_port_joysticks = Some(parse_user_port_joysticks(&args.value(flag)?)?);
            }
            "--esp-at-tcp" => self.esp_at_tcp = true,
            "--esp-at-baud" => self.esp_at_baud = Some(args.parse(flag, "a positive integer")?),
            "--ultimate-net" => self.ultimate_net = true,
            "--load-snapshot" => self.load_snapshot = Some(args.path(flag)?),
            "--save-snapshot" => self.save_snapshot = Some(args.path(flag)?),
            "--wait-for-boot" => {
                self.wait_for_boot = Some(args.parse(flag, "a non-negative integer")?);
            }
            "--wait-for-tape-stop" => {
                self.wait_for_tape_stop = Some(args.parse(flag, "a non-negative integer")?);
            }
            "--print-query" => self.print_queries.push(args.value(flag)?),
            "--print-screen-text" => self.print_screen_text = true,
            "--trace-vic-colours" => self.trace_vic_colours = true,
            "--trace-drive-rom" => {
                let start = parse_hex_u16(&args.value(flag)?).ok_or_else(|| {
                    LaunchError::Usage(
                        "--trace-drive-rom start must be a hexadecimal address".to_owned(),
                    )
                })?;
                let end = parse_hex_u16(&args.value(flag)?).ok_or_else(|| {
                    LaunchError::Usage(
                        "--trace-drive-rom end must be a hexadecimal address".to_owned(),
                    )
                })?;
                if start > end {
                    return Err(LaunchError::Usage(
                        "--trace-drive-rom start must be <= end".to_owned(),
                    ));
                }
                self.trace_drive_rom_window = Some((start, end));
            }
            "--trace-limit" => {
                self.trace_limit = args.parse(flag, "a non-negative integer")?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn frame_ticks(&self) -> u64 {
        u64::from(self.model.timing().cycles_per_frame)
    }

    fn query_provider(&self) -> C64SessionQueryProvider {
        C64SessionQueryProvider
    }

    /// The runtime for the window: booted, media inserted, and the autoload
    /// or program import already run so the machine is at the state the
    /// flags asked for when the window opens. Script mode does not use this;
    /// [`run_script`](Self::run_script) boots through [`Self::boot_runtime`]
    /// and drives the media workflow itself so its frames are observable.
    fn build_runtime(&self) -> Result<C64RuntimeKind, LaunchError> {
        self.check_media_flags()?;
        if (self.autoload_tape || self.start_tape) && self.tape.is_none() {
            return Err(LaunchError::Run(
                "--autoload-tape and --start-tape require --tape PATH".to_owned(),
            ));
        }

        // A temporary session is used for media load/autoload (reusing the
        // shared helpers), then unwrapped into the bare runtime the harness
        // drives.
        let machine = self.boot_runtime()?;
        let mut session = HeadlessSession::new_with_query_provider(
            machine,
            self.frame_ticks(),
            C64SessionQueryProvider,
        );
        self.insert_media(&mut session)?;

        if self.autoload_tape {
            autoload_basic_tape(
                &mut session,
                DEFAULT_TAPE_AUTOLOAD_SLOT,
                self.tape_boot_frames(),
                DEFAULT_TAPE_AUTOLOAD_WAIT_FRAMES,
            )
            .map_err(|err| format!("tape autoload failed: {err}"))?;
        } else if self.autoload_disk {
            let autoload = if self.autoload_run {
                autoload_basic_disk_and_run
            } else {
                autoload_basic_disk
            };
            autoload(
                &mut session,
                DEFAULT_DISK_AUTOLOAD_SLOT,
                DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES,
                DEFAULT_DISK_AUTOLOAD_WAIT_FRAMES,
            )
            .map_err(|err| format!("disk autoload failed: {err}"))?;
        } else if self.start_tape {
            session
                .command(&ControlCommand::MediaTransport(MediaTransportCommand::new(
                    DEFAULT_TAPE_AUTOLOAD_SLOT,
                    MediaTransportAction::Start,
                )))
                .map_err(|err| format!("failed to start tape transport: {err}"))?;
        }

        if let Some(message) = self.import_startup_program(&mut session)? {
            println!("{message}");
        }

        Ok(session.into_machine())
    }

    /// The boot ROMs are firmware, not loadable media, so they must be
    /// present at startup — the same way the Spectrum and Amiga MCP servers
    /// resolve their ROMs. A client (or Claude) then drives the session to
    /// debug it; media named on the command line is loaded by the launcher.
    fn build_mcp_runtime(&self) -> Result<C64RuntimeKind, LaunchError> {
        let machine = self.boot_runtime()?;
        if self.load.is_none() {
            return Ok(machine);
        }
        let mut session = HeadlessSession::new_with_query_provider(
            machine,
            self.frame_ticks(),
            C64SessionQueryProvider,
        );
        if let Some(message) = self.import_startup_program(&mut session)? {
            // stdout belongs to MCP's JSON-RPC transport.
            eprintln!("{message}");
        }
        Ok(session.into_machine())
    }

    /// The C64's report is built by `script::run`, which
    /// [`run_script`](Self::run_script) calls; the shared loop and this hook
    /// never run for this machine.
    fn report(&self, _runtime: &C64RuntimeKind, _report: &mut Map<String, Value>) {}

    fn run_script(&self, common: &CommonCli, _raw_args: &[String]) -> Result<(), LaunchError> {
        crate::script::run(self, common)
    }

    fn register_mcp_tools(
        &self,
        registry: &mut ToolRegistry<HeadlessSession<C64RuntimeKind, C64SessionQueryProvider>>,
        session: &HeadlessSession<C64RuntimeKind, C64SessionQueryProvider>,
    ) {
        register_tools_for(registry, session);
        register_c64_tools(registry);
    }
}

impl C64 {
    /// The media flags that contradict each other in every mode.
    pub(crate) fn check_media_flags(&self) -> Result<(), LaunchError> {
        if self.model.is_c128() && self.autoload_disk {
            return Err(LaunchError::Run(
                "--autoload-disk types a C64 command; on a C128, use --disk and then type \
                 DLOAD and RUN, or insert a disk that starts by itself"
                    .to_owned(),
            ));
        }
        if self.autoload_disk && self.autoload_tape {
            return Err(LaunchError::Run(
                "--autoload-disk conflicts with --autoload-tape".to_owned(),
            ));
        }
        if self.autoload_run && !self.autoload_disk {
            return Err(LaunchError::Run(
                "--autoload-run requires --autoload-disk".to_owned(),
            ));
        }
        if self.autoload_tape && self.start_tape {
            return Err(LaunchError::Run(
                "--autoload-tape conflicts with --start-tape".to_owned(),
            ));
        }
        Ok(())
    }

    /// Controllers that can't all be used at once. Paddles fill both control
    /// ports, and take the host's mouse and its first four gamepads.
    fn check_controller_flags(&self) -> Result<(), LaunchError> {
        if self.controllers != Controllers::Paddles {
            return Ok(());
        }
        if self.mouse_1351_port.is_some() {
            return Err(LaunchError::Usage(
                "--input paddles and --mouse-1351 both need the mouse and a control port"
                    .to_owned(),
            ));
        }
        if self.user_port_joysticks.is_some() {
            return Err(LaunchError::Usage(
                "--input paddles leaves no gamepads for --user-port-joysticks".to_owned(),
            ));
        }
        Ok(())
    }

    fn import_startup_program(
        &self,
        session: &mut HeadlessSession<C64RuntimeKind, C64SessionQueryProvider>,
    ) -> Result<Option<String>, LaunchError> {
        let Some(path) = &self.load else {
            return Ok(None);
        };
        let _ = session
            .wait_for_boot(DEFAULT_IMPORT_BOOT_FRAMES)
            .map_err(|err| format!("wait for boot failed: {err}"))?;
        let loaded = load_program_bytes(path)?;
        import_program(session.machine_mut(), &loaded.name, &loaded.bytes)
            .map(Some)
            .map_err(Into::into)
    }

    /// Plug in the RAM expansions the flags ask for, which fit either machine.
    fn attach_expansion_ram<M: C64FamilyMachine>(&self, runtime: &mut C64FamilyRuntime<M>) {
        if let Some(kb) = self.georam_kb {
            runtime.set_georam(Some(kb));
        }
        if let Some(kb) = self.reu_kb {
            runtime.set_reu(Some(kb));
        }
    }

    /// Boot the chosen model from the resolved firmware (or the snapshot
    /// named by `--load-snapshot`) and fit the hardware the flags ask for:
    /// RAM expansions and the 1351 mouse; on a C64, the user-port devices; on
    /// a C128, the 40/80 key.
    pub(crate) fn boot_runtime(&self) -> Result<C64RuntimeKind, LaunchError> {
        self.check_controller_flags()?;
        if self.eighty_column && !self.model.is_c128() {
            return Err(LaunchError::Run(
                "--80-column needs a C128 model (--model c128-pal or c128-ntsc)".to_owned(),
            ));
        }
        if self.c64_mode && !self.model.is_c128() {
            return Err(LaunchError::Run(
                "--c64-mode needs a C128 model (--model c128-pal or c128-ntsc)".to_owned(),
            ));
        }
        if self.c64_mode && self.load_snapshot.is_some() {
            return Err(LaunchError::Run(
                "--c64-mode starts the machine, so it can't be used with --load-snapshot"
                    .to_owned(),
            ));
        }
        if self.function_rom.is_some() && !matches!(self.model, C64Variant::C128(_)) {
            return Err(LaunchError::Run(
                "--function-rom needs a C128 model (--model c128-pal or c128-ntsc)".to_owned(),
            ));
        }
        if self.function_rom.is_some() && self.load_snapshot.is_some() {
            return Err(LaunchError::Run(
                "--function-rom starts the machine, so it can't be used with --load-snapshot, \
                 whose snapshot holds the ROM that was fitted"
                    .to_owned(),
            ));
        }
        if self.cart.is_some() && self.load_snapshot.is_some() {
            return Err(LaunchError::Run(
                "--cart starts the machine, so it can't be used with --load-snapshot, whose \
                 snapshot holds the cartridge that was in"
                    .to_owned(),
            ));
        }
        let firmware_storage = self.load_firmware_bytes()?;
        let mut firmware = FirmwareSet::new();
        for image in &firmware_storage {
            firmware.push(FirmwareImage::new(image.id, &image.bytes));
        }

        let snapshot_bytes = match &self.load_snapshot {
            Some(path) => Some(
                fs::read(path)
                    .map_err(|err| format!("failed to read {}: {err}", path.display()))?,
            ),
            None => None,
        };

        let model = self.model;
        let mut machine = boot_machine(
            &BootArtifacts {
                firmware,
                snapshot: snapshot_bytes.as_deref(),
            },
            |firmware| C64RuntimeKind::from_firmware(model, firmware),
            || C64RuntimeKind::blank(model),
        )
        .map_err(|err| format!("boot failed: {err}"))?;

        // Before the machine first runs, which is when it looks for them.
        for (path, slot, what) in [
            (&self.cart, CARTRIDGE_SLOT, "cartridge"),
            (&self.function_rom, INTERNAL_ROM_SLOT, "function ROM"),
        ] {
            let Some(path) = path else {
                continue;
            };
            let loaded = read_media_asset(path, MediaKind::Cartridge)
                .map_err(|err| format!("failed to load {what} {}: {err}", path.display()))?;
            let mut media = MediaSet::new();
            media.push(MediaImage::new(slot, MediaKind::Cartridge, &loaded.bytes));
            machine
                .load_media(&media)
                .map_err(|err| format!("{what} load failed: {err}"))?;
        }

        if self.eighty_column {
            // The KERNAL reads the key once, at reset, so it is held from
            // power-on; the window shows the screen BASIC will use.
            machine.set_80_column_key(true);
            machine.set_alternate_screen(true);
        }

        if self.c64_mode {
            start_in_c64_mode(&mut machine).map_err(|err| format!("boot failed: {err}"))?;
        }

        // Attach expansions only when requested, so a snapshot that restored its
        // own expansion RAM is left intact when the flag is absent.
        match &mut machine {
            C64RuntimeKind::C64(rt) => self.attach_expansion_ram(rt),
            C64RuntimeKind::C128(rt) => self.attach_expansion_ram(rt),
        }

        let wants_c64_hardware = self.supercpu_rom.is_some()
            || self.user_port_joysticks.is_some()
            || self.esp_at_tcp
            || self.ultimate_net;
        if let Some(port) = self.mouse_1351_port {
            plug_in_mouse(&mut machine, port);
        }
        let Some(c64) = machine.as_c64_mut() else {
            if wants_c64_hardware {
                return Err(LaunchError::Run(
                    "--supercpu, --user-port-joysticks, --esp-at-tcp and --ultimate-net \
                     fit C64 hardware the C128 does not model yet"
                        .to_owned(),
                ));
            }
            return Ok(machine);
        };

        if self.superram_mb.is_some() && self.supercpu_rom.is_none() {
            return Err(LaunchError::Usage(
                "--superram needs a SuperCPU fitted with --supercpu".to_owned(),
            ));
        }
        if let Some(path) = &self.supercpu_rom {
            let rom = std::fs::read(path)
                .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
            let superram = self.superram_mb.unwrap_or(0) * 1024 * 1024;
            c64.set_supercpu(Some((rom, superram)))
                .map_err(|err| LaunchError::Run(format!("invalid --supercpu: {err}")))?;
        }
        if let Some(adapter) = self.user_port_joysticks {
            if self.esp_at_tcp {
                return Err(LaunchError::Usage(
                    "--user-port-joysticks and --esp-at-tcp both need the user port".to_owned(),
                ));
            }
            c64.set_user_port_joysticks(Some(adapter));
        }

        if self.esp_at_tcp {
            // The modem keeps real baud time while the C64's phi2 clock differs by
            // region, so the bit period is a cycle count rather than a constant.
            let cpu_hz = self.model.timing().cpu_hz;
            let baud = self.esp_at_baud.unwrap_or(ESP_AT_DEFAULT_BAUD);
            if baud == 0 {
                return Err(LaunchError::Run(
                    "--esp-at-baud must be greater than zero".to_owned(),
                ));
            }
            let cycles_per_bit = u32::try_from(cpu_hz / baud)
                .map_err(|_| "modem bit period does not fit in a cycle count".to_owned())?;
            c64.attach_esp_at_tcp_bridge(cycles_per_bit, ESP_AT_FRAME_SIZE);
        }
        if self.ultimate_net {
            c64.attach_ultimate_uci();
        }

        Ok(machine)
    }

    /// How long `--autoload-tape` waits for the machine to start.
    pub(crate) fn tape_boot_frames(&self) -> u32 {
        if self.model.is_c128() {
            C128_TAPE_AUTOLOAD_BOOT_FRAMES
        } else {
            DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES
        }
    }

    /// Insert the `--tape` and `--disk` images into their slots.
    pub(crate) fn insert_media(
        &self,
        session: &mut HeadlessSession<C64RuntimeKind, C64SessionQueryProvider>,
    ) -> Result<(), LaunchError> {
        if let Some(path) = &self.tape {
            let loaded = read_media_asset(path, MediaKind::Tape)
                .map_err(|err| format!("failed to load tape asset {}: {err}", path.display()))?;
            let mut media = MediaSet::new();
            media.push(MediaImage::new(
                DEFAULT_TAPE_SLOT,
                MediaKind::Tape,
                &loaded.bytes,
            ));
            session
                .load_media(&media)
                .map_err(|err| format!("tape load failed: {err}"))?;
        }

        if let Some(path) = &self.disk {
            let loaded = read_media_asset(path, MediaKind::Disk)
                .map_err(|err| format!("failed to load disk asset {}: {err}", path.display()))?;
            let mut media = MediaSet::new();
            media.push(
                MediaImage::new(DEFAULT_DISK_SLOT, MediaKind::Disk, &loaded.bytes)
                    .writable(self.disk_writable),
            );
            session
                .load_media(&media)
                .map_err(|err| format!("disk load failed: {err}"))?;
        }
        Ok(())
    }

    /// What the firmware flags add to the convention: `--rom-dir` as the
    /// directory, and `--kernal` / `--basic` / `--chargen` pinning one ROM
    /// each. The drive DOS ROMs have no flag; they live beside the others.
    /// On a C128, `--kernal` and `--chargen` pin its own ROMs; its two BASIC
    /// halves come from the directory.
    pub(crate) fn firmware_overrides(&self) -> FirmwareOverrides {
        let mut overrides = FirmwareOverrides {
            dir: self.rom_dir.clone(),
            ..FirmwareOverrides::none()
        };
        let pins = if self.model.is_c128() {
            [
                (C128_KERNAL_ID, &self.kernal),
                (C128_CHARACTER_ID, &self.chargen),
            ]
            .to_vec()
        } else {
            [
                (KERNAL_ID, &self.kernal),
                (BASIC_ID, &self.basic),
                (CHARACTER_ID, &self.chargen),
            ]
            .to_vec()
        };
        for (id, path) in pins {
            if let Some(path) = path {
                overrides.pin(id, path.clone());
            }
        }
        overrides
    }

    /// Every ROM the model boots, read from the conventional directory with
    /// the flags' pins applied. A snapshot boot needs no firmware, so when
    /// `--load-snapshot` is given and nothing resolves, the bundle is empty
    /// and the machine restores from the snapshot alone.
    pub(crate) fn load_firmware_bytes(&self) -> Result<Vec<LoadedFirmware>, LaunchError> {
        if self.model.is_c128() && self.basic.is_some() {
            return Err(LaunchError::Run(
                "--basic pins the C64 BASIC ROM; a C128's two BASIC halves come from --rom-dir"
                    .to_owned(),
            ));
        }
        let overrides = self.firmware_overrides();
        let images = match read_firmware::<C64RuntimeKind>(self.model, &overrides) {
            Ok(images) => images,
            Err(
                emu198x_shell::FirmwareResolveError::NoRomDir { .. }
                | emu198x_shell::FirmwareResolveError::HomeUnset
                | emu198x_shell::FirmwareResolveError::Missing { .. },
            ) if self.load_snapshot.is_some() && overrides == FirmwareOverrides::none() => {
                return Ok(Vec::new());
            }
            Err(err) => return Err(LaunchError::Run(err.to_string())),
        };
        Ok(images
            .into_iter()
            .map(|(id, bytes)| LoadedFirmware { id, bytes })
            .collect())
    }
}

/// How long the Commodore key is held if the ROMs never look at it.
const COMMODORE_KEY_FRAMES: u32 = 50;

/// Hold a C128's Commodore key down from power-on or a reset until its ROMs
/// have gone to C64 mode, then let go.
pub(crate) fn start_in_c64_mode(runtime: &mut C64RuntimeKind) -> Result<(), MachineError> {
    hold_commodore_key(runtime, true);
    for _ in 0..COMMODORE_KEY_FRAMES {
        if runtime
            .as_c128()
            .is_none_or(|c128| c128.machine().c64_mode().active())
        {
            break;
        }
        runtime.run_frame(&mut HostIo {
            input_events: &[],
            frame_sink: &mut NullFrameSink,
            audio_sink: &mut NullAudioSink,
            trace_sink: &mut NullTraceSink,
        })?;
    }
    hold_commodore_key(runtime, false);
    Ok(())
}

/// Press or let go of a C128's Commodore key. A C64's is left alone.
pub(crate) fn hold_commodore_key(runtime: &mut C64RuntimeKind, down: bool) {
    if let Some(c128) = runtime.as_c128_mut() {
        c128.machine_mut().keyboard_mut().set_key(7, 5, down);
    }
}

/// The `--model` usage line.
const MODEL_USAGE: &str = "--model expects pal, ntsc, c64c-pal, c64c-ntsc, c128-pal, or c128-ntsc";

/// Import a host program for `--load`. A C64 takes every format
/// [`load_host_file`] knows; a C128 takes a `.prg`, which loads to the
/// address in its header (BASIC 7.0 programs at `$1C01`), since the other
/// formats are tokenised or laid out for the C64's BASIC V2 at `$0801`.
///
/// # Errors
///
/// An unsupported or malformed file.
pub(crate) fn import_program(
    runtime: &mut C64RuntimeKind,
    name: &str,
    bytes: &[u8],
) -> Result<String, String> {
    if let Some(c64) = runtime.as_c64_mut() {
        return load_host_file(c64, name, bytes);
    }
    if !name.to_ascii_lowercase().ends_with(".prg") {
        return Err(format!("the C128 imports .prg files only: {name}"));
    }
    let load_addr = runtime.load_prg_bytes(bytes)?;
    Ok(format!(
        "Imported PRG: {name} ({} bytes, load address ${load_addr:04X})",
        bytes.len()
    ))
}

pub(crate) fn load_program_bytes(path: &Path) -> Result<LoadedProgram, LaunchError> {
    let loaded = read_program_asset(path)
        .map_err(|err| format!("failed to read program {}: {err}", path.display()))?;
    let name = loaded.archive_member.unwrap_or_else(|| {
        path.file_name()
            .and_then(|value| value.to_str())
            .map(str::to_owned)
            .unwrap_or_else(|| path.display().to_string())
    });

    Ok(LoadedProgram {
        name,
        bytes: loaded.bytes,
    })
}

/// Parse a `--georam` size in KiB. Accepts the standard 512/1024/2048 units.
fn parse_georam_size(value: &str) -> Result<usize, LaunchError> {
    match value.parse::<usize>() {
        Ok(kb @ (512 | 1024 | 2048)) => Ok(kb),
        _ => Err(LaunchError::Usage(
            "--georam expects a size in KiB: 512, 1024, or 2048".to_owned(),
        )),
    }
}

/// Parse a `--reu` size in KiB. Accepts the standard 128/256/512 REU units.
fn parse_reu_size(value: &str) -> Result<usize, LaunchError> {
    match value.parse::<usize>() {
        Ok(kb @ (128 | 256 | 512)) => Ok(kb),
        _ => Err(LaunchError::Usage(
            "--reu expects a size in KiB: 128, 256, or 512".to_owned(),
        )),
    }
}

/// Parse a `--superram` size in megabytes: the SIMM sizes the SuperCPU's
/// configuration register decodes.
fn parse_superram_size(value: &str) -> Result<usize, LaunchError> {
    match value.parse::<usize>() {
        Ok(mb @ (0 | 1 | 4 | 8 | 16)) => Ok(mb),
        _ => Err(LaunchError::Usage(
            "--superram expects a size in MB: 0, 1, 4, 8, or 16".to_owned(),
        )),
    }
}

/// Plug a 1351 into a control port of either machine.
fn plug_in_mouse(machine: &mut C64RuntimeKind, port: u8) {
    if let Some(c128) = machine.as_c128_mut() {
        c128.set_mouse_1351(Some(port));
    } else if let Some(c64) = machine.as_c64_mut() {
        c64.set_mouse_1351(Some(port));
    }
}

/// Parse a `--mouse-1351` control-port number. The C64 and C128 have two.
fn parse_mouse_port(value: &str) -> Result<u8, LaunchError> {
    match value.parse::<u8>() {
        Ok(port @ (1 | 2)) => Ok(port),
        _ => Err(LaunchError::Usage(
            "--mouse-1351 expects a control port: 1 or 2".to_owned(),
        )),
    }
}

fn parse_user_port_joysticks(value: &str) -> Result<UserPortJoysticks, LaunchError> {
    Ok(match value {
        "protovision" => UserPortJoysticks::Protovision,
        "hitmen" => UserPortJoysticks::Hitmen,
        "kingsoft" => UserPortJoysticks::Kingsoft,
        "starbyte" => UserPortJoysticks::Starbyte,
        _ => {
            return Err(LaunchError::Usage(
                "--user-port-joysticks expects protovision, hitmen, kingsoft or starbyte"
                    .to_owned(),
            ));
        }
    })
}

fn parse_hex_u16(value: &str) -> Option<u16> {
    let trimmed = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
        .unwrap_or(value);
    u16::from_str_radix(trimmed, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu198x_common_commodore_c64::timing::{TIMING_NTSC_BREADBIN, TIMING_PAL_BREADBIN};
    use emu198x_runtime_commodore_c64::C128Model;
    use emu198x_shell::launch::{Mode, Parsed, parse};

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    fn parsed(list: &[&str]) -> (C64, CommonCli, Mode) {
        match parse::<C64>(&args(list)).expect("parses") {
            Parsed::Run { app, common, mode } => (app, common, mode),
            Parsed::Help => panic!("expected a run"),
        }
    }

    #[test]
    fn flags_cover_snapshot_boot_and_capture() {
        let (app, common, mode) = parsed(&[
            "--model",
            "ntsc",
            "--rom-dir",
            "roms",
            "--load-snapshot",
            "in.c64.pst",
            "--save-snapshot",
            "out.c64.pst",
            "--wait-for-boot",
            "180",
            "--print-screen-text",
            "--frames",
            "12",
            "--screenshot",
            "ready.png",
        ]);

        assert_eq!(
            app,
            C64 {
                model: Model::C64NtscBreadbin.into(),
                rom_dir: Some(PathBuf::from("roms")),
                load_snapshot: Some(PathBuf::from("in.c64.pst")),
                save_snapshot: Some(PathBuf::from("out.c64.pst")),
                wait_for_boot: Some(180),
                print_screen_text: true,
                ..C64::default()
            }
        );
        assert_eq!(common.frames, 12);
        assert_eq!(common.screenshot, Some(PathBuf::from("ready.png")));
        assert_eq!(mode, Mode::Script);
    }

    #[test]
    fn flags_cover_the_window_media_workflow() {
        let (app, common, mode) = parsed(&[
            "--rom-dir",
            "roms",
            "--load",
            "demo.bas",
            "--disk",
            "game.d64",
            "--autoload-disk",
            "--autoload-run",
            "--scale",
            "3",
        ]);
        assert_eq!(app.load, Some(PathBuf::from("demo.bas")));
        assert_eq!(app.disk, Some(PathBuf::from("game.d64")));
        assert!(app.autoload_disk);
        assert!(app.autoload_run);
        assert!(!app.autoload_tape);
        assert_eq!(common.scale, Some(3));
        assert_eq!(mode, Mode::Ui);
    }

    #[test]
    fn flags_cover_tape_autoload_and_the_tape_stop_wait() {
        let (app, _, _) = parsed(&[
            "--tape",
            "game.tap",
            "--autoload-tape",
            "--wait-for-tape-stop",
            "12000",
            "--turbo-tape",
        ]);
        assert_eq!(app.tape, Some(PathBuf::from("game.tap")));
        assert!(app.autoload_tape);
        assert!(app.turbo_tape);
        assert_eq!(app.wait_for_tape_stop, Some(12000));
        assert_eq!(app.trace_limit, DEFAULT_TRACE_LIMIT);
    }

    #[test]
    fn flags_cover_the_drive_rom_trace_window() {
        let (app, _, _) = parsed(&["--trace-drive-rom", "EC20", "ECA0", "--trace-limit", "9"]);
        assert_eq!(app.trace_drive_rom_window, Some((0xEC20, 0xECA0)));
        assert_eq!(app.trace_limit, 9);

        let err = parse::<C64>(&args(&["--trace-drive-rom", "ECA0", "EC20"])).expect_err("rejects");
        assert_eq!(
            err,
            LaunchError::Usage("--trace-drive-rom start must be <= end".to_owned())
        );
    }

    #[test]
    fn flags_cover_expansions_and_the_mouse() {
        let (app, _, _) = parsed(&[
            "--georam",
            "512",
            "--reu",
            "512",
            "--mouse-1351",
            "1",
            "--esp-at-tcp",
            "--esp-at-baud",
            "2400",
            "--ultimate-net",
        ]);
        assert_eq!(app.georam_kb, Some(512));
        assert_eq!(app.reu_kb, Some(512));
        assert_eq!(app.mouse_1351_port, Some(1));
        assert!(app.esp_at_tcp);
        assert_eq!(app.esp_at_baud, Some(2400));
        assert!(app.ultimate_net);

        let (app, _, _) = parsed(&["--supercpu", "scpu.rom", "--superram", "4"]);
        assert_eq!(app.supercpu_rom, Some(PathBuf::from("scpu.rom")));
        assert_eq!(app.superram_mb, Some(4));

        assert_eq!(parse_georam_size("2048"), Ok(2048));
        assert_eq!(parse_reu_size("128"), Ok(128));
        assert_eq!(parse_superram_size("16"), Ok(16));
        assert!(parse_superram_size("2").is_err());
        assert_eq!(parse_mouse_port("2"), Ok(2));
        assert!(parse_georam_size("640").is_err());
        assert!(parse_reu_size("1024").is_err());
        assert!(parse_mouse_port("3").is_err());
    }

    #[test]
    fn headless_only_flags_route_to_script_mode() {
        for flags in [
            &["--rom-dir", "roms", "--wait-for-boot", "200"][..],
            &["--print-query", "boot.reason"],
            &["--print-screen-text"],
            &["--save-snapshot", "out.c64.pst"],
            &["--trace-vic-colours"],
            &["--trace-drive-rom", "EC20", "ECA0"],
            &["--trace-limit", "9"],
            &["--tape", "game.tap", "--wait-for-tape-stop", "12000"],
        ] {
            let (.., mode) = parsed(flags);
            assert_eq!(mode, Mode::Script, "{flags:?} should be script");
        }
        // Media, autoload and snapshot-restore flags are shared with the window.
        let (.., mode) = parsed(&[
            "--rom-dir",
            "roms",
            "--disk",
            "game.d64",
            "--autoload-disk",
            "--load-snapshot",
            "in.c64.pst",
        ]);
        assert_eq!(mode, Mode::Ui);
    }

    #[test]
    fn a_bad_model_is_a_usage_error() {
        let err = parse::<C64>(&args(&["--model", "secam"])).expect_err("rejects");
        assert_eq!(err, LaunchError::Usage(MODEL_USAGE.to_owned()));
    }

    #[test]
    fn model_flag_parses_all_variants() {
        for (flag, model) in [
            ("pal", Model::C64PalBreadbin.into()),
            ("ntsc", Model::C64NtscBreadbin.into()),
            ("c64c-pal", Model::C64cPal.into()),
            ("c64c", Model::C64cPal.into()),
            ("c64c-ntsc", Model::C64cNtsc.into()),
            ("c128-pal", C128Model::C128Pal.into()),
            ("c128", C128Model::C128Pal.into()),
            ("c128-ntsc", C128Model::C128Ntsc.into()),
        ] {
            let model: C64Variant = model;
            let (app, _, _) = parsed(&["--model", flag]);
            assert_eq!(app.model, model, "--model {flag}");
        }
    }

    #[test]
    fn model_timing_follows_the_region() {
        assert_eq!(
            C64 {
                model: Model::C64cPal.into(),
                ..C64::default()
            }
            .frame_ticks(),
            u64::from(TIMING_PAL_BREADBIN.cycles_per_frame)
        );
        assert_eq!(
            C64 {
                model: Model::C64NtscBreadbin.into(),
                ..C64::default()
            }
            .frame_ticks(),
            u64::from(TIMING_NTSC_BREADBIN.cycles_per_frame)
        );
    }

    #[test]
    fn build_runtime_rejects_autoload_run_without_disk() {
        let (app, _, _) = parsed(&["--autoload-run"]);
        let err = app
            .build_runtime()
            .map(|_| ())
            .expect_err("autoload-run needs autoload-disk");
        assert!(
            err.to_string()
                .contains("--autoload-run requires --autoload-disk")
        );
    }

    #[test]
    fn snapshot_boot_reports_a_missing_explicit_rom() {
        let app = C64 {
            load_snapshot: Some(PathBuf::from("snapshot.c64.pst")),
            kernal: Some(PathBuf::from("missing-validation-kernal.rom")),
            ..C64::default()
        };
        assert!(app.load_firmware_bytes().is_err());
    }

    #[test]
    fn the_rom_flags_pin_their_images_and_the_dir_flag_sets_the_directory() {
        let (app, _, _) = parsed(&[
            "--rom-dir",
            "roms",
            "--kernal",
            "override/kernal.rom",
            "--chargen",
            "override/chargen.rom",
        ]);
        let overrides = app.firmware_overrides();
        assert_eq!(overrides.dir, Some(PathBuf::from("roms")));
        assert_eq!(
            overrides.by_id.get(KERNAL_ID),
            Some(&PathBuf::from("override/kernal.rom"))
        );
        assert_eq!(
            overrides.by_id.get(CHARACTER_ID),
            Some(&PathBuf::from("override/chargen.rom"))
        );
        assert!(!overrides.by_id.contains_key(BASIC_ID));
    }

    /// The native firmware loader picks up the optional 1571 and 1581 DOS ROMs
    /// when present, so the per-port drive selector can offer those models. This
    /// is the enabling piece for the native-UI drive-type chooser: without the
    /// ROMs retained, `set_port_drive` would reject 1571/1581 as MissingFirmware.
    #[test]
    #[ignore = "FIXTURE: requires local C64 + 1541/1571/1581 DOS ROMs at ~/.emu198x/roms/commodore-c64/"]
    fn build_runtime_loads_the_optional_1571_and_1581_dos_roms() {
        use emu198x_runtime_commodore_c64::DriveKind;

        let rom_dir = format!(
            "{}/.emu198x/roms/commodore-c64",
            std::env::var("HOME").expect("HOME set")
        );
        let (app, _, _) = parsed(&["--rom-dir", &rom_dir]);
        let mut runtime = app
            .build_runtime()
            .expect("build a runtime from the local ROM directory");

        // The ROMs were retained iff selecting those models on a port succeeds.
        let runtime = runtime.as_c64_mut().expect("the default model is a C64");
        runtime
            .set_port_drive(10, Some(DriveKind::C1571))
            .expect("1571 DOS ROM should have been loaded");
        runtime
            .set_port_drive(11, Some(DriveKind::C1581))
            .expect("1581 DOS ROM should have been loaded");
        assert_eq!(runtime.port_drive_kind(10), Some(DriveKind::C1571));
        assert_eq!(runtime.port_drive_kind(11), Some(DriveKind::C1581));
    }

    #[test]
    fn the_80_column_flag_needs_a_c128() {
        let (app, _, _) = parsed(&["--model", "c128-ntsc", "--80-column"]);
        assert!(app.eighty_column);
        assert_eq!(app.model, C128Model::C128Ntsc.into());
        assert_eq!(app.frame_ticks(), 263 * 65);

        let (c64, _, _) = parsed(&["--80-column", "--load-snapshot", "missing.pst"]);
        let err = c64
            .boot_runtime()
            .map(|_| ())
            .expect_err("a C64 has no VDC");
        assert!(
            err.to_string().contains("--80-column needs a C128"),
            "{err}"
        );
    }

    #[test]
    fn the_c64_mode_flag_needs_a_c128_at_power_on() {
        let (c64, _, _) = parsed(&["--c64-mode"]);
        let (snapshot, _, _) = parsed(&[
            "--model",
            "c128-pal",
            "--c64-mode",
            "--load-snapshot",
            "x.state",
        ]);
        for (app, expected) in [(c64, "needs a C128"), (snapshot, "--load-snapshot")] {
            assert!(app.c64_mode);
            let err = app.boot_runtime().map(|_| ()).expect_err("refused");
            assert!(err.to_string().contains(expected), "{err}");
        }
    }

    #[test]
    fn a_ram_expansion_plugs_into_either_machine() {
        let (app, _, _) = parsed(&["--georam", "512", "--reu", "256"]);
        let mut c64 = C64RuntimeKind::blank(Model::C64PalBreadbin.into());
        let c64 = c64.as_c64_mut().expect("a C64");
        app.attach_expansion_ram(c64);
        assert_eq!((c64.georam_kb(), c64.reu_kb()), (Some(512), Some(256)));
        let mut c128 = C64RuntimeKind::blank(C128Model::C128Pal.into());
        let c128 = c128.as_c128_mut().expect("a C128");
        app.attach_expansion_ram(c128);
        assert_eq!((c128.georam_kb(), c128.reu_kb()), (Some(512), Some(256)));
    }

    #[test]
    fn a_c128_has_its_own_kernal_and_no_basic_option() {
        let mut app = C64 {
            model: C128Model::C128Pal.into(),
            ..C64::default()
        };
        assert!(app.firmware_overrides().by_id.is_empty());
        app.kernal = Some(PathBuf::from("k.bin"));
        assert!(app.firmware_overrides().by_id.contains_key(C128_KERNAL_ID));
        app.basic = Some(PathBuf::from("b.bin"));
        let err = app
            .load_firmware_bytes()
            .map(|_| ())
            .expect_err("no --basic");
        assert!(err.to_string().contains("--basic"), "{err}");
    }

    #[test]
    fn input_chooses_what_is_plugged_in() {
        for (list, expected) in [
            (&[][..], Controllers::Joysticks),
            (&["--input", "paddles"], Controllers::Paddles),
            (&["--input", "joysticks"], Controllers::Joysticks),
        ] {
            let (app, _, mode) = parsed(list);
            assert_eq!(app.controllers, expected);
            assert_eq!(mode, Mode::Ui);
        }
        assert_eq!(
            parse::<C64>(&args(&["--input", "trackball"])).expect_err("rejects"),
            LaunchError::Usage("--input expects joysticks|paddles, got trackball".to_owned())
        );
    }

    #[test]
    fn paddles_refuse_what_they_leave_no_room_for() {
        for (other, expected) in [
            (["--mouse-1351", "2"], "--mouse-1351"),
            (["--user-port-joysticks", "hitmen"], "--user-port-joysticks"),
        ] {
            for model in ["pal", "c128-pal"] {
                let list = ["--model", model, "--input", "paddles", other[0], other[1]];
                let (app, _, _) = parsed(&list);
                let err = app.boot_runtime().map(|_| ()).expect_err("refused");
                assert!(
                    matches!(&err, LaunchError::Usage(text)
                        if text.contains("--input paddles") && text.contains(expected)),
                    "{err}"
                );
                // The same controllers go with joysticks.
                let (app, _, _) = parsed(&list[4..]);
                assert_eq!(app.check_controller_flags(), Ok(()));
            }
        }
    }

    #[test]
    fn a_mouse_plugs_into_either_machine() {
        for model in [
            C128Model::C128Ntsc.into(),
            C64Variant::from(Model::C64PalBreadbin),
        ] {
            let mut machine = C64RuntimeKind::blank(model);
            plug_in_mouse(&mut machine, 1);
            let port = match (machine.as_c64(), machine.as_c128()) {
                (Some(c64), _) => c64.mouse_1351_port(),
                (_, Some(c128)) => c128.mouse_1351_port(),
                _ => None,
            };
            assert_eq!(port, Some(1), "{model:?}");
        }
    }

    #[test]
    fn a_c128_takes_a_disk_but_not_the_c64s_autoload() {
        let (mut app, _, _) = parsed(&["--model", "c128-pal", "--disk", "game.d64"]);
        app.check_media_flags().expect("--disk is for both");
        app.autoload_disk = true;
        let err = app.check_media_flags().expect_err("LOAD\"*\",8,1");
        assert!(err.to_string().contains("DLOAD"), "{err}");
    }

    #[test]
    fn a_cartridge_goes_in_at_power_on() {
        for flag in ["--cart", "--cartridge"] {
            let (app, _, _) = parsed(&[flag, "game.crt"]);
            assert_eq!(app.cart, Some(PathBuf::from("game.crt")));
        }
        let (app, _, _) = parsed(&["--cart", "game.crt", "--load-snapshot", "x.state"]);
        let err = app.boot_runtime().map(|_| ()).expect_err("refused");
        assert!(err.to_string().contains("--load-snapshot"), "{err}");
    }

    #[test]
    fn only_a_c128_has_a_function_rom_socket() {
        let (app, _, _) = parsed(&["--function-rom", "chip.rom"]);
        assert_eq!(app.function_rom, Some(PathBuf::from("chip.rom")));
        let err = app.boot_runtime().map(|_| ()).expect_err("a C64");
        assert!(err.to_string().contains("C128"), "{err}");
        let c128 = ["--model", "c128-pal", "--function-rom", "chip.rom"];
        let (app, _, _) = parsed(&[&c128[..], &["--load-snapshot", "x.state"]].concat());
        let err = app.boot_runtime().map(|_| ()).expect_err("refused");
        assert!(err.to_string().contains("--load-snapshot"), "{err}");
    }

    #[test]
    fn a_c128_imports_only_prg_files() {
        let mut runtime = C64RuntimeKind::blank(C128Model::C128Pal.into());
        let message = import_program(&mut runtime, "demo.PRG", &[0x01, 0x1C, 0x00]).expect("a PRG");
        assert!(message.contains("$1C01"), "{message}");
        assert!(import_program(&mut runtime, "demo.bas", b"10 PRINT 1").is_err());
        let mut c64 = C64RuntimeKind::blank(Model::C64PalBreadbin.into());
        assert!(import_program(&mut c64, "demo.bas", b"10 PRINT 1\n").is_ok());
    }
}
