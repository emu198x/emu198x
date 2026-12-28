//! Browser-only host boundary over the existing family runtime catalogue.
//! A feature selects each downloadable family; native tools can enable all.
use emu198x_pointer::PointerSync;
use emu198x_shell::{
    ControlCommand, FamilyRuntime, FirmwareImage, FirmwareSet, InputEvent, MediaKind,
    MediaTransportAction, MediaTransportCommand, NoAdditionalQueries, SessionQueryProvider,
};
use emu198x_web::WebMachine;
use serde_json::{Value, json};
use std::collections::BTreeMap;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;
mod factory;

trait Host {
    fn step(&mut self) -> Result<(), String>;
    fn advance(&mut self, elapsed: f64) -> Result<u32, String>;
    fn pixels(&self) -> Vec<u8>;
    fn size(&self) -> (u32, u32);
    fn audio(&mut self) -> Vec<f32>;
    fn rate(&mut self, rate: u32);
    fn frame_ms(&self) -> f64;
    fn input(&mut self, event: InputEvent);
    fn load(&mut self, slot: &str, bytes: &[u8]) -> Result<(), String>;
    fn blank_tape(&mut self, slot: &str) -> Result<(), String>;
    fn blank_disk(&mut self, slot: &str) -> Result<(), String>;
    fn transport(&mut self, slot: &str, playing: bool) -> Result<(), String>;
    fn save_state(&self) -> Result<Vec<u8>, String>;
    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), String>;
    fn export_media(&self, slot: &str) -> Result<Vec<u8>, String>;
    fn keymap(&self) -> Value;
    fn pixel_aspect_ratio(&self) -> f32;
    fn autoload_tape(&mut self, max_boot_frames: u32) -> Result<u32, String>;
    fn query(&self, path: &str) -> Result<Value, String>;
    fn read_memory(&self, address: u32, length: u32) -> Result<Vec<u8>, String>;
    fn write_memory(&mut self, address: u32, bytes: &[u8]) -> Result<(), String>;
    /// Where the guest's own mouse pointer is, in framebuffer pixels, with
    /// the mouse counts that move it one pixel, or `None` when the machine
    /// cannot say.
    fn guest_pointer(&self) -> Option<GuestPointer>;
}

/// A guest pointer the host can drive: where it is, in framebuffer pixels,
/// and the mouse counts that move it one pixel across and down.
#[derive(Clone, Copy, Debug, PartialEq)]
struct GuestPointer {
    at: (f64, f64),
    counts_per_pixel: (f64, f64),
}

/// The mouse counts that move a guest pointer toward the cursor after a
/// frame, as a `mouse-1` motion, or `None`. A pointer that has gone stops the
/// loop, so the page goes back to plain movement.
fn pointer_correction(sync: &mut PointerSync, guest: Option<GuestPointer>) -> Option<InputEvent> {
    let scale = guest.map_or((1.0, 1.0), |guest| guest.counts_per_pixel);
    let (dx, dy) = sync.after_frame(guest.map(|guest| guest.at), scale)?;
    Some(InputEvent::PointerMotion {
        device: "mouse-1".into(),
        dx,
        dy,
    })
}
/// The bytes of a Commodore TAP image before its pulses. A tape nothing has been
/// saved on is these alone.
#[cfg(any(feature = "commodore-c64", feature = "commodore-vic-20"))]
const TAP_HEADER_LENGTH: usize = 20;
/// The most one memory call moves. A whole 8-bit address space fits; a page
/// asking for more has made a mistake.
const MAX_MEMORY_LENGTH: u32 = 0x1_0000;
const MEMORY_LIMIT: &str = "one call reads or writes at most 65536 bytes";
const NO_MEMORY_VIEW: &str =
    "this machine has no memory to read; it may need firmware or a cartridge";

/// The addresses `length` bytes from `address`, checked.
fn memory_range(address: u32, length: u32) -> Result<std::ops::Range<u32>, String> {
    if length > MAX_MEMORY_LENGTH {
        return Err(MEMORY_LIMIT.into());
    }
    let end = address
        .checked_add(length)
        .ok_or("the memory range runs past the last address")?;
    Ok(address..end)
}

