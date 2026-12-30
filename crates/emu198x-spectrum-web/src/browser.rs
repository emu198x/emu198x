//! The browser boundary: the `Spectrum` class JavaScript sees.
//!
//! Compiled only for `wasm32`. Everything here names a browser type, so on a
//! native build there is nothing to compile. Canvas-free constructors also
//! work in a Web Worker; canvas presentation stays optional. The key mapping in the
//! parent module stays target-independent so its tests run everywhere.
//!
//! Presentation is a 2-D canvas blit. The GPU path renders through the same
//! WGSL shader as the native app and would bring the CRT and LCD filters with
//! it, but it costs about 2.5 MB of wasm (#1414). This path is pixel-exact and
//! is the one a lesson page can afford.

use emu198x_runtime_sinclair_zx_spectrum::{
    Model, SpectrumLiveAccess, SpectrumRuntimeKind, SpectrumSessionQueryProvider, tap_key,
};
use emu198x_shell::{DebugPrimitives, MediaKind, SessionDriver, debug_info::SourceLine};
use emu198x_web::{RewindProgress, WebMachine};
use wasm_bindgen::{Clamped, prelude::*};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, ImageData};

use crate::{parse_snapshot, source_debug::SourceDebug, spectrum_key_name};

/// The machine built when a page does not name one.
const DEFAULT_MODEL: Model = Model::SpectrumIssue3Ram48kPal;

/// A ZX Spectrum with optional canvas presentation.
#[wasm_bindgen]
pub struct Spectrum {
    machine: WebMachine<SpectrumRuntimeKind, SpectrumSessionQueryProvider>,
    model: Model,
    presentation: Option<CanvasPresentation>,
    trace_screen_writes: Option<(u16, u16)>,
    routine_stop: Option<u16>,
    routine_trace: serde_json::Value,
    source_debug: Option<SourceDebug>,
    rewind_build: Option<String>,
}

struct CanvasPresentation {
    canvas: HtmlCanvasElement,
    context: CanvasRenderingContext2d,
}

/// An in-memory replay checkpoint tied to a Spectrum model and host build.
#[wasm_bindgen]
pub struct SpectrumReplayCheckpoint {
    build: String,
    model: Model,
    state: Vec<u8>,
}

