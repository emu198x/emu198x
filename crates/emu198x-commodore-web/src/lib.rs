//! Firmware-free, canvas-free C64/A500 prototype. The same binding runs natively
//! for comparison; the browser owns file selection, presentation and workers.
use common_commodore_amiga_ocs::ExtendedRomWindow;
use emu198x_pointer::PointerSync;
use emu198x_runtime_commodore_c64::{C64Runtime, Model as C64Model};
use emu198x_shell::{
    ControlCommand, InputEvent, MachineCore as _, MediaKind, MediaTransportAction,
    MediaTransportCommand,
};
use emu198x_web::WebMachine;
use runtime_commodore_amiga::{AmigaA500Rev5PalRuntime, AmigaRuntimeKind, Model as AmigaModel};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = console, js_name = error)]
    fn report_panic(message: &str);
}

/// Reports a useful panic message before a WASM trap reaches the worker.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen(start)]
pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| report_panic(&info.to_string())));
}

/// The bytes of a TAP image before its pulses.
const TAP_HEADER_LENGTH: usize = 20;

enum Machine {
    C64(Box<WebMachine<C64Runtime>>),
    Amiga(Box<WebMachine<AmigaRuntimeKind>>),
}

// Only the binding dispatches here; emulation, pacing, conversion and buffering
// remain in WebMachine. Neither machine needs another FamilyRuntime adapter.
macro_rules! with_machine {
    ($this:expr, $machine:ident, $body:expr) => {
        match $this {
            Machine::C64($machine) => $body,
            Machine::Amiga($machine) => $body,
        }
    };
}

/// One PAL breadbin C64 or PAL A500 + A501, with user-selected firmware.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub struct Commodore {
    machine: Machine,
    /// Keeps the Amiga's own mouse pointer under the page's cursor.
    pointer: PointerSync,
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
impl Commodore {
    /// Creates a PAL C64. An empty drive image means no 1541 is attached.
    /// # Errors
    /// Rejects firmware with invalid lengths.
    pub fn c64(kernal: &[u8], basic: &[u8], chargen: &[u8], drive: &[u8]) -> Result<Self, String> {
        let runtime = C64Runtime::new(
            C64Model::C64PalBreadbin,
            kernal.to_vec(),
            basic.to_vec(),
            chargen.to_vec(),
            (!drive.is_empty()).then(|| drive.to_vec()),
        )
        .map_err(|e| e.to_string())?;
        Ok(Self {
            machine: Machine::C64(Box::new(WebMachine::new(runtime))),
            pointer: PointerSync::default(),
        })
    }

    /// Creates a PAL A500 + A501: 512 KiB chip, 512 KiB slow RAM and RTC.
    /// # Errors
    /// Rejects firmware with an invalid length.
    pub fn amiga(kickstart: &[u8]) -> Result<Self, String> {
        Self::build_amiga(kickstart, None)
    }

    /// Creates the same A500 + A501 with both AROS m68k ROM windows fitted.
    /// The main ROM maps at $F80000 and the extension at $E00000, following
    /// the existing machine crate's AROS boot test. Restart recreates both.
    /// # Errors
    /// Rejects anything other than two 512 KiB ROM images.
    pub fn amiga_aros(main_rom: &[u8], extended_rom: &[u8]) -> Result<Self, String> {
        if main_rom.len() != 512 * 1024 || extended_rom.len() != 512 * 1024 {
            return Err("AROS requires the matching 512 KiB main and extended ROM images".into());
        }
        Self::build_amiga(main_rom, Some(extended_rom))
    }