/// `Q` answers the family's own query paths. Most families need none; the
/// Spectrum's tape autoload waits on `boot.detected` and `tape.loaded`.
struct RuntimeHost<R: FamilyRuntime, Q = NoAdditionalQueries> {
    web: WebMachine<R, Q>,
}
impl<R: FamilyRuntime + 'static, Q: SessionQueryProvider<R> + 'static> RuntimeHost<R, Q> {
    /// A blank disk for `slot`, formatted as the machine's own disk system
    /// leaves one.
    fn formatted_disk(&self, slot: &str) -> Result<Vec<u8>, String> {
        let runtime = self.web.runtime() as &dyn std::any::Any;
        #[cfg(feature = "commodore-c64")]
        if runtime.is::<emu198x_runtime_commodore_c64::C64Runtime>() && slot == "drive-8" {
            return format198x_commodore_c64_d64::master("BLANK", "01", &[])
                .map_err(|e| e.to_string());
        }
        #[cfg(feature = "commodore-vic-20")]
        if runtime.is::<emu198x_runtime_commodore_vic_20::Vic20Runtime>() {
            return format198x_commodore_c64_d64::master("BLANK", "01", &[])
                .map_err(|e| e.to_string());
        }
        #[cfg(feature = "acorn-bbc-micro")]
        if runtime.is::<emu198x_runtime_acorn_bbc_micro::BbcMicroRuntime>() {
            return format198x_acorn_dfs::Side::new(format198x_acorn_dfs::EIGHTY_TRACKS)
                .write()
                .map_err(|e| e.to_string());
        }
        // An MSX formats an empty image itself, to suit its drive.
        #[cfg(any(feature = "msx", feature = "msx2"))]
        if runtime.is::<emu198x_runtime_msx::MsxRuntime>() {
            return Ok(Vec::new());
        }
        let _ = runtime;
        Err(format!("no blank disk for this drive: {slot}"))
    }
}
impl<R: FamilyRuntime + 'static, Q: SessionQueryProvider<R> + 'static> Host for RuntimeHost<R, Q> {
    fn step(&mut self) -> Result<(), String> {
        self.web.run_one_frame().map_err(|e| e.to_string())
    }
    fn advance(&mut self, elapsed: f64) -> Result<u32, String> {
        self.web.advance(elapsed).map_err(|e| e.to_string())
    }
    fn pixels(&self) -> Vec<u8> {
        self.web.frame_rgba().to_vec()
    }
    fn size(&self) -> (u32, u32) {
        self.web.frame_size()
    }
    fn audio(&mut self) -> Vec<f32> {
        self.web.audio_drain()
    }
    fn rate(&mut self, rate: u32) {
        self.web.configure_audio(rate, 2, rate as usize / 2);
        self.web.set_audio_enabled(true);
    }
    fn frame_ms(&self) -> f64 {
        self.web.frame_ms()
    }
    fn autoload_tape(&mut self, max_boot_frames: u32) -> Result<u32, String> {
        #[cfg(feature = "sinclair-zx-spectrum")]
        if let Some(machine) = (&mut self.web as &mut dyn std::any::Any)
            .downcast_mut::<emu198x_spectrum_web::SpectrumWebMachine>()
        {
            return emu198x_spectrum_web::autoload_tape(machine, max_boot_frames);
        }
        #[cfg(feature = "commodore-c64")]
        if let Some(machine) = (&mut self.web as &mut dyn std::any::Any).downcast_mut::<WebMachine<
            emu198x_runtime_commodore_c64::C64Runtime,
            emu198x_runtime_commodore_c64::C64SessionQueryProvider,
        >>() {
            return emu198x_runtime_commodore_c64::autoload_basic_tape_on(
                machine,
                emu198x_runtime_commodore_c64::DEFAULT_TAPE_AUTOLOAD_SLOT,
                max_boot_frames,
                emu198x_runtime_commodore_c64::DEFAULT_TAPE_AUTOLOAD_WAIT_FRAMES,
            )
            .map(|result| result.boot.frames)
            .map_err(|error| error.to_string());
        }
        let _ = max_boot_frames;
        Err("tape autoload is available only on the Spectrum and the C64".into())
    }
    fn query(&self, path: &str) -> Result<Value, String> {
        self.web
            .query(path)
            .map(|result| result.value)
            .map_err(|e| e.to_string())
    }
    fn read_memory(&self, address: u32, length: u32) -> Result<Vec<u8>, String> {
        let addresses = memory_range(address, length)?;
        let target = self.web.runtime().debug_target().ok_or(NO_MEMORY_VIEW)?;
        Ok(addresses.map(|address| target.peek(address)).collect())
    }
    fn write_memory(&mut self, address: u32, bytes: &[u8]) -> Result<(), String> {
        let length = u32::try_from(bytes.len()).map_err(|_| MEMORY_LIMIT)?;
        memory_range(address, length)?;
        self.web
            .runtime_mut()
            .debug_target_mut()
            .ok_or(NO_MEMORY_VIEW)?
            .poke_bytes(address, bytes);
        Ok(())
    }
    fn guest_pointer(&self) -> Option<GuestPointer> {
        let runtime = self.web.runtime() as &dyn std::any::Any;
        #[cfg(feature = "commodore-amiga")]
        if let Some(r) = runtime.downcast_ref::<runtime_commodore_amiga::AmigaRuntimeKind>() {
            return r.mouse_pointer().map(|at| GuestPointer {
                at,
                counts_per_pixel: r.mouse_counts_per_pixel(),
            });
        }
        #[cfg(feature = "atari-st")]
        if let Some(r) = runtime.downcast_ref::<runtime_atari_st::AtariStRuntime>() {
            return r.mouse_pointer().map(|at| GuestPointer {
                at,
                counts_per_pixel: r.mouse_counts_per_pixel(),
            });
        }
        let _ = runtime;
        None
    }
    fn pixel_aspect_ratio(&self) -> f32 {
        self.web.pixel_aspect_ratio()
    }
    fn input(&mut self, event: InputEvent) {
        self.web.queue_input(event);
    }
    fn load(&mut self, slot: &str, bytes: &[u8]) -> Result<(), String> {
        #[cfg(feature = "commodore-c64")]
        if slot == "prg"
            && let Some(runtime) = (self.web.runtime_mut() as &mut dyn std::any::Any)
                .downcast_mut::<emu198x_runtime_commodore_c64::C64Runtime>()
        {
            return runtime.load_prg_bytes(bytes).map(|_| ());
        }
        #[cfg(feature = "sinclair-zx-spectrum")]
        if matches!(slot, "sna" | "z80") {
            use emu198x_runtime_sinclair_zx_spectrum::SpectrumLiveAccess;
            if let Some(runtime) = (self.web.runtime_mut() as &mut dyn std::any::Any)
                .downcast_mut::<emu198x_runtime_sinclair_zx_spectrum::SpectrumRuntimeKind>(
            ) {
                let snapshot = emu198x_spectrum_web::parse_snapshot(bytes, slot)?;
                runtime.apply_snapshot(&snapshot);
                return Ok(());
            }
        }
        let kind = self
            .web
            .runtime()
            .profile()
            .media_slots
            .iter()
            .find(|entry| entry.id == slot)
            .map(|entry| entry.kind)
            .ok_or_else(|| format!("unknown media slot: {slot}"))?;
        // A tape handed in is one to play, so it goes in write-protected: a
        // writable tape is a blank work tape to SAVE onto, and the C64 drops
        // the bytes of one (decisions/disk-save-write-back.md).
        // Disks stay writable in-memory copies, so a SAVE to them works, except
        // where the machine only takes write-protected ones.
        if kind == MediaKind::Tape {
            self.web.load_media_bytes(slot, kind, bytes)
        } else {
            self.web
                .load_media_copy(slot, kind, bytes)
                .or_else(|_| self.web.load_media_bytes(slot, kind, bytes))
        }
        .map_err(|e| e.to_string())
    }
    fn blank_tape(&mut self, slot: &str) -> Result<(), String> {
        let is_tape = self
            .web
            .runtime()
            .profile()
            .media_slots
            .iter()
            .any(|entry| entry.id == slot && entry.kind == MediaKind::Tape);
        if !is_tape {
            return Err(format!("not a tape slot: {slot}"));
        }
        self.web
            .load_media_copy(slot, MediaKind::Tape, &[])
            .map_err(|e| e.to_string())
    }
    fn blank_disk(&mut self, slot: &str) -> Result<(), String> {
        let is_disk = self
            .web
            .runtime()
            .profile()
            .media_slots
            .iter()
            .any(|entry| entry.id == slot && entry.kind == MediaKind::Disk);
        if !is_disk {
            return Err(format!("not a disk drive: {slot}"));
        }
        let image = self.formatted_disk(slot)?;
        self.web
            .load_media_copy(slot, MediaKind::Disk, &image)
            .map_err(|e| e.to_string())
    }
    fn transport(&mut self, slot: &str, playing: bool) -> Result<(), String> {
        self.web
            .runtime_mut()
            .command(&ControlCommand::MediaTransport(MediaTransportCommand::new(
                slot.to_owned(),
                if playing {
                    MediaTransportAction::Start
                } else {
                    MediaTransportAction::Stop
                },
            )))
            .map_err(|e| e.to_string())
    }
    fn save_state(&self) -> Result<Vec<u8>, String> {
        self.web.save_state().map_err(|e| e.to_string())
    }
    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.web.restore_state(bytes).map_err(|e| e.to_string())
    }
    fn export_media(&self, slot: &str) -> Result<Vec<u8>, String> {
        let runtime = self.web.runtime() as &dyn std::any::Any;
        #[cfg(feature = "commodore-c64")]
        if let Some(r) = runtime.downcast_ref::<emu198x_runtime_commodore_c64::C64Runtime>() {
            return match slot {
                "drive-8" => r.flush_drive8_image(),
                "drive-9" => r.flush_drive_1581_image(),
                // What has been SAVEd onto a blank tape. A corrupt
                // recording is an error, not an empty slot.
                "tape-1" => r
                    .flush_tape_image()?
                    .filter(|tap| tap.len() > TAP_HEADER_LENGTH),
                _ => None,
            }
            .ok_or_else(|| "Nothing to export from this slot".into());
        }
        #[cfg(feature = "commodore-vic-20")]
        if let Some(r) = runtime.downcast_ref::<emu198x_runtime_commodore_vic_20::Vic20Runtime>() {
            return match slot {
                "drive-8" => r.flush_drive8_image(),
                "tape-1" => r
                    .flush_tape_image()?
                    .filter(|tap| tap.len() > TAP_HEADER_LENGTH),
                _ => None,
            }
            .ok_or_else(|| "Nothing to export from this slot".into());
        }
        #[cfg(feature = "sinclair-zx-spectrum")]
        if let Some(r) =
            runtime.downcast_ref::<emu198x_runtime_sinclair_zx_spectrum::SpectrumRuntimeKind>()
            && slot == "tape-1"
        {
            // The Spectrum records a SAVE whatever tape is in the deck.
            return r
                .flush_tape_image()?
                .ok_or_else(|| "Nothing has been saved to tape".into());
        }
        #[cfg(any(feature = "msx", feature = "msx2"))]
        if let Some(r) = runtime.downcast_ref::<emu198x_runtime_msx::MsxRuntime>() {
            return match slot {
                "disk-1" => r.disk().map(|disk| disk.data().to_vec()),
                "tape-1" => r.flush_tape_image()?,
                _ => None,
            }
            .ok_or_else(|| "Nothing to export from this slot".into());
        }
        #[cfg(feature = "acorn-bbc-micro")]
        if let Some(r) = runtime.downcast_ref::<emu198x_runtime_acorn_bbc_micro::BbcMicroRuntime>()
        {
            use emu198x_shell::MachineCore as _;
            // A BBC records a SAVE whatever tape is in the deck. One still
            // being written isn't there to export yet.
            return if slot == "tape-1" {
                r.export_media(slot, "uef")
            } else {
                r.export_media(slot, "ssd")
                    .or_else(|_| r.export_media(slot, "dsd"))
            }
            .map_err(|e| e.to_string());
        }
        #[cfg(feature = "commodore-amiga")]
        if let Some(r) = runtime.downcast_ref::<runtime_commodore_amiga::AmigaRuntimeKind>() {
            use runtime_commodore_amiga::{AmigaMachine, AmigaRuntimeKind};
            if slot != "floppy-0" {
                return Err("Unknown disk slot".into());
            }
            return match r {
                AmigaRuntimeKind::A1000Pal(r) => r.machine().floppy0_image_bytes(),
                AmigaRuntimeKind::A1000Ntsc(r) => r.machine().floppy0_image_bytes(),
                AmigaRuntimeKind::A500Rev5Pal(r) => r.machine().floppy0_image_bytes(),
                AmigaRuntimeKind::A500Rev5Ntsc(r) => r.machine().floppy0_image_bytes(),
                AmigaRuntimeKind::A500Rev6APal(r) => r.machine().floppy0_image_bytes(),
                AmigaRuntimeKind::A500Rev6ANtsc(r) => r.machine().floppy0_image_bytes(),
                AmigaRuntimeKind::A2000CrRev6Pal(r) => r.machine().floppy0_image_bytes(),
                AmigaRuntimeKind::A2000CrRev6Ntsc(r) => r.machine().floppy0_image_bytes(),
                AmigaRuntimeKind::A500PlusPal(r) => r.machine().floppy0_image_bytes(),
                AmigaRuntimeKind::A500PlusNtsc(r) => r.machine().floppy0_image_bytes(),
                AmigaRuntimeKind::A600Pal(r) => r.machine().floppy0_image_bytes(),
                AmigaRuntimeKind::A600Ntsc(r) => r.machine().floppy0_image_bytes(),
                AmigaRuntimeKind::AgaPal(r) => r.machine().floppy0_image_bytes(),
                AmigaRuntimeKind::AgaNtsc(r) => r.machine().floppy0_image_bytes(),
            }
            .ok_or_else(|| "No disk in this slot".into());
        }
        #[cfg(feature = "dragon")]
        if let Some(r) = runtime.downcast_ref::<emu198x_runtime_dragon::DragonRuntime>()
            && slot == "drive-1"
        {
            return r
                .export_drive_vdk(0)?
                .ok_or_else(|| "No disk in this slot".into());
        }
        let _ = (runtime, slot);
        Err(
            "Disk image export is unavailable for this machine; export a complete save instead"
                .into(),
        )
    }
    fn keymap(&self) -> Value {
        let mut map = serde_json::Map::new();
        let mut candidates: Vec<(String, Vec<String>)> = ('A'..='Z')
            .map(|c| (format!("Key{c}"), vec![c.to_string()]))
            .chain(('0'..='9').map(|c| (format!("Digit{c}"), vec![c.to_string()])))
            .collect();
        for (code, names) in [
            ("Enter", "enter,return"),
            ("Space", "space"),
            ("Backspace", "backspace,delete,rubout"),
            ("ArrowUp", "up"),
            ("ArrowDown", "down"),
            ("ArrowLeft", "left"),
            ("ArrowRight", "right"),
            ("ShiftLeft", "shift,lshift,capsshift"),
            ("ShiftRight", "shift,rshift,capsshift"),
            ("ControlLeft", "ctrl,control,symbolshift"),
            ("ControlRight", "ctrl,control,symbolshift"),
            ("AltLeft", "alt,lalt,symbolshift,graph,commodore"),
            ("AltRight", "alt,ralt,symbolshift,graph,commodore"),
            ("Escape", "escape,esc,break,runstop"),
            ("Home", "home,clear"),
            ("Delete", "delete"),
            ("Comma", "comma,,"),
            ("Period", "period,."),
            ("Slash", "slash,/"),
            ("Minus", "minus,-"),
            ("Equal", "equals,="),
            ("Semicolon", "semicolon,;"),
            ("Quote", "apostrophe,quote,colon"),
            ("BracketLeft", "lbracket,at"),
            ("BracketRight", "rbracket,asterisk"),
            ("Backslash", "backslash"),
            ("Backquote", "backquote,leftarrow"),
            ("MetaLeft", "lamiga"),
            ("MetaRight", "ramiga"),
        ] {
            candidates.push((
                code.into(),
                names
                    .split(',')
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
                    .collect(),
            ));
        }
        for n in 1..=12 {
            candidates.push((format!("F{n}"), vec![format!("f{n}")]));
        }
        for (code, names) in candidates {
            if let Some(name) = names.into_iter().find(|name| self.web.accepts_key(name)) {
                let chord = self
                    .web
                    .runtime()
                    .keyboard_target()
                    .and_then(|k| k.expand_named_key(&name))
                    .unwrap_or_else(|| vec![name]);
                map.insert(code, json!(chord));
            }
        }
        Value::Object(map)
    }
}
fn build<R: FamilyRuntime + 'static>(
    variant: &str,
    firmware: &FirmwareSet<'_>,
) -> Result<Box<dyn Host>, String> {
    build_with_queries::<R, _>(variant, firmware, NoAdditionalQueries)
}
fn build_with_queries<R: FamilyRuntime + 'static, Q: SessionQueryProvider<R> + 'static>(
    variant: &str,
    firmware: &FirmwareSet<'_>,
    queries: Q,
) -> Result<Box<dyn Host>, String> {
    let model = R::model_from_id(variant).ok_or_else(|| format!("unknown variant: {variant}"))?;
    let runtime = R::from_firmware(model, firmware).map_err(|e| e.to_string())?;
    Ok(Box::new(RuntimeHost {
        web: WebMachine::new_with_query_provider(runtime, queries),
    }))
}
/// Builds a machine whose frames vary in length, so a step ends where its frame
/// does. Run for the nominal length, one a few clocks short would leave the
/// step unfinished, and the machine would run a second whole frame.
#[cfg(any(feature = "commodore-amiga", feature = "nintendo-snes"))]
fn build_by_frame<R: FamilyRuntime + 'static>(
    variant: &str,
    firmware: &FirmwareSet<'_>,
) -> Result<Box<dyn Host>, String> {
    let model = R::model_from_id(variant).ok_or_else(|| format!("unknown variant: {variant}"))?;
    let runtime = R::from_firmware(model, firmware).map_err(|e| e.to_string())?;
    Ok(Box::new(RuntimeHost {
        web: WebMachine::new_with_frame_boundaries(runtime),
    }))
}
/// Build a named MSX board only in the browser artifact for its generation.
#[cfg(any(feature = "msx", feature = "msx2"))]
fn build_msx(
    msx2: bool,
    variant: &str,
    firmware: &FirmwareSet<'_>,
) -> Result<Box<dyn Host>, String> {
    let model = emu198x_runtime_msx::Model::from_variant_id(variant)
        .filter(|m| m.is_msx2() == msx2)
        .ok_or_else(|| format!("unknown or retired MSX variant: {variant}"))?;
    build::<emu198x_runtime_msx::MsxRuntime>(model.variant_id(), firmware)
}
/// Named boards for one existing browser generation route.
#[cfg(any(feature = "msx", feature = "msx2"))]
fn msx_profiles(family: &str, msx2: bool) -> Vec<Value> {
    profiles::<emu198x_runtime_msx::MsxRuntime>(family)
        .into_iter()
        .filter(|entry| {
            entry["id"]
                .as_str()
                .and_then(emu198x_runtime_msx::Model::from_variant_id)
                .is_some_and(|m| m.is_msx2() == msx2)
        })
        .collect()
}
fn profiles<R: FamilyRuntime>(family: &str) -> Vec<Value> {
    R::variant_ids().iter().filter_map(|id|R::model_from_id(id)).map(|model| {
        let profile=R::profile_for(model);
        let sources=R::firmware_sources(model);
        json!({"family":family,"id":R::variant_id(model),"profileId":profile.profile_id,"machineId":profile.machine_id,
            "name":profile.display_name,"firmware":profile.firmware,"slots":profile.media_slots,
            "sources":sources.iter().map(|source|json!({"id":source.id,"candidates":source.candidates,"optional":source.optional})).collect::<Vec<_>>(),
            "romDirs":R::rom_convention().dirs})
    }).collect()
}
/// Runtime-owned variant, firmware and media metadata for the compiled families.
#[must_use]
pub fn catalogue() -> Vec<Value> {
    factory::catalogue()
}