#[wasm_bindgen]
impl Spectrum {
    /// Exports the current machine state.
    pub fn save_state(&self) -> Result<Vec<u8>, JsError> {
        self.machine
            .save_state()
            .map_err(|e| JsError::new(&e.to_string()))
    }
    /// Restores compatible machine state, clearing pending host input/audio.
    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), JsError> {
        self.restore_runtime_state(bytes)?;
        self.rewind_build = None;
        Ok(())
    }

    /// Save an in-memory checkpoint for the build registered by `startRewind`.
    ///
    /// # Errors
    /// Requires a registered build and a serialisable runtime state.
    #[wasm_bindgen(js_name = saveReplayCheckpoint)]
    pub fn save_replay_checkpoint(&self) -> Result<SpectrumReplayCheckpoint, JsError> {
        let build = self.replay_build()?;
        Ok(SpectrumReplayCheckpoint {
            build: build.to_owned(),
            model: self.model,
            state: self.save_state()?,
        })
    }

    /// Restore a checkpoint from the same build and model. The registered
    /// build is retained and rewind history is cleared.
    ///
    /// # Errors
    /// Rejects a missing or mismatched build or model before restoring state.
    #[wasm_bindgen(js_name = restoreReplayCheckpoint)]
    pub fn restore_replay_checkpoint(
        &mut self,
        checkpoint: &SpectrumReplayCheckpoint,
    ) -> Result<(), JsError> {
        if self.replay_build()? != checkpoint.build {
            return Err(JsError::new("replay checkpoint belongs to another build"));
        }
        if self.model.variant_id() != checkpoint.model.variant_id() {
            return Err(JsError::new("replay checkpoint belongs to another model"));
        }
        self.restore_runtime_state(&checkpoint.state)
    }

    /// Start a rewind history for the current build. The identifier belongs
    /// to the host and travels with the reported frame range.
    ///
    /// # Errors
    /// Returns a JavaScript error if the runtime cannot save the initial state.
    #[wasm_bindgen(js_name = startRewind)]
    pub fn start_rewind(&mut self, build: String) -> Result<(), JsError> {
        self.machine
            .start_rewind()
            .map_err(|e| JsError::new(&e.to_string()))?;
        self.rewind_build = Some(build);
        Ok(())
    }

    /// Returns the current model, build and inclusive frame range as JSON.
    /// A history that cannot yet render a retained frame returns `null`.
    #[wasm_bindgen(js_name = rewindRange)]
    #[must_use]
    pub fn rewind_range(&self) -> String {
        match (self.rewind_build.as_deref(), self.machine.rewind_range()) {
            (Some(build), Some(range)) => serde_json::json!({
                "model": self.model.variant_id(), "build": build,
                "first": range.first, "last": range.last,
            })
            .to_string(),
            _ => "null".to_owned(),
        }
    }

    /// Begin seeking to a retained frame of the current build.
    ///
    /// # Errors
    /// Returns a JavaScript error for an unavailable frame or restore failure.
    #[wasm_bindgen(js_name = beginRewind)]
    pub fn begin_rewind(&mut self, frame: u32) -> Result<String, JsError> {
        let progress = self
            .machine
            .begin_rewind(frame)
            .map_err(|e| JsError::new(&e.to_string()))?;
        self.machine.runtime_mut().start_instruction_observation();
        Ok(rewind_progress(progress))
    }

    /// Replay a small batch and return its progress as JSON. Call again on a
    /// later browser turn until `done` is true.
    ///
    /// # Errors
    /// Returns a JavaScript error if replay or drawing fails.
    #[wasm_bindgen(js_name = advanceRewind)]
    pub fn advance_rewind(&mut self) -> Result<String, JsError> {
        let progress = self
            .machine
            .advance_rewind()
            .map_err(|e| JsError::new(&e.to_string()))?;
        if progress.frame == progress.target {
            self.draw()?;
        }
        Ok(rewind_progress(progress))
    }

    /// Cancel a seek between batches and return to its starting state.
    ///
    /// # Errors
    /// Returns a JavaScript error if the starting state cannot be restored.
    #[wasm_bindgen(js_name = cancelRewind)]
    pub fn cancel_rewind(&mut self) -> Result<bool, JsError> {
        let cancelled = self
            .machine
            .cancel_rewind()
            .map_err(|e| JsError::new(&e.to_string()))?;
        if cancelled {
            self.machine.runtime_mut().start_instruction_observation();
        }
        Ok(cancelled)
    }
    /// Builds a 48K attached to `canvas`, from ROM bytes the page supplies.
    ///
    /// Async even though nothing here awaits: adopting the GPU path (#1414)
    /// needs an adapter, and acquiring one is async. Shipping this synchronous
    /// would make that a breaking change for every consumer.
    ///
    /// The canvas's drawing buffer is resized to the machine's picture and the
    /// page keeps control of the displayed size through CSS. Pair it with
    /// `image-rendering: pixelated` or the browser will blur the pixels.
    ///
    /// # Errors
    ///
    /// Returns a JavaScript error if the ROM is not a valid 48K image or the
    /// canvas has no 2-D context.
    pub async fn create(canvas: HtmlCanvasElement, rom: Vec<u8>) -> Result<Spectrum, JsError> {
        Self::create_model(canvas, DEFAULT_MODEL.variant_id(), rom).await
    }

    /// Builds the model `id` names, attached to `canvas`.
    ///
    /// The ids are `spectrum_issue3_48k` (the 48K `create` builds),
    /// `spectrum_128k`, `spectrum_plus2`, `spectrum_plus2a`,
    /// `spectrum_plus2b`, `spectrum_plus3` and `pentagon_128`. `rom` is the
    /// machine's 16 KB ROM pages in order, joined into one image.
    ///
    /// # Errors
    ///
    /// Returns a JavaScript error for an unknown id, a ROM image of the wrong
    /// size, or a canvas with no 2-D context.
    #[allow(clippy::unused_async)]
    #[wasm_bindgen(js_name = createModel)]
    pub async fn create_model(
        canvas: HtmlCanvasElement,
        id: &str,
        rom: Vec<u8>,
    ) -> Result<Spectrum, JsError> {
        let mut spectrum = Self::create_headless_model(id, rom)?;

        let context = canvas
            .get_context("2d")
            .map_err(|_| JsError::new("the canvas refused a 2-D context"))?
            .ok_or_else(|| JsError::new("the canvas has no 2-D context"))?
            .dyn_into::<CanvasRenderingContext2d>()
            .map_err(|_| JsError::new("the canvas context is not a 2-D context"))?;

        spectrum.presentation = Some(CanvasPresentation { canvas, context });
        Ok(spectrum)
    }

    /// Builds a canvas-free 48K suitable for a Web Worker.
    ///
    /// Use `tick`, `frameSize` and `frameRgba` to run the same machine and
    /// transfer completed frames to a presenter. No DOM object is accessed.
    ///
    /// # Errors
    ///
    /// Returns an error if the supplied firmware cannot build a 48K machine.
    #[wasm_bindgen(js_name = createHeadless)]
    pub fn create_headless(rom: Vec<u8>) -> Result<Spectrum, JsError> {
        Self::create_headless_model(DEFAULT_MODEL.variant_id(), rom)
    }

    /// Builds the model `id` names without a canvas, for a Web Worker. Takes
    /// the same ids and ROM image as [`createModel`](Self::create_model).
    ///
    /// # Errors
    ///
    /// Returns an error for an unknown id or a ROM image of the wrong size.
    #[wasm_bindgen(js_name = createHeadlessModel)]
    pub fn create_headless_model(id: &str, rom: Vec<u8>) -> Result<Spectrum, JsError> {
        let (model, mut runtime) =
            crate::build_model(id, &rom).map_err(|error| JsError::new(&error))?;
        runtime.start_instruction_observation();

        Ok(Spectrum {
            machine: WebMachine::new_with_query_provider(runtime, SpectrumSessionQueryProvider),
            model,
            presentation: None,
            trace_screen_writes: None,
            routine_stop: None,
            routine_trace: serde_json::json!({"events": [], "complete": false}),
            source_debug: None,
            rewind_build: None,
        })
    }

    /// Builds a canvas-free 48K with the package's bundled ROM.
    ///
    /// # Errors
    ///
    /// Returns an error if the bundled firmware cannot build the machine.
    #[cfg(feature = "bundled-rom")]
    #[wasm_bindgen(js_name = createHeadlessBundled)]
    pub fn create_headless_bundled() -> Result<Spectrum, JsError> {
        Self::create_headless(crate::BUNDLED_ROM.to_vec())
    }

    /// Advances the machine based on `elapsed_ms` and draws any new frame.
    ///
    /// In real time, each call runs at most four frames so the page stays
    /// responsive after a stalled animation callback. To run a fixed number
    /// of frames, call `step()` once per frame.
    ///
    /// Returns the number of machine frames that ran, which is often zero: a
    /// 60 Hz display driving a 50 Hz machine has nothing to do on roughly one
    /// callback in six.
    ///
    /// While the ROM is loading from tape the machine runs ahead of the clock
    /// instead, and the count is correspondingly larger. That is not a setting
    /// a page has to find: a tape would otherwise take as long to load as it
    /// did in 1982, and a reader waiting on a lesson has no reason to sit
    /// through it. Between loads the tape runs in real time, so a reader can
    /// stop it (see [`crate::tape_turbo`]).
    ///
    /// # Errors
    ///
    /// Returns a JavaScript error if the machine fails or the canvas rejects
    /// the frame.
    pub fn tick(&mut self, elapsed_ms: f64) -> Result<u32, JsError> {
        let turbo = crate::tape_turbo(&self.machine);
        self.machine.set_turbo(turbo);
        let ran = self
            .machine
            .advance(elapsed_ms)
            .map_err(|error| JsError::new(&format!("running the machine: {error}")))?;

        if ran > 0 {
            self.draw()?;
        }
        Ok(ran)
    }

    /// Advances exactly one frame without drawing to a canvas.
    /// # Errors
    /// Returns the runtime's execution error.
    pub fn step(&mut self) -> Result<(), JsError> {
        self.machine
            .run_one_frame()
            .map_err(|e| JsError::new(&e.to_string()))
    }
    /// Frame period derived from the machine profile.
    pub fn frame_ms(&self) -> f64 {
        self.machine.frame_ms()
    }

    /// Loads a program into a media slot from bytes.
    ///
    /// `kind` is one of `tape`, `disk`, `snapshot`, `cartridge` or `program`.
    ///
    /// # Errors
    ///
    /// Returns a JavaScript error for an unknown slot or kind, or if the
    /// machine rejects the image.
    pub fn load(&mut self, slot: &str, kind: &str, bytes: &[u8]) -> Result<(), JsError> {
        let kind = match kind {
            "tape" => MediaKind::Tape,
            "disk" => MediaKind::Disk,
            "snapshot" => MediaKind::Snapshot,
            "cartridge" => MediaKind::Cartridge,
            "program" => MediaKind::Program,
            other => {
                return Err(JsError::new(&format!(
                    "unknown media kind {other:?}; expected tape, disk, snapshot, \
                     cartridge or program"
                )));
            }
        };
        self.machine
            .load_media_bytes(slot, kind, bytes)
            .map_err(|error| JsError::new(&format!("loading into {slot:?}: {error}")))?;
        self.source_debug = None;
        self.rewind_build = None;
        Ok(())
    }

    /// Waits for the boot prompt, types `LOAD ""`, and starts the tape.
    ///
    /// The way a lesson runs a program a learner just assembled. Loading
    /// through the real ROM matters beyond authenticity: the firmware
    /// initialises the machine as it goes, so a program can call ROM routines
    /// afterwards. A snapshot built by an assembler cannot offer that, because
    /// nobody has yet written down what a booted 48K holds in RAM.
    ///
    /// Drives the ROM keyboard editor rather than patching the ROM or
    /// short-circuiting the loader, and is the same code path the native
    /// binary's `--autoload-tape` takes — including its two hard-won waits, for
    /// the editor prompt to be repainted before it is read, and for the 128K
    /// family's loader to be listening before the tape rolls.
    ///
    /// A machine that has already run is reset first, keeping the tape, so
    /// choosing a tape works however the machine has been used (#1569).
    ///
    /// Returns the number of frames spent waiting for boot. Load a tape first.
    ///
    /// # Errors
    ///
    /// Returns a JavaScript error if no tape is loaded, if the machine does
    /// not reach a boot prompt within `max_boot_frames`, or if the prompt
    /// never becomes ready for keyword entry.
    pub fn autoload(&mut self, max_boot_frames: u32) -> Result<u32, JsError> {
        self.discard_rewind()?;
        let result = crate::autoload_tape(&mut self.machine, max_boot_frames);
        self.machine.runtime_mut().start_instruction_observation();
        result.map_err(|error| JsError::new(&format!("autoloading the tape: {error}")))
    }

    /// Presses the tape deck's PLAY (`playing` true) or STOP key.
    ///
    /// STOP keeps the tape's place and PLAY resumes from it, as on a real
    /// recorder. Same name and shape as the shared player's `transport`.
    /// Read the result back through `query('tape.playing')` and
    /// `query('tape.progress')`.
    ///
    /// # Errors
    ///
    /// Returns a JavaScript error if `slot` is not a tape deck.
    pub fn transport(&mut self, slot: &str, playing: bool) -> Result<(), JsError> {
        self.discard_rewind()?;
        crate::tape_transport(&mut self.machine, slot, playing)
            .map_err(|error| JsError::new(&format!("tape transport on {slot:?}: {error}")))
    }

    /// What `SAVE` has written since power-on or the last clear, as a `.tap`
    /// image to download or to `load` again. Empty if nothing has been saved.
    ///
    /// Take it once the ROM has reported `0 OK`: a block still being written
    /// is left out (#2608).
    ///
    /// # Errors
    ///
    /// Returns a JavaScript error if the recording does not decode.
    #[wasm_bindgen(js_name = savedTape)]
    pub fn saved_tape(&self) -> Result<Vec<u8>, JsError> {
        crate::saved_tape(&self.machine).map_err(|error| JsError::new(&error))
    }

    /// Forgets what `SAVE` has written, as putting a blank tape in would. The
    /// tape in the deck stays.
    #[wasm_bindgen(js_name = clearSavedTape)]
    pub fn clear_saved_tape(&mut self) {
        if self.discard_rewind().is_ok() {
            crate::clear_saved_tape(&mut self.machine);
        }
    }

    /// Presses the tape deck's REWIND: back to the start of the tape, stopped.
    ///
    /// Press PLAY afterwards with `transport`. `query('tape.progress')`
    /// reads 0 once it has rewound.
    ///
    /// # Errors
    ///
    /// Returns a JavaScript error if `slot` is not the tape deck.
    pub fn rewind(&mut self, slot: &str) -> Result<(), JsError> {
        self.discard_rewind()?;
        crate::tape_rewind(&mut self.machine, slot)
            .map_err(|error| JsError::new(&format!("tape rewind on {slot:?}: {error}")))
    }

    /// Moves the tape to the start of the previous block, or of the block
    /// playing once the tape has moved into it. Returns whether it moved.
    /// `query('tape.block')` and `query('tape.blocks')` give the position.
    ///
    /// # Errors
    ///
    /// Returns a JavaScript error if `slot` is not the tape deck.
    #[wasm_bindgen(js_name = previousBlock)]
    pub fn previous_block(&mut self, slot: &str) -> Result<bool, JsError> {
        self.discard_rewind()?;
        crate::tape_seek_block(
            &mut self.machine,
            slot,
            emu198x_runtime_sinclair_zx_spectrum::BlockSeek::Previous,
        )
        .map_err(|error| JsError::new(&format!("tape search on {slot:?}: {error}")))
    }

    /// Moves the tape to the start of the next block. Returns whether it
    /// moved; on the last block it does not.
    ///
    /// # Errors
    ///
    /// Returns a JavaScript error if `slot` is not the tape deck.
    #[wasm_bindgen(js_name = nextBlock)]
    pub fn next_block(&mut self, slot: &str) -> Result<bool, JsError> {
        self.discard_rewind()?;
        crate::tape_seek_block(
            &mut self.machine,
            slot,
            emu198x_runtime_sinclair_zx_spectrum::BlockSeek::Next,
        )
        .map_err(|error| JsError::new(&format!("tape search on {slot:?}: {error}")))
    }

    /// Builds a 48K on the ROM embedded in this package.
    ///
    /// The ordinary entry point for a page: the firmware travels with the
    /// emulator, so a lesson embed needs no ROM of its own and no file
    /// picker in front of the first thing a learner sees.
    ///
    /// Present only in a build made with the `bundled-rom` feature, which is
    /// how the npm package is published. A build without it uses
    /// [`create`](Self::create) and supplies its own image.
    ///
    /// # Errors
    ///
    /// Returns a JavaScript error if the canvas has no 2-D context.
    #[cfg(feature = "bundled-rom")]
    #[wasm_bindgen(js_name = createBundled)]
    pub async fn create_bundled(canvas: HtmlCanvasElement) -> Result<Spectrum, JsError> {
        Self::create(canvas, crate::BUNDLED_ROM.to_vec()).await
    }

    /// Installs a numbered BASIC listing directly into RAM and asks the ROM
    /// to RUN it. Call on a fresh machine; no tape is mounted or played.
    ///
    /// # Errors
    /// Returns conversion, boot or editor-prompt errors.
    #[wasm_bindgen(js_name = runBasic)]
    pub fn run_basic(&mut self, source: &str) -> Result<(), JsError> {
        self.discard_rewind()?;
        let program = format198x_sinclair_zx_spectrum_bas::tokenise_listing(source)
            .map_err(|error| JsError::new(&error.to_string()))?;
        self.source_debug = None;
        crate::install_basic(&mut self.machine, self.model, &program, true)
            .map_err(|error| JsError::new(&error.to_string()))?;
        Ok(())
    }

    /// Installs machine code in a fresh machine and calls it through the ROM's
    /// RANDOMIZE USR, with CLEAR reserving its RAM and a valid return stack.
    ///
    /// # Errors
    /// Rejects empty code, overlap with BASIC/system RAM, overflow, entry
    /// outside the code, and ROM boot or prompt failures.
    #[wasm_bindgen(js_name = runCode)]
    pub fn run_code(&mut self, bytes: &[u8], origin: u32, entry: u32) -> Result<(), JsError> {
        self.discard_rewind()?;
        let source = crate::code_launcher(bytes.len(), origin, entry)
            .map_err(|error| JsError::new(&error))?;
        let program = format198x_sinclair_zx_spectrum_bas::tokenise_listing(&source)
            .map_err(|error| JsError::new(&error.to_string()))?;
        self.source_debug = None;
        crate::install_basic(&mut self.machine, self.model, &program, false)
            .map_err(|error| JsError::new(&error.to_string()))?;
        for (i, byte) in bytes.iter().enumerate() {
            self.machine
                .runtime_mut()
                .write_basic_byte((origin as usize + i) as u16, *byte);
        }
        if let Some(stop) = self.routine_stop {
            crate::type_run(&mut self.machine, self.model)
                .map_err(|error| JsError::new(&error.to_string()))?;
            self.machine.queue_key("Enter", true);
            self.machine
                .apply_pending_input()
                .map_err(|error| JsError::new(&error.to_string()))?;
            let (reached, _, _) = self
                .machine
                .runtime_mut()
                .run_until_pc(entry as u16, 14_000_000);
            self.machine.queue_key("Enter", false);
            self.machine
                .apply_pending_input()
                .map_err(|error| JsError::new(&error.to_string()))?;
            if !reached {
                return Err(JsError::new("The ROM did not reach the program entry."));
            }
            let runtime = self.machine.runtime_mut();
            runtime
                .start_memory_write_watch(0x4000, 0x800)
                .map_err(JsError::new)?;
            let mut events = Vec::new();
            let mut complete = false;
            for _ in 0..4096 {
                let before = runtime.z80_registers().clone();
                if before.pc == stop {
                    complete = true;
                    break;
                }
                if u32::from(before.pc) < origin
                    || u32::from(before.pc) >= origin + bytes.len() as u32
                {
                    break;
                }
                let opcode = runtime.read_byte(before.pc);
                let target = u16::from_le_bytes([
                    runtime.read_byte(before.pc.wrapping_add(1)),
                    runtime.read_byte(before.pc.wrapping_add(2)),
                ]);
                let stack_target = u16::from_le_bytes([
                    runtime.read_byte(before.sp),
                    runtime.read_byte(before.sp.wrapping_add(1)),
                ]);
                runtime.clear_memory_write_watch_records();
                runtime.step_instructions(1);
                let after = runtime.z80_registers().clone();
                let before_state = serde_json::json!({"pc":before.pc,"sp":before.sp,"a":before.a(),"b":before.b(),"hl":before.hl,"de":before.de});
                let after_state = serde_json::json!({"pc":after.pc,"sp":after.sp,"a":after.a(),"b":after.b(),"hl":after.hl,"de":after.de});
                if opcode == 0xcd && after.sp == before.sp.wrapping_sub(2) && after.pc == target {
                    let return_address = u16::from_le_bytes([
                        runtime.read_byte(after.sp),
                        runtime.read_byte(after.sp.wrapping_add(1)),
                    ]);
                    events.push(serde_json::json!({"kind":"call","pc":before.pc,"target":after.pc,"returnAddress":return_address,"before":before_state,"after":after_state}));
                } else if opcode == 0xc9
                    && after.sp == before.sp.wrapping_add(2)
                    && after.pc == stack_target
                {
                    events.push(serde_json::json!({"kind":"return","pc":before.pc,"target":after.pc,"before":before_state,"after":after_state}));
                }
                for write in runtime.memory_write_watch_records().unwrap_or(&[]) {
                    events.push(serde_json::json!({"kind":"write","pc":before.pc,"addr":write.addr,"value":write.value,"before":before_state,"after":after_state}));
                }
            }
            runtime.stop_memory_write_watch();
            self.routine_trace =
                serde_json::json!({"events":events,"complete":complete,"stop":stop});
            self.machine
                .run_frames(2)
                .map_err(|error| JsError::new(&error.to_string()))?;
            return Ok(());
        }
        if let Some((address, length)) = self.trace_screen_writes {
            self.machine
                .runtime_mut()
                .start_memory_write_watch(address, length)
                .map_err(JsError::new)?;
        }
        crate::type_run(&mut self.machine, self.model)
            .and_then(|()| tap_key(&mut self.machine, "enter"))
            .map_err(|error| JsError::new(&error.to_string()))?;
        self.machine
            .run_frames(30)
            .map_err(|error| JsError::new(&error.to_string()))?;
        Ok(())
    }

    /// Enables a bounded debugger recording of CALL nn, RET and bitmap writes,
    /// stopping before the named hold address. Use on a fresh machine.
    #[wasm_bindgen(js_name = enableRoutineTrace)]
    pub fn enable_routine_trace(&mut self, stop: u16) {
        self.routine_stop = Some(stop);
    }

    /// Returns the executed routine events and whether the stop was reached.
    ///
    /// # Errors
    /// Returns a JSON serialisation error if the recording cannot be encoded.
    #[wasm_bindgen(js_name = routineTrace)]
    pub fn routine_trace(&self) -> Result<String, JsError> {
        serde_json::to_string(&self.routine_trace).map_err(|error| JsError::new(&error.to_string()))
    }

    /// Records writes in a selected bitmap range during the next direct code run.
    /// Call on a fresh machine. Narrow ranges leave room for the program's writes
    /// after the ROM clears the display.
    ///
    /// # Errors
    /// Rejects empty ranges or ranges outside bitmap RAM ($4000..$5800).
    #[wasm_bindgen(js_name = enableScreenWriteTrace)]
    pub fn enable_screen_write_trace(&mut self, address: u32, length: u32) -> Result<(), JsError> {
        if !(0x4000..0x5800).contains(&address) || length == 0 || length > 0x5800 - address {
            return Err(JsError::new(
                "Trace range must fit inside bitmap RAM ($4000..$5800).",
            ));
        }
        self.trace_screen_writes = Some((address as u16, length as u16));
        Ok(())
    }

    /// Returns captured writes (including ROM writes) and saturation status.
    /// Consumers can select the program's PC range without inventing a trace.
    ///
    /// # Errors
    /// Returns a serialisation error if the capture cannot be encoded.
    #[wasm_bindgen(js_name = screenWriteTrace)]
    pub fn screen_write_trace(&self) -> Result<String, JsError> {
        let records = self
            .machine
            .runtime()
            .memory_write_watch_records()
            .unwrap_or(&[]);
        // The shared Spectrum tracer's documented default cap is 8192 records.
        serde_json::to_string(
            &serde_json::json!({"writes": records, "full": records.len() >= 8192}),
        )
        .map_err(|error| JsError::new(&error.to_string()))
    }

    /// Loads a portable snapshot — `.sna` or `.z80` — from bytes.
    ///
    /// This is how a lesson runs the program it ships: the curriculum's
    /// capture pipeline builds `.sna` files, and a snapshot is applied to the
    /// machine rather than mounted in a slot, so it does not go through
    /// [`load`](Self::load).
    ///
    /// # Errors
    ///
    /// Returns a JavaScript error for an unknown format or bytes that do not
    /// parse.
    #[wasm_bindgen(js_name = loadSnapshot)]
    pub fn load_snapshot(&mut self, bytes: &[u8], format: &str) -> Result<(), JsError> {
        let snapshot = parse_snapshot(bytes, format)
            .map_err(|error| JsError::new(&format!("loading a snapshot: {error}")))?;
        self.source_debug = None;
        self.discard_rewind()?;
        self.machine.runtime_mut().apply_snapshot(&snapshot);
        Ok(())
    }

    /// Asks the machine a question, and hands back the answer as JSON.
    ///
    /// The same query surface the headless session and the MCP server use, so
    /// a page sees what a script sees rather than a browser-only subset. The
    /// paths include `cpu.pc`, `cpu.instruction_pc`, `cpu.halted`,
    /// `cpu.iff1`, `cpu.instructions_retired`, `screen.text.lines`,
    /// `tape.playing` and `boot.detected`.
    ///
    /// Use `cpu.instruction_pc` to check which instruction is running.
    /// It gives the first opcode or prefix address, or the next fetch at
    /// a boundary. A null value means there is no observed instruction,
    /// such as during HALT or interrupt entry. `cpu.pc` is the raw Z80
    /// register, which advances while operands are fetched.
    ///
    /// JSON rather than a native value: the answers are already JSON inside
    /// the query layer, and a page parses one string more cheaply than this
    /// crate grows a serialisation dependency.
    ///
    /// # Errors
    ///
    /// Returns a JavaScript error if the machine does not know the path.
    pub fn query(&self, path: &str) -> Result<String, JsError> {
        let result = self
            .machine
            .query(path)
            .map_err(|error| JsError::new(&format!("query {path:?}: {error}")))?;
        serde_json::to_string(&result.value)
            .map_err(|error| JsError::new(&format!("query {path:?} did not serialise: {error}")))
    }

    /// Inspect shared debugger registers and disassembly at PC.
    ///
    /// # Errors
    /// Returns an error if state cannot be serialised.
    #[wasm_bindgen(js_name = debugState)]
    pub fn debug_state(&self) -> Result<String, JsError> {
        let runtime = self.machine.runtime();
        let pc = runtime.dbg_pc();
        let instruction = runtime.dbg_disassemble(pc).map(|(text, length)| {
            let bytes: Vec<u8> = (0..u32::from(length))
                .map(|offset| runtime.dbg_peek((pc + offset) & 0xffff))
                .collect();
            serde_json::json!({"text": text, "bytes": bytes})
        });
        serde_json::to_string(&serde_json::json!({
            "cpu": runtime.dbg_cpu_state(), "instruction": instruction
        }))
        .map_err(|error| JsError::new(&error.to_string()))
    }

    /// Use the existing bounded native step; suspend the host frame loop first.
    ///
    /// # Errors
    /// Returns an error if pending input cannot be delivered.
    #[wasm_bindgen(js_name = debugStep)]
    pub fn debug_step(&mut self) -> Result<u64, JsError> {
        self.machine
            .apply_pending_input()
            .map_err(|error| JsError::new(&error.to_string()))?;
        Ok(self.machine.runtime_mut().dbg_step())
    }

    /// Run to an instruction boundary, bounded to 14 million half-cycles.
    /// Suspend the host frame loop before calling this method.
    ///
    /// # Errors
    /// Rejects invalid addresses and input delivery errors.
    #[wasm_bindgen(js_name = debugRunTo)]
    pub fn debug_run_to(&mut self, address: u32) -> Result<bool, JsError> {
        let target = u16::try_from(address)
            .map_err(|_| JsError::new("Breakpoint address must fit within 0..65535."))?;
        self.machine
            .apply_pending_input()
            .map_err(|error| JsError::new(&error.to_string()))?;
        let (reached, _, _) = self.machine.runtime_mut().run_until_pc(target, 14_000_000);
        Ok(reached)
    }

    /// Pair a flat 48K program's image and Debug198x sidecar from the same build.
    ///
    /// # Errors
    /// Rejects invalid or unsupported metadata. A failed load clears the previous map.
    #[wasm_bindgen(js_name = loadDebugInfo)]
    pub fn load_debug_info(
        &mut self,
        sidecar: &str,
        origin: u32,
        image: Vec<u8>,
    ) -> Result<(), JsError> {
        self.source_debug = None;
        if self.model.ram_kib() != Some(48) {
            return Err(JsError::new(
                "Source debugging currently supports flat 48K Spectrum builds.",
            ));
        }
        self.source_debug =
            Some(SourceDebug::new(sidecar, origin, image).map_err(|e| JsError::new(&e))?);
        Ok(())
    }

    /// Current instruction's PC and source location, as JSON. An unavailable
    /// location carries a status such as `unmapped-rom` or `stale-build`.
    #[wasm_bindgen(js_name = debugSource)]
    #[must_use]
    pub fn debug_source(&self) -> String {
        let (pc, location) = self.source_position();
        source_stop(pc, location, "mapped")
    }

    /// Run to a source line using the same bound as `debugRunTo`.
    ///
    /// # Errors
    /// Rejects missing metadata, ambiguous filenames, unmapped lines and
    /// instructions whose live bytes disagree with the supplied build.
    #[wasm_bindgen(js_name = debugRunToLine)]
    pub fn debug_run_to_line(&mut self, file: &str, line: u32) -> Result<bool, JsError> {
        let debug = self
            .source_debug
            .as_ref()
            .ok_or_else(|| JsError::new("no-debug-info"))?;
        let address = debug.breakpoint(file, line).map_err(|e| JsError::new(&e))?;
        debug
            .location(self.machine.runtime(), address)
            .map_err(JsError::new)?;
        let runtime = self.machine.runtime();
        if runtime.z80_instruction_complete()
            && runtime.dbg_pc() == address
            && self.source_instruction_pc().map(u32::from) == Some(address)
        {
            return Ok(true);
        }
        let reached = self.debug_run_to(address)?;
        if reached {
            // The program may have overwritten this instruction on the way here.
            let (_, position) = self.source_position();
            position.map_err(JsError::new)?;
        }
        Ok(reached)
    }

    /// Step to a different mapped file or line, or stop at the first
    /// unavailable location. At most 256 instructions are attempted.
    ///
    /// # Errors
    /// Returns pending-input delivery errors. Unavailable locations and an
    /// exhausted step budget are reported in the JSON result.
    #[wasm_bindgen(js_name = debugStepSource)]
    pub fn debug_step_source(&mut self) -> Result<String, JsError> {
        let (mut pc, mut location) = self.source_position();
        let Ok(start) = location.as_ref().cloned() else {
            return Ok(source_stop(pc, location, "mapped"));
        };
        for _ in 0..256 {
            self.debug_step()?;
            (pc, location) = self.source_position();
            if location.as_ref().ok() != Some(&start) {
                return Ok(source_stop(pc, location, "stepped"));
            }
        }
        Ok(source_stop(pc, location, "instruction-limit"))
    }

    /// Reads visible memory for a lesson's live inspection panel.
    ///
    /// # Errors
    /// Rejects ranges extending beyond the 64 KiB address space.
    #[wasm_bindgen(js_name = readMemory)]
    pub fn read_memory(&self, address: u32, length: u32) -> Result<Vec<u8>, JsError> {
        if address > 0xffff || length > 0x10000 - address {
            return Err(JsError::new("Memory range must fit within 0..65536."));
        }
        Ok((address..address + length)
            .map(|addr| self.machine.runtime().read_byte(addr as u16))
            .collect())
    }

    /// Reads a 16 KB RAM bank, whether or not it is paged in. `address` is
    /// counted from the start of the bank. The latches themselves are
    /// `query('paging.port_7ffd')`, `query('paging.port_1ffd')` and
    /// `query('paging.locked')`.
    ///
    /// # Errors
    /// Rejects a 48K, a bank the machine does not have, and ranges extending
    /// beyond the bank.
    #[wasm_bindgen(js_name = readBank)]
    pub fn read_bank(&self, bank: u8, address: u32, length: u32) -> Result<Vec<u8>, JsError> {
        crate::read_bank(&self.machine, bank, address, length).map_err(|error| JsError::new(&error))
    }

    #[wasm_bindgen(js_name = mediaSlots)]
    #[must_use]
    pub fn media_slots(&self) -> Vec<String> {
        self.machine
            .media_slots()
            .into_iter()
            .map(ToOwned::to_owned)
            .collect()
    }

    /// Presses a key, from a DOM `KeyboardEvent.code`.
    ///
    /// Returns `false` when the Spectrum has no such key, so the page can let
    /// the browser keep the keystroke instead of swallowing it.
    #[wasm_bindgen(js_name = keyDown)]
    pub fn key_down(&mut self, code: &str) -> bool {
        self.key(code, true)
    }

    /// Releases a key, from a DOM `KeyboardEvent.code`.
    #[wasm_bindgen(js_name = keyUp)]
    pub fn key_up(&mut self, code: &str) -> bool {
        self.key(code, false)
    }

    /// Starts or stops machine audio.
    #[wasm_bindgen(js_name = setAudioEnabled)]
    pub fn set_audio_enabled(&mut self, enabled: bool) {
        self.machine.set_audio_enabled(enabled);
    }

    /// Matches the audio buffer to the page's `AudioContext`.
    #[wasm_bindgen(js_name = configureAudio)]
    pub fn configure_audio(&mut self, sample_rate: u32, channels: u16, capacity: usize) {
        self.machine
            .configure_audio(sample_rate, channels, capacity);
    }

    /// Takes the buffered audio for the page to feed its worklet.
    #[wasm_bindgen(js_name = audioDrain)]
    #[must_use]
    pub fn audio_drain(&mut self) -> Vec<f32> {
        self.machine.audio_drain()
    }

    /// The machine's picture as RGBA bytes, for a page that wants to present
    /// it itself.
    #[wasm_bindgen(js_name = frameRgba)]
    #[must_use]
    pub fn frame_rgba(&self) -> Vec<u8> {
        self.machine.frame_rgba().to_vec()
    }

    /// Pixel width relative to height, from the selected runtime.
    pub fn pixel_aspect_ratio(&self) -> f32 {
        self.machine.pixel_aspect_ratio()
    }

    /// Width and height of the machine's picture, as `[width, height]`.
    #[wasm_bindgen(js_name = frameSize)]
    #[must_use]
    pub fn frame_size(&self) -> Vec<u32> {
        let (width, height) = self.machine.frame_size();
        vec![width, height]
    }
}