    /// Exports machine state and modified media.
    /// # Errors
    /// Returns runtime serialisation errors.
    pub fn save_state(&self) -> Result<Vec<u8>, String> {
        with_machine!(&self.machine, m, m.save_state()).map_err(|e| e.to_string())
    }
    /// Restores a compatible saved machine.
    /// # Errors
    /// Rejects invalid or incompatible state.
    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.pointer.reset();
        with_machine!(&mut self.machine, m, m.restore_state(bytes)).map_err(|e| e.to_string())
    }
    /// Exports a working disk image, or what has been saved to a blank tape,
    /// to a new downloadable file.
    /// # Errors
    /// Requires a loaded disk in the specified slot, or a recording.
    pub fn export_media(&self, slot: &str) -> Result<Vec<u8>, String> {
        use runtime_commodore_amiga::AmigaMachine;
        let bytes = match (&self.machine, slot) {
            (Machine::C64(m), "drive-8") => m.runtime().flush_drive8_image(),
            // A tape nothing has been saved on is a TAP header alone.
            (Machine::C64(m), "tape-1") => m
                .runtime()
                .flush_tape_image()?
                .filter(|tap| tap.len() > TAP_HEADER_LENGTH),
            (Machine::Amiga(m), "floppy-0") => match m.runtime() {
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
            },
            _ => None,
        };
        bytes.ok_or_else(|| "Nothing to export from this slot".into())
    }
    /// Advances using the shared bounded wall-clock pacer.
    /// # Errors
    /// Returns a runtime execution failure.
    pub fn advance(&mut self, elapsed_ms: f64) -> Result<u32, String> {
        let frames = with_machine!(&mut self.machine, m, m.advance(elapsed_ms))
            .map_err(|e| e.to_string())?;
        if frames > 0
            && let Machine::Amiga(m) = &mut self.machine
        {
            let runtime = m.runtime();
            let scale = runtime.mouse_counts_per_pixel();
            if let Some((dx, dy)) = self.pointer.after_frame(runtime.mouse_pointer(), scale) {
                m.queue_input(InputEvent::PointerMotion {
                    device: "mouse-1".into(),
                    dx,
                    dy,
                });
            }
        }
        Ok(frames)
    }

    /// Where the Amiga's own mouse pointer is, `[x, y]` in framebuffer
    /// pixels, or `None` with no pointer on screen and on the C64. While it
    /// is known, the page can hide its cursor over the screen and send
    /// [`pointer_target`](Self::pointer_target) instead of captured movement.
    pub fn guest_pointer(&self) -> Option<Vec<f64>> {
        let Machine::Amiga(m) = &self.machine else {
            return None;
        };
        m.runtime().mouse_pointer().map(|(x, y)| vec![x, y])
    }

    /// The page's cursor is at `x`, `y` in framebuffer pixels. While the
    /// Amiga's pointer is known, each `advance` sends the mouse counts that
    /// bring it there. Returns whether it is following, so the page knows to
    /// fall back to captured movement when it is not.
    pub fn pointer_target(&mut self, x: f64, y: f64) -> bool {
        if self.guest_pointer().is_none() {
            self.pointer.reset();
            return false;
        }
        self.pointer.set_target(Some((x, y)));
        true
    }

    /// The page's cursor left the screen: the pointer stays where it is.
    pub fn pointer_leave(&mut self) {
        self.pointer.reset();
    }

    /// Runs exactly one frame for measurement and native/WASM comparison.
    /// # Errors
    /// Returns a runtime execution failure.
    pub fn step(&mut self) -> Result<(), String> {
        with_machine!(&mut self.machine, m, m.run_one_frame()).map_err(|e| e.to_string())
    }

    /// Queues a machine key name, returning whether it is recognised.
    pub fn key(&mut self, name: &str, pressed: bool) -> bool {
        with_machine!(&mut self.machine, m, m.queue_key(name.to_owned(), pressed))
    }

    /// Queues a direction or fire on control port 2.
    /// # Errors
    /// Rejects unknown controls.
    pub fn joystick(&mut self, name: &str, pressed: bool) -> Result<(), String> {
        if !matches!(name, "up" | "down" | "left" | "right" | "fire") {
            return Err(format!("unknown joystick control: {name}"));
        }
        let event = InputEvent::Button {
            port: 2,
            name: name.to_owned().into(),
            pressed,
        };
        with_machine!(&mut self.machine, m, m.queue_input(event));
        Ok(())
    }

    /// Moves the Amiga mouse; returns false on the C64.
    pub fn mouse_move(&mut self, dx: i32, dy: i32) -> bool {
        let Machine::Amiga(m) = &mut self.machine else {
            return false;
        };
        m.queue_input(InputEvent::PointerMotion {
            device: "mouse-1".into(),
            dx,
            dy,
        });
        true
    }

    /// Changes an Amiga mouse button; rejects unknown buttons and C64 use.
    pub fn mouse_button(&mut self, button: &str, pressed: bool) -> bool {
        if !matches!(button, "left" | "right" | "middle") {
            return false;
        }
        let Machine::Amiga(m) = &mut self.machine else {
            return false;
        };
        m.queue_input(InputEvent::PointerButton {
            device: "mouse-1".into(),
            button: button.to_owned().into(),
            pressed,
        });
        true
    }

    /// Mounts a C64 D64/G64/TAP or an Amiga ADF or DMS. C64 PRG imports use the existing
    /// direct RAM loader, after boot; type RUN or SYS afterwards as appropriate.
    /// # Errors
    /// Rejects unsupported formats, malformed media and absent drive firmware.
    pub fn load(&mut self, format: &str, bytes: &[u8]) -> Result<(), String> {
        match (&mut self.machine, format) {
            (Machine::C64(m), "prg") => m.runtime_mut().load_prg_bytes(bytes).map(|_| ()),
            (Machine::C64(m), "d64" | "g64") => m
                .load_media_copy("drive-8", MediaKind::Disk, bytes)
                .map_err(|e| e.to_string()),
            // Write-protected: a writable tape is a blank one to record on.
            (Machine::C64(m), "tap") => m
                .load_media_bytes("tape-1", MediaKind::Tape, bytes)
                .map_err(|e| e.to_string()),
            (Machine::Amiga(m), "adf" | "dms") => m
                .load_media_copy("floppy-0", MediaKind::Disk, bytes)
                .map_err(|e| e.to_string()),
            _ => Err(format!(
                "unsupported media format for this machine: {format}"
            )),
        }
    }

    /// Puts a blank tape in the C64's recorder to SAVE onto.
    /// # Errors
    /// Rejects other slots, and the Amiga.
    pub fn blank_tape(&mut self, slot: &str) -> Result<(), String> {
        match (&mut self.machine, slot) {
            (Machine::C64(m), "tape-1") => m
                .load_media_copy(slot, MediaKind::Tape, &[])
                .map_err(|e| e.to_string()),
            _ => Err(format!("not a tape recorder: {slot}")),
        }
    }

    /// Puts a blank formatted disk in the C64's 1541.
    /// # Errors
    /// Rejects other slots, the Amiga, and a C64 without its 1541 ROM.
    pub fn blank_disk(&mut self, slot: &str) -> Result<(), String> {
        match (&mut self.machine, slot) {
            (Machine::C64(m), "drive-8") => {
                let disk = format198x_commodore_c64_d64::master("BLANK", "01", &[])
                    .map_err(|e| e.to_string())?;
                m.load_media_copy(slot, MediaKind::Disk, &disk)
                    .map_err(|e| e.to_string())
            }
            _ => Err(format!("no blank disk for this slot: {slot}")),
        }
    }

    /// Presses PLAY on the C64's recorder, or RECORD & PLAY with a blank tape,
    /// or stops it.
    /// # Errors
    /// Rejects other slots, and the Amiga.
    pub fn transport(&mut self, slot: &str, playing: bool) -> Result<(), String> {
        let Machine::C64(m) = &mut self.machine else {
            return Err("this machine has no tape recorder".into());
        };
        let action = if playing {
            MediaTransportAction::Start
        } else {
            MediaTransportAction::Stop
        };
        m.runtime_mut()
            .command(&ControlCommand::MediaTransport(MediaTransportCommand::new(
                slot.to_owned(),
                action,
            )))
            .map_err(|e| e.to_string())
    }

    /// Configures interleaved stereo output at the browser's audio rate.
    /// # Errors
    /// Rejects unreasonable rates before allocating a buffer.
    pub fn configure_audio(&mut self, rate: u32) -> Result<(), String> {
        if !(8_000..=192_000).contains(&rate) {
            return Err("invalid audio sample rate".into());
        }
        with_machine!(
            &mut self.machine,
            m,
            m.configure_audio(rate, 2, rate as usize / 2)
        );
        Ok(())
    }

    /// Drains interleaved stereo samples; call configure_audio before playback.
    pub fn audio(&mut self) -> Vec<f32> {
        with_machine!(&mut self.machine, m, m.audio_drain())
    }

    /// Copies the current RGBA frame across the WASM boundary.
    pub fn pixels(&self) -> Vec<u8> {
        with_machine!(&self.machine, m, m.frame_rgba().to_vec())
    }
    /// Pixel width relative to height, from the selected runtime.
    pub fn pixel_aspect_ratio(&self) -> f32 {
        with_machine!(&self.machine, m, m.pixel_aspect_ratio())
    }
    /// Current frame width; zero until the first frame arrives.
    pub fn width(&self) -> u32 {
        with_machine!(&self.machine, m, m.frame_size().0)
    }
    /// Current frame height; zero until the first frame arrives.
    pub fn height(&self) -> u32 {
        with_machine!(&self.machine, m, m.frame_size().1)
    }
    /// Native frame duration derived from the selected profile.
    pub fn frame_ms(&self) -> f64 {
        with_machine!(&self.machine, m, m.frame_ms())
    }
}