/// The Sinclair 48K ROM, in a build made with the `bundled-rom` feature.
#[must_use]
pub const fn bundled_spectrum_rom() -> Option<&'static [u8]> {
    #[cfg(feature = "bundled-rom")]
    return Some(emu198x_spectrum_web::BUNDLED_ROM);
    #[cfg(not(feature = "bundled-rom"))]
    None
}

/// The Spectrum variant a `sna` or `z80` snapshot was made on.
#[cfg(all(feature = "sinclair-zx-spectrum", not(target_arch = "wasm32")))]
pub use emu198x_spectrum_web::snapshot_variant;

/// One ROM a machine boots from.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FoundFirmware {
    /// The firmware id.
    pub id: String,
    /// The name the desktop hosts look for first under `~/.emu198x/roms`.
    pub name: String,
    pub bytes: Vec<u8>,
    /// Whether it is a published dump.
    pub known: bool,
}

/// The ROMs a Spectrum boots from, found in `dir` as the desktop hosts find
/// them: by name, or by being a published dump, loose or in a zip.
///
/// # Errors
///
/// An unknown variant, a ROM that is missing, or one of the wrong size.
#[cfg(all(feature = "sinclair-zx-spectrum", not(target_arch = "wasm32")))]
pub fn find_spectrum_firmware(
    variant: &str,
    dir: &std::path::Path,
) -> Result<Vec<FoundFirmware>, String> {
    use emu198x_runtime_sinclair_zx_spectrum::SpectrumRuntimeKind as Spectrum;
    let model =
        Spectrum::model_from_id(variant).ok_or_else(|| format!("unknown Spectrum: {variant}"))?;
    let mut overrides = emu198x_shell::FirmwareOverrides::none();
    overrides.dir = Some(dir.to_path_buf());
    let sources = Spectrum::firmware_sources(model);
    let found = emu198x_shell::load_firmware::<Spectrum>(model, &overrides)
        .map_err(|error| error.to_string())?;
    Ok(found
        .into_iter()
        .map(|image| FoundFirmware {
            id: image.id.into(),
            name: sources
                .iter()
                .find(|source| source.id == image.id)
                .and_then(|source| source.candidates.first())
                .copied()
                .unwrap_or_default()
                .into(),
            known: image.known.is_some(),
            bytes: image.bytes,
        })
        .collect())
}