impl Spectrum {
    /// Blits the current frame to the canvas.
    fn draw(&mut self) -> Result<(), JsError> {
        let Some(presentation) = &self.presentation else {
            return Ok(());
        };
        let (width, height) = self.machine.frame_size();
        if width == 0 || height == 0 {
            return Ok(());
        }

        // The machine's picture size is the drawing buffer. Setting it every
        // frame would reset the context, so only when it actually changes —
        // which it does when a Spectrum variant changes its border timing.
        if presentation.canvas.width() != width || presentation.canvas.height() != height {
            presentation.canvas.set_width(width);
            presentation.canvas.set_height(height);
        }

        let pixels = self.machine.frame_rgba();
        if pixels.len() != (width as usize) * (height as usize) * 4 {
            return Ok(());
        }

        let image = ImageData::new_with_u8_clamped_array_and_sh(Clamped(pixels), width, height)
            .map_err(|_| JsError::new("the frame is not a valid image"))?;
        presentation
            .context
            .put_image_data(&image, 0.0, 0.0)
            .map_err(|_| JsError::new("the canvas rejected the frame"))
    }

    fn replay_build(&self) -> Result<&str, JsError> {
        self.rewind_build
            .as_deref()
            .ok_or_else(|| JsError::new("no build is registered for replay"))
    }