impl Commodore {
    fn build_amiga(firmware: &[u8], extended: Option<&[u8]>) -> Result<Self, String> {
        let mut runtime =
            AmigaA500Rev5PalRuntime::new(AmigaModel::A500OcsPalA501, firmware.to_vec())
                .map_err(|e| e.to_string())?;
        if let Some(image) = extended {
            runtime
                .machine_mut()
                .install_extended_rom(ExtendedRomWindow::E00000, image.to_vec());
        }
        Ok(Self {
            machine: Machine::Amiga(Box::new(WebMachine::new(AmigaRuntimeKind::A500Rev5Pal(
                runtime,
            )))),
            pointer: PointerSync::default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_c64_has_no_pointer_to_follow() {
        let mut machine =
            Commodore::c64(&[0; 8192], &[0; 8192], &[0; 4096], &[]).expect("valid sizes");
        assert_eq!(machine.guest_pointer(), None);
        assert!(!machine.pointer_target(10.0, 10.0));
        machine.pointer_leave();
    }

    #[test]
    fn the_amiga_takes_a_dms_disk_and_says_when_it_is_cut_short() {
        // The header of an archive of cylinder 0, then that cylinder stored as
        // it is: all zeros, so its sum and CRC are zero too.
        let mut archive = b"DMS!".to_vec();
        archive.resize(56, 0);
        archive.extend(b"TR\0\0\0\0\x2C\0\x2C\0\x2C\0\0\0\0\0\0\0");
        let crc = archive[56..].iter().fold(0u16, |crc, &byte| {
            (0..8).fold(crc ^ u16::from(byte), |crc, _| {
                crc >> 1 ^ if crc & 1 == 1 { 0xA001 } else { 0 }
            })
        });
        archive.extend(crc.to_be_bytes());
        archive.resize(archive.len() + 0x2C00, 0);
        let mut machine = Commodore::amiga(&vec![0; 256 * 1024]).expect("valid firmware size");
        machine.load("dms", &archive).expect("the disk opens");
        let error = machine
            .load("dms", &archive[..5000])
            .expect_err("cut short");
        assert!(error.contains("DMS archive"), "{error}");
    }

    #[test]
    fn a_blank_tape_goes_in_the_c64() {
        let mut machine =
            Commodore::c64(&[0; 8192], &[0; 8192], &[0; 4096], &[]).expect("valid sizes");
        assert!(machine.export_media("tape-1").is_err(), "no tape");
        machine.blank_tape("tape-1").expect("a blank tape");
        assert!(machine.export_media("tape-1").is_err(), "nothing saved");
        machine.transport("tape-1", true).expect("RECORD & PLAY");
        machine.transport("tape-1", false).expect("STOP");
        assert!(machine.load("tap", b"not a tape").is_err());
        assert!(machine.blank_tape("drive-8").is_err());
        assert!(machine.blank_disk("drive-8").is_err(), "no 1541 ROM");
    }

    #[test]
    fn a_blank_disk_goes_in_a_c64_with_a_1541() {
        let mut machine =
            Commodore::c64(&[0; 8192], &[0; 8192], &[0; 4096], &[0; 16384]).expect("valid sizes");
        machine.blank_disk("drive-8").expect("a blank disk");
        let disk = machine.export_media("drive-8").expect("the disk");
        assert_eq!(disk.len(), 174_848);
        // The directory track, the DOS version and the name.
        assert_eq!(disk[0x16500..0x16503], [18, 1, 0x41]);
        assert_eq!(&disk[0x16590..0x16595], b"BLANK");
    }

    #[test]
    fn malformed_firmware_is_rejected() {
        assert!(Commodore::c64(&[], &[], &[], &[]).is_err());
        assert!(Commodore::amiga(&[0; 16]).is_err());
        assert!(Commodore::amiga_aros(&vec![0; 512 * 1024], &[]).is_err());
    }

    #[test]
    fn browser_default_fits_a501_ram_and_decodes_the_clock() {
        let machine = Commodore::amiga(&vec![0; 256 * 1024]).expect("valid firmware size");
        let Machine::Amiga(web) = machine.machine else {
            panic!("Amiga binding");
        };
        let AmigaRuntimeKind::A500Rev5Pal(runtime) = web.runtime() else {
            panic!("OCS model");
        };
        assert_eq!(runtime.ram_config().chip_kb, 512);
        assert_eq!(runtime.ram_config().slow_kb, 512);
        assert!(runtime.machine().gary().rtc_present());
        assert_eq!(
            runtime.machine().gary().decode(0xDC0000),
            common_commodore_amiga_ocs::ChipSelect::Rtc
        );
    }

    #[test]
    fn aros_constructor_maps_the_extended_rom_and_keeps_the_clock() {
        let main = vec![0; 512 * 1024];
        let ext = vec![0x5a; 512 * 1024];
        let machine = Commodore::amiga_aros(&main, &ext).expect("matched image sizes");
        let Machine::Amiga(web) = machine.machine else {
            panic!("Amiga binding");
        };
        let AmigaRuntimeKind::A500Rev5Pal(runtime) = web.runtime() else {
            panic!("OCS model");
        };
        assert_eq!(runtime.machine().read_word(0xE00000), 0x5a5a);
        assert!(runtime.machine().gary().rtc_present());
    }
}