/// Media given before boot.
enum PendingMedia {
    Image(Vec<u8>),
    BlankTape,
    BlankDisk,
}

/// Builds a machine from explicitly supplied firmware, then drives it in memory.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub struct Fleet {
    family: String,
    variant: String,
    firmware: BTreeMap<String, Vec<u8>>,
    /// Media given before boot, inserted as the machine is built and before
    /// it runs a frame: an Amiga counts its drives as Kickstart starts.
    media: Vec<(String, PendingMedia)>,
    host: Option<Box<dyn Host>>,
    /// Keeps the guest's own mouse pointer under the page's cursor.
    pointer: PointerSync,
}
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
impl Fleet {
    /// Creates an unbooted machine. Call `firmware` for each image, then `boot`.
    /// # Errors
    /// Rejects families or variants absent from this artifact.
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen(constructor))]
    pub fn new(family: &str, variant: &str) -> Result<Self, String> {
        if !catalogue()
            .iter()
            .any(|entry| entry["family"] == family && entry["id"] == variant)
        {
            return Err(format!("unknown compiled variant: {family}/{variant}"));
        }
        Ok(Self {
            family: family.into(),
            variant: variant.into(),
            firmware: BTreeMap::new(),
            media: Vec::new(),
            host: None,
            pointer: PointerSync::default(),
        })
    }
    /// Supplies a named image before boot. The runtime validates its contents.
    /// # Errors
    /// Rejects changes after boot and oversized inputs.
    pub fn firmware(&mut self, id: &str, bytes: &[u8]) -> Result<(), String> {
        if self.host.is_some() || bytes.len() > 4 * 1024 * 1024 {
            return Err("firmware cannot be changed after boot, or image too large".into());
        }
        self.firmware.insert(id.into(), bytes.to_vec());
        Ok(())
    }
    /// Supplies the embedded Sinclair 48K ROM. The page asks for it only for
    /// the models the player's catalogue marks as carrying their firmware.
    /// # Errors
    /// Rejects other families, and changes after boot.
    #[cfg(feature = "bundled-rom")]
    pub fn bundled_firmware(&mut self) -> Result<(), String> {
        if self.family != "sinclair-zx-spectrum" {
            return Err(format!("no firmware is included for {}", self.family));
        }
        self.firmware(
            "sinclair-zx-spectrum-48k-rom",
            emu198x_spectrum_web::BUNDLED_ROM,
        )
    }
    /// Builds the selected runtime using only the supplied images.
    /// # Errors
    /// Reports missing or invalid firmware.
    pub fn boot(&mut self) -> Result<(), String> {
        let mut firmware = FirmwareSet::new();
        for (id, bytes) in &self.firmware {
            firmware.push(FirmwareImage::new(id.clone(), bytes));
        }
        let mut host = factory::create(&self.family, &self.variant, &firmware)?;
        for (slot, media) in &self.media {
            match media {
                PendingMedia::Image(bytes) => host.load(slot, bytes)?,
                PendingMedia::BlankTape => host.blank_tape(slot)?,
                PendingMedia::BlankDisk => host.blank_disk(slot)?,
            }
        }
        self.media.clear();
        self.host = Some(host);
        self.pointer.reset();
        Ok(())
    }
    /// Advances wall-clock time.
    ///
    /// # Errors
    /// fails if unbooted or execution fails.
    pub fn advance(&mut self, elapsed: f64) -> Result<u32, String> {
        let host = self.host.as_deref_mut().ok_or("boot the machine first")?;
        let frames = host.advance(elapsed)?;
        if frames > 0
            && let Some(event) = pointer_correction(&mut self.pointer, host.guest_pointer())
        {
            host.input(event);
        }
        Ok(frames)
    }
    /// Where the guest's own mouse pointer is, `[x, y]` in framebuffer
    /// pixels, or `None` when the machine cannot say: no pointer on screen,
    /// or none it can find. While it is known, the page can hide its cursor
    /// over the screen and send [`pointer_target`](Self::pointer_target)
    /// instead of captured movement.
    ///
    /// # Errors
    /// requires a booted machine.
    pub fn guest_pointer(&self) -> Result<Option<Vec<f64>>, String> {
        Ok(self
            .host_ref()?
            .guest_pointer()
            .map(|guest| vec![guest.at.0, guest.at.1]))
    }
    /// The page's cursor is at `x`, `y` in framebuffer pixels. While the
    /// guest pointer is known, each `advance` sends the mouse counts that
    /// bring it there. Returns whether it is following, so the page knows to
    /// fall back to captured movement when it is not.
    ///
    /// # Errors
    /// requires a booted machine.
    pub fn pointer_target(&mut self, x: f64, y: f64) -> Result<bool, String> {
        if self.host_ref()?.guest_pointer().is_none() {
            self.pointer.reset();
            return Ok(false);
        }
        self.pointer.set_target(Some((x, y)));
        Ok(true)
    }
    /// The page's cursor left the screen: the guest pointer stays where it
    /// is.
    pub fn pointer_leave(&mut self) {
        self.pointer.reset();
    }
    /// Steps one frame.
    ///
    /// # Errors
    /// fails if unbooted or execution fails.
    pub fn step(&mut self) -> Result<(), String> {
        self.host_mut()?.step()
    }
    /// Loads a declared media slot. Before boot the media waits and goes in
    /// as the machine is built, before its first frame.
    ///
    /// # Errors
    /// rejects unsupported or malformed media, at boot for media given
    /// before it.
    pub fn load(&mut self, slot: &str, bytes: &[u8]) -> Result<(), String> {
        if self.host.is_none() {
            self.media
                .push((slot.into(), PendingMedia::Image(bytes.to_vec())));
            return Ok(());
        }
        self.host_mut()?.load(slot, bytes)
    }
    /// Puts a blank tape in `slot` to SAVE onto; `export_media` then gives
    /// what was saved. A tape given to `load` is write-protected, for
    /// playing (decisions/disk-save-write-back.md). Before boot
    /// it waits, as `load` does.
    ///
    /// # Errors
    /// rejects a slot that is not a tape deck, at boot when given before it.
    pub fn blank_tape(&mut self, slot: &str) -> Result<(), String> {
        if self.host.is_none() {
            self.media.push((slot.into(), PendingMedia::BlankTape));
            return Ok(());
        }
        self.host_mut()?.blank_tape(slot)
    }
    /// Puts a blank disk in `slot`, formatted as the machine's own disk
    /// system would leave it; `export_media` then gives it with whatever has
    /// been saved. Before boot it waits, as `load` does.
    ///
    /// # Errors
    /// rejects a slot that is not a disk drive, a machine there is no blank
    /// disk for, and a drive without its ROM; at boot when given before it.
    pub fn blank_disk(&mut self, slot: &str) -> Result<(), String> {
        if self.host.is_none() {
            self.media.push((slot.into(), PendingMedia::BlankDisk));
            return Ok(());
        }
        self.host_mut()?.blank_disk(slot)
    }
    /// Queues a physical machine key.
    ///
    /// # Errors
    /// requires a booted machine.
    pub fn key(&mut self, name: &str, pressed: bool) -> Result<(), String> {
        self.host_mut()?.input(InputEvent::Key {
            name: name.to_owned().into(),
            pressed,
        });
        Ok(())
    }
    /// Queues controller-one input.
    ///
    /// # Errors
    /// requires a booted machine.
    pub fn button(&mut self, name: &str, pressed: bool) -> Result<(), String> {
        self.button_on_port(1, name, pressed)
    }
    /// Queues a control on a numbered input port. Ports are the numbers
    /// printed on the machine, and 0 is its primary joystick (Kempston on a
    /// Spectrum), per `decisions/joystick-port-numbering.md`.
    ///
    /// # Errors
    /// requires a booted machine.
    pub fn button_on_port(&mut self, port: u8, name: &str, pressed: bool) -> Result<(), String> {
        self.host_mut()?.input(InputEvent::Button {
            port,
            name: name.to_owned().into(),
            pressed,
        });
        Ok(())
    }
    /// Moves the guest mouse.
    ///
    /// # Errors
    /// requires a booted machine.
    pub fn mouse_move(&mut self, dx: i32, dy: i32) -> Result<(), String> {
        self.host_mut()?.input(InputEvent::PointerMotion {
            device: "mouse-1".into(),
            dx,
            dy,
        });
        Ok(())
    }
    /// Changes a mouse button.
    ///
    /// # Errors
    /// requires a booted machine.
    pub fn mouse_button(&mut self, button: &str, pressed: bool) -> Result<(), String> {
        self.host_mut()?.input(InputEvent::PointerButton {
            device: "mouse-1".into(),
            button: button.to_owned().into(),
            pressed,
        });
        Ok(())
    }
    /// Configures stereo sound.
    ///
    /// # Errors
    /// rejects unreasonable rates or unbooted use.
    pub fn configure_audio(&mut self, rate: u32) -> Result<(), String> {
        if !(8000..=192000).contains(&rate) {
            return Err("invalid audio sample rate".into());
        }
        self.host_mut()?.rate(rate);
        Ok(())
    }
    /// Drains interleaved stereo audio.
    ///
    /// # Errors
    /// requires a booted machine.
    pub fn audio(&mut self) -> Result<Vec<f32>, String> {
        Ok(self.host_mut()?.audio())
    }
    /// Copies RGBA pixels.
    ///
    /// # Errors
    /// requires a booted machine.
    pub fn pixels(&self) -> Result<Vec<u8>, String> {
        Ok(self.host_ref()?.pixels())
    }
    /// Picture width.
    ///
    /// # Errors
    /// requires a booted machine.
    pub fn width(&self) -> Result<u32, String> {
        Ok(self.host_ref()?.size().0)
    }
    /// Picture height.
    ///
    /// # Errors
    /// requires a booted machine.
    pub fn height(&self) -> Result<u32, String> {
        Ok(self.host_ref()?.size().1)
    }
    /// Frame period.
    ///
    /// # Errors
    /// requires a booted machine.
    pub fn frame_ms(&self) -> Result<f64, String> {
        Ok(self.host_ref()?.frame_ms())
    }
    /// Width of one picture pixel relative to its height, from the runtime's
    /// own statement of its display. Machines that state none report 1.
    ///
    /// # Errors
    /// requires a booted machine.
    pub fn pixel_aspect_ratio(&self) -> Result<f32, String> {
        Ok(self.host_ref()?.pixel_aspect_ratio())
    }
    /// Loads the inserted tape the way a person would from power-on: reset,
    /// wait for the prompt, type `LOAD ""` and press play. Returns the frames
    /// spent booting. The runtime's own autoload does the work, as it does
    /// for the browser player and `--autoload-tape`.
    ///
    /// # Errors
    /// Rejects machines without the helper (only the Spectrum has it), a
    /// missing tape, or a machine that never reaches its prompt.
    pub fn autoload_tape(&mut self, max_boot_frames: u32) -> Result<u32, String> {
        self.host_mut()?.autoload_tape(max_boot_frames)
    }
    /// Starts or stops a tape deck after the guest's load command.
    ///
    /// # Errors
    /// Requires a booted runtime with a matching transport.
    pub fn transport(&mut self, slot: &str, playing: bool) -> Result<(), String> {
        self.host_mut()?.transport(slot, playing)
    }
    /// Exports machine state, including in-memory media changes.
    /// # Errors
    /// Requires a booted runtime supporting snapshots.
    pub fn save_state(&self) -> Result<Vec<u8>, String> {
        self.host_ref()?.save_state()
    }
    /// Restores compatible machine state.
    /// # Errors
    /// Rejects invalid state or unbooted use.
    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.pointer.reset();
        self.host_mut()?.restore_state(bytes)
    }
    /// Exports a current disk image, or what has been saved to tape.
    /// # Errors
    /// Requires a supported slot with mounted media, or a recording.
    pub fn export_media(&self, slot: &str) -> Result<Vec<u8>, String> {
        self.host_ref()?.export_media(slot)
    }
    /// DOM-code to machine-key chords.
    ///
    /// # Errors
    /// requires a booted machine.
    pub fn keymap(&self) -> Result<String, String> {
        Ok(self.host_ref()?.keymap().to_string())
    }
    /// Answers a runtime query path, such as `tape.playing`, as JSON text.
    ///
    /// # Errors
    /// requires a booted machine and a path the runtime answers.
    pub fn query(&self, path: &str) -> Result<String, String> {
        Ok(self.host_ref()?.query(path)?.to_string())
    }
    /// Reads `length` bytes of memory from `address`, as the processor would
    /// see them with the ROMs and banks now paged in, and without disturbing
    /// the machine. A lesson's check reads a program's results this way.
    /// A 16-bit machine's addresses wrap round after 65535.
    ///
    /// # Errors
    /// requires a booted machine with a memory view and at most 65536 bytes.
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen(js_name = readMemory))]
    pub fn read_memory(&self, address: u32, length: u32) -> Result<Vec<u8>, String> {
        self.host_ref()?.read_memory(address, length)
    }
    /// Writes `bytes` to memory from `address`, so a page can place a program
    /// without playing its tape. ROM keeps its contents. A machine may pass
    /// a write to a hardware address on to the hardware, so keep to RAM.
    ///
    /// # Errors
    /// requires a booted machine with a memory view and at most 65536 bytes.
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen(js_name = writeMemory))]
    pub fn write_memory(&mut self, address: u32, bytes: &[u8]) -> Result<(), String> {
        self.host_mut()?.write_memory(address, bytes)
    }
}
impl Fleet {
    fn host_mut(&mut self) -> Result<&mut (dyn Host + '_), String> {
        match self.host.as_mut() {
            Some(host) => Ok(host.as_mut()),
            None => Err("boot the machine first".into()),
        }
    }
    fn host_ref(&self) -> Result<&dyn Host, String> {
        self.host
            .as_deref()
            .ok_or_else(|| "boot the machine first".into())
    }
}