    fn restore_runtime_state(&mut self, bytes: &[u8]) -> Result<(), JsError> {
        self.machine
            .restore_state(bytes)
            .map_err(|e| JsError::new(&e.to_string()))?;
        self.source_debug = None;
        self.machine.runtime_mut().start_instruction_observation();
        Ok(())
    }

    fn discard_rewind(&mut self) -> Result<(), JsError> {
        self.machine
            .stop_rewind()
            .map_err(|e| JsError::new(&e.to_string()))?;
        self.rewind_build = None;
        Ok(())
    }

    /// Maps a DOM code, falling back to the Spectrum's own names for the keys
    /// the generic mapping deliberately leaves alone.
    fn key(&mut self, code: &str, pressed: bool) -> bool {
        if let Some(name) = spectrum_key_name(code) {
            return self.machine.queue_key(name, pressed);
        }
        self.machine.key_event(code, pressed)
    }
}

fn rewind_progress(progress: RewindProgress) -> String {
    serde_json::json!({
        "frame": progress.frame,
        "target": progress.target,
        "done": progress.frame == progress.target,
    })
    .to_string()
}

/// Tokenise source and create an auto-starting BASIC TAP, without a machine.
///
/// # Errors
/// Returns a JavaScript error for unsupported or malformed listing input.
#[wasm_bindgen(js_name = basicTape)]
pub fn basic_tape(source: &str, name: &str) -> Result<Vec<u8>, JsError> {
    crate::basic_tape(source, name).map_err(|error| JsError::new(&error))
}

impl Spectrum {
    fn source_instruction_pc(&self) -> Option<u16> {
        let query = self.machine.query("cpu.instruction_pc").ok()?;
        u16::try_from(query.value.as_u64()?).ok()
    }

    fn source_position(&self) -> (Option<u16>, Result<SourceLine, &'static str>) {
        let runtime = self.machine.runtime();
        let pc = self.source_instruction_pc();
        let location = match (&self.source_debug, pc) {
            (None, _) => Err("no-debug-info"),
            (Some(_), None) => Err("no-instruction"),
            (Some(debug), Some(pc)) => debug.location(runtime, u32::from(pc)),
        };
        (pc, location)
    }
}

fn source_stop(
    pc: Option<u16>,
    location: Result<SourceLine, &'static str>,
    mapped: &str,
) -> String {
    match location {
        Ok(source) => serde_json::json!({"pc": pc, "status": mapped, "source": source}),
        Err(status) => serde_json::json!({"pc": pc, "status": status, "source": null}),
    }
    .to_string()
}