#[cfg(all(test, feature = "atari-800xl"))]
mod tests {
    use super::*;
    #[test]
    fn atari_browser_pacing_uses_colour_clocks() {
        for (variant, expected_ms) in [("atari-800xl-ntsc", 16.6882), ("atari-800xl-pal", 20.0557)]
        {
            let mut machine = Fleet::new("atari-800xl", variant).expect("variant");
            machine.boot().expect("optional firmware");
            assert!((machine.frame_ms().expect("booted") - expected_ms).abs() < 0.001);
            assert_eq!(machine.advance(10.0).expect("advance"), 0);
            assert_eq!(machine.advance(11.0).expect("advance"), 1);
        }
    }
}
#[cfg(all(test, feature = "nintendo-game-boy"))]
mod media_before_boot_tests {
    use super::*;

    pub(super) const CARTRIDGE: &[u8] = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../test-data/synthetic-cartridges/nintendo-game-boy-logo.gb"
    ));

    /// `Some(true)` loads the cartridge before boot, `Some(false)` after,
    /// `None` not at all.
    fn frames(before_boot: Option<bool>) -> Vec<Vec<u8>> {
        let mut machine = Fleet::new("nintendo-game-boy", "dmg").expect("compiled variant");
        if before_boot == Some(true) {
            machine
                .load("cartridge", CARTRIDGE)
                .expect("held until boot");
        }
        machine.boot().expect("needs no firmware");
        if before_boot == Some(false) {
            machine.load("cartridge", CARTRIDGE).expect("cartridge");
        }
        (0..60)
            .map(|_| {
                machine.step().expect("step");
                machine.pixels().expect("pixels")
            })
            .collect()
    }

    /// Media given before boot is in the machine before its first frame,
    /// so the run matches one loaded straight after boot.
    #[test]
    fn media_given_before_boot_is_in_place_for_the_first_frame() {
        let held = frames(Some(true));
        assert_eq!(held, frames(Some(false)));
        assert_ne!(
            held,
            frames(None),
            "the cartridge should change the picture"
        );
    }

    /// A slot the machine does not have is reported when boot inserts it.
    #[test]
    fn media_given_before_boot_is_checked_at_boot() {
        let mut machine = Fleet::new("nintendo-game-boy", "dmg").expect("compiled variant");
        machine
            .load("no-such-slot", CARTRIDGE)
            .expect("held until boot");
        assert!(machine.boot().is_err());
        assert!(machine.step().is_err(), "a failed boot leaves no machine");
    }
}

#[cfg(all(test, feature = "nintendo-game-boy"))]
mod memory_tests {
    use super::*;

    const WORK_RAM: u32 = 0xC000;

    /// The Game Boy has no memory to read until a cartridge is in.
    fn booted() -> Fleet {
        let mut machine = Fleet::new("nintendo-game-boy", "dmg").expect("compiled variant");
        machine.boot().expect("needs no firmware");
        assert_eq!(
            machine.read_memory(WORK_RAM, 1),
            Err(NO_MEMORY_VIEW.to_owned())
        );
        machine
            .load("cartridge", super::media_before_boot_tests::CARTRIDGE)
            .expect("cartridge");
        machine
    }

    #[test]
    fn bytes_written_to_ram_read_back_from_their_own_addresses() {
        let mut machine = booted();
        machine.write_memory(WORK_RAM, &[0; 6]).expect("RAM");
        machine
            .write_memory(WORK_RAM + 1, &[1, 2, 3, 4])
            .expect("RAM");
        assert_eq!(
            machine.read_memory(WORK_RAM, 6).expect("RAM"),
            [0, 1, 2, 3, 4, 0]
        );
        assert!(machine.read_memory(WORK_RAM, 0).expect("none").is_empty());
    }

    #[test]
    fn a_memory_range_is_checked_before_anything_is_touched() {
        let mut machine = booted();
        assert_eq!(machine.read_memory(0, 0x1_0000).expect("all").len(), 65536);
        assert!(machine.read_memory(0, 0x1_0001).is_err());
        assert!(machine.read_memory(u32::MAX, 2).is_err());
        assert!(machine.write_memory(0, &[0; 0x1_0001]).is_err());
        assert!(machine.write_memory(u32::MAX, &[0; 2]).is_err());
    }

    #[test]
    fn memory_needs_a_booted_machine() {
        let mut machine = Fleet::new("nintendo-game-boy", "dmg").expect("compiled variant");
        assert!(machine.read_memory(WORK_RAM, 1).is_err());
        assert!(machine.write_memory(WORK_RAM, &[1]).is_err());
    }
}

#[cfg(test)]
mod pointer_tests {
    use super::*;

    const LORES: (f64, f64) = (0.5, 0.5);

    fn at(x: f64, y: f64) -> Option<GuestPointer> {
        Some(GuestPointer {
            at: (x, y),
            counts_per_pixel: LORES,
        })
    }

    #[test]
    fn a_known_pointer_is_moved_toward_the_cursor_in_its_counts() {
        let mut sync = PointerSync::default();
        sync.set_target(Some((300.0, 100.0)));
        // 200 pixels at half a count each is 100 counts; nine tenths of it.
        assert_eq!(
            pointer_correction(&mut sync, at(100.0, 100.0)),
            Some(InputEvent::PointerMotion {
                device: "mouse-1".into(),
                dx: 90,
                dy: 0,
            })
        );
    }

    #[test]
    fn nothing_is_sent_without_a_cursor_or_a_pointer() {
        let mut sync = PointerSync::default();
        assert_eq!(pointer_correction(&mut sync, at(0.0, 0.0)), None);
        sync.set_target(Some((300.0, 100.0)));
        // Hidden for a second, longer than a desktop takes to redraw.
        for _ in 0..50 {
            assert_eq!(pointer_correction(&mut sync, None), None);
        }
        assert!(!sync.is_active(), "a vanished pointer stops the loop");
    }
}

/// The browser path end to end on EmuTOS, without a browser: the page's
/// calls in the order it makes them.
#[cfg(all(test, feature = "atari-st"))]
mod st_pointer_tests {
    use super::*;

    fn emutos() -> Option<Vec<u8>> {
        let home = std::env::var_os("HOME")?;
        let path = std::path::Path::new(&home).join(".emu198x/test-data/emutos/etos192us.img");
        std::fs::read(path).ok()
    }

    #[test]
    fn gems_pointer_follows_the_page_cursor() {
        let Some(tos) = emutos() else {
            emu198x_test_skip::skip!("EmuTOS 192K image not in ~/.emu198x/test-data/emutos");
        };
        let mut machine = Fleet::new("atari-st", "520st-pal").expect("variant");
        machine
            .firmware(runtime_atari_st::TOS_FIRMWARE_ID, &tos)
            .expect("TOS");
        machine.boot().expect("boot");
        let frame_ms = machine.frame_ms().expect("booted");
        let run = |machine: &mut Fleet, frames: u32| {
            for _ in 0..frames {
                assert_eq!(machine.advance(frame_ms).expect("advance"), 1);
            }
        };
        run(&mut machine, 50 * 12);
        assert_eq!(machine.guest_pointer().expect("booted"), None);
        assert!(!machine.pointer_target(400.0, 150.0).expect("booted"));
        // Captured movement shows GEM's variables are live.
        for _ in 0..3 {
            machine.mouse_move(4, 3).expect("booted");
            run(&mut machine, 1);
        }
        assert!(machine.guest_pointer().expect("booted").is_some());
        for (x, y) in [(400.0, 150.0), (65.0, 29.5), (321.3, 77.7)] {
            assert!(machine.pointer_target(x, y).expect("booted"));
            run(&mut machine, 40);
            let guest = machine.guest_pointer().expect("booted").expect("pointer");
            // Half a count: one framebuffer pixel across in low resolution.
            assert!((guest[0] - x).abs() <= 1.0, "x {} for {x}", guest[0]);
            assert!((guest[1] - y).abs() <= 0.5, "y {} for {y}", guest[1]);
        }
        // Leaving stops the loop and leaves the pointer where it is.
        assert!(machine.pointer_target(10.0, 10.0).expect("booted"));
        machine.pointer_leave();
        let before = machine.guest_pointer().expect("booted");
        run(&mut machine, 10);
        assert_eq!(machine.guest_pointer().expect("booted"), before);
    }
}

#[cfg(all(test, feature = "msx", feature = "msx2"))]
mod msx_board_catalogue_tests {
    use super::*;

    #[test]
    fn generation_routes_expose_only_their_named_boards() {
        for (family, expected) in [
            (
                "msx",
                &[
                    "sony-hb-10p",
                    "toshiba-hx-10",
                    "mitsubishi-ml-f80",
                    "yamaha-cx5m",
                    "mitsubishi-ml-fx1",
                    "sony-hb-10",
                ][..],
            ),
            (
                "msx2",
                &[
                    "philips-vg-8235",
                    "sony-hb-f1",
                    "panasonic-fs-a1",
                    "sony-hb-f1xd",
                ][..],
            ),
        ] {
            let entries: Vec<_> = catalogue()
                .into_iter()
                .filter(|e| e["family"] == family)
                .collect();
            let ids: Vec<_> = entries
                .iter()
                .map(|e| e["id"].as_str().expect("profile ID"))
                .collect();
            assert_eq!(ids, expected);
            for id in expected {
                Fleet::new(family, id).expect("named profile is selectable");
            }
        }
        for id in [
            "microsoft-msx1-ntsc",
            "microsoft-msx1-pal",
            "microsoft-msx2-ntsc",
            "microsoft-msx2-pal",
        ] {
            for family in ["msx", "msx2"] {
                assert!(Fleet::new(family, id).is_err());
            }
        }
        assert!(Fleet::new("msx", "sony-hb-f1").is_err());
        assert!(Fleet::new("msx2", "sony-hb-10p").is_err());
    }

    #[test]
    fn a_blank_tape_goes_in_and_exports_only_once_something_is_saved() {
        let mut fleet = Fleet::new("msx", "toshiba-hx-10").expect("board");
        fleet
            .firmware("msx1-bios", &vec![0x76; 32768])
            .expect("BIOS");
        fleet.blank_tape("tape-1").expect("before boot");
        fleet.boot().expect("boot");
        fleet.blank_tape("tape-1").expect("after boot");
        assert_eq!(
            fleet.export_media("tape-1"),
            Err("Nothing to export from this slot".to_owned())
        );
    }

    #[test]
    fn a_blank_disk_goes_in_formatted() {
        let mut msx = Fleet::new("msx2", "sony-hb-f1xd").expect("board");
        for (id, size) in [
            ("msx1-bios", 0x8000),
            ("msx2-sub-rom", 0x4000),
            ("msx-disk-rom", 0x4000),
        ] {
            msx.firmware(id, &vec![0x76; size]).expect("ROM");
        }
        msx.blank_disk("disk-1").expect("before boot");
        msx.boot().expect("boot");
        let disk = msx.export_media("disk-1").expect("a disk");
        assert_eq!(disk.len(), 737_280, "both sides");
        assert_eq!(disk[0x200], 0xF9, "a FAT for a 720 KB disk");
        msx.blank_disk("disk-1").expect("after boot");
        assert!(msx.blank_disk("tape-1").is_err(), "a tape isn't a disk");
        assert!(msx.blank_tape("disk-1").is_err(), "a disk isn't a tape");
    }

    #[test]
    fn a_disk_can_be_taken_out_again() {
        let mut fleet = Fleet::new("msx2", "philips-vg-8235").expect("board");
        for (id, size) in [
            ("msx1-bios", 0x8000),
            ("msx2-sub-rom", 0x4000),
            ("msx-disk-rom", 0x4000),
        ] {
            fleet.firmware(id, &vec![0x76; size]).expect("ROM");
        }
        fleet.boot().expect("boot");
        assert!(fleet.export_media("disk-1").is_err(), "no disk");
        let image = vec![0x11; 368_640];
        fleet.load("disk-1", &image).expect("disk");
        assert_eq!(fleet.export_media("disk-1"), Ok(image));
    }
}
