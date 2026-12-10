//! `SpectrumRuntimeKind` — runtime-time dispatch over every Spectrum
//! family variant.
//!
//! Mirrors the `AmigaRuntimeKind` pattern in `runtime-commodore-amiga`:
//! a one-of enum that wraps a concrete `SpectrumRuntime<M>` per variant
//! and implements [`emu198x_shell::MachineCore`] by forwarding to the
//! inner case. Used by family-level MCP sessions that need to swap the
//! active variant at runtime through the `set_machine` script step.
//!
//! ## When to use this vs the concrete runtimes
//!
//! - Use the concrete `SpectrumIssue3Ram48kRuntime` / `Spectrum128kRuntime` /
//!   `…` type aliases when the binary is single-machine (script-mode
//!   verifier targeting one variant, the UI binary's eager boot path).
//! - Use [`SpectrumRuntimeKind`] when the binary needs to host any
//!   variant chosen at runtime — today the MCP server, eventually any
//!   harness that drives the `set_machine` step.
//!
//! ## Variant coverage
//!
//! All 15 Spectrum-family variants — the SOLID 8 (16K, 48K, +, 128K, +2,
//! +2A, +2B, +3), the 48K's Issue 1 and Issue 2 boards, and the five exotics (Pentagon 128, Scorpion ZS-256,
//! Timex TC2048 / TC2068 / TS2068). The Timex 2068 models use distinct fixed board owners and dispatch arms, and
//! each gets its own catalogue identity through the inner runtime's
//! profile.

use emu198x_shell::{
    ControlCommand, FamilyRuntime, FirmwareSet, HostIo, MachineCore, MachineError, MachineProfile,
    MachineTime, MediaSet, QueryError, QueryResult, ResetKind, RunResult, SessionQueryProvider,
};

use emu198x_common_sinclair_zx_spectrum::io_trace::IoEvent as SpectrumIoEvent;

use crate::queries::SpectrumSessionQueryProvider;
use crate::runtime::{SpectrumMachine, SpectrumRuntime};
use crate::variants::{
    Pentagon128Runtime, ScorpionZS256Runtime, Spectrum128kRuntime, SpectrumIssue1Ram16kRuntime,
    SpectrumIssue1Ram48kRuntime, SpectrumIssue2Ram16kRuntime, SpectrumIssue2Ram48kRuntime,
    SpectrumIssue3BRam16kRuntime, SpectrumIssue3BRam48kRuntime, SpectrumIssue3Ram16kRuntime,
    SpectrumIssue3Ram48kRuntime, SpectrumIssue4ARam16kRuntime, SpectrumIssue4ARam48kRuntime,
    SpectrumIssue4BRam16kRuntime, SpectrumIssue4BRam48kRuntime,
    SpectrumIssue5Ula6c001e6Ram16kRuntime, SpectrumIssue5Ula6c001e6Ram48kRuntime,
    SpectrumIssue5Ula6c001e7Ram16kRuntime, SpectrumIssue5Ula6c001e7Ram48kRuntime,
    SpectrumIssue6ARam16kRuntime, SpectrumIssue6ARam48kRuntime, SpectrumPlus2ARuntime,
    SpectrumPlus2BRuntime, SpectrumPlus2Runtime, SpectrumPlus3Runtime, TimexTC2048Runtime,
    TimexTC2068Runtime, TimexTS2068Runtime,
};
use emu198x_shell::display::Display;

/// Narrow Spectrum-machine surface that family-level helpers
/// (`autoload_basic_tape`, `load_basic_program`) need.
///
/// The helpers used to bind directly to `HeadlessSession<SpectrumRuntime<M>, …>`
/// and reach into `.machine().machine()`. That works for single-machine
/// binaries (script mode, UI) but not for family-MCP where the inner type
/// is [`SpectrumRuntimeKind`]. This trait abstracts over both shapes so
/// one implementation of the helpers covers every binary.
///
/// Methods are grouped into a single trait (rather than split by
/// concern) so a future `impl SpectrumLiveAccess for SpectrumRuntimeKind`
/// stays a single match block per method — easy to scan and easy to
/// keep aligned with the trait surface.
pub trait SpectrumLiveAccess {
    /// `true` while a tape image is loaded in the default tape slot.
    fn tape_is_loaded(&self) -> bool;
    /// Direct chip-RAM byte write. Used by the BASIC loader to install
    /// a tokenised program into the visible address space without
    /// re-running the tape decoder.
    fn write_byte(&mut self, addr: u16, val: u8);
    /// Direct chip-RAM byte read. Used by basic-loader tests to
    /// verify the installed program; not on any production path.
    fn read_byte(&self, addr: u16) -> u8;
    /// `true` while tape transport is active. Used by autoload tests
    /// to confirm the helper started playback before returning.
    fn tape_is_playing(&self) -> bool;
    /// Rewinds the tape to its start and stops it. The shared
    /// `MediaTransport` command has no rewind; the browser binding reaches
    /// this directly (#1796).
    fn tape_rewind(&mut self);
    /// Moves the tape to the previous or next block, found by its gaps;
    /// returns whether it moved (#1796).
    fn tape_seek_block(
        &mut self,
        direction: emu198x_common_sinclair_zx_spectrum::BlockSeek,
    ) -> bool;
    /// Begin recording CPU writes in the half-open range
    /// `[addr, addr + len)`. Variants that don't implement the tracer
    /// return `Err`. See
    /// [`crate::runtime::SpectrumMachine::start_memory_write_watch`].
    ///
    /// # Errors
    /// Returns the reason string from the inner machine when the
    /// variant doesn't support the tracer.
    fn start_memory_write_watch(&mut self, addr: u16, len: u16) -> Result<(), &'static str>;
    /// Stop the current write watch and drop captured records.
    fn stop_memory_write_watch(&mut self);
    /// Captured CPU writes since the last `start_memory_write_watch`.
    /// `None` means either no watch is configured or the variant
    /// doesn't support the tracer.
    fn memory_write_watch_records(
        &self,
    ) -> Option<&[emu198x_common_sinclair_zx_spectrum::MemoryWriteRecord]>;
    /// Current watch range as `(addr, len)`, or `None` when no watch
    /// is configured.
    fn memory_write_watch_range(&self) -> Option<(u16, u16)>;
    /// Drop captured write records without removing the watch range.
    fn clear_memory_write_watch_records(&mut self);
    /// Z80 register file. Every Spectrum-family variant carries a Z80
    /// so this is always available.
    fn z80_registers(&self) -> &emu198x_zilog_z80::Registers;
    /// Whether the Z80 is currently halted.
    fn z80_halted(&self) -> bool;
    /// `true` when the Z80 is at an instruction boundary.
    fn z80_instruction_complete(&self) -> bool;
    /// Run cycles until `n` instructions complete. Returns the total
    /// half-cycles consumed.
    fn step_instructions(&mut self, n: u32) -> u32;
    /// Run cycles until PC reaches `target` or `max_halfcycles` is
    /// exhausted. Returns `(reached, halfcycles, instructions)`.
    fn run_until_pc(&mut self, target: u16, max_halfcycles: u32) -> (bool, u32, u32);
    /// Bus-level Z80 I/O port read.
    fn port_read(&mut self, port: u16) -> u8;
    /// Bus-level Z80 I/O port write.
    fn port_write(&mut self, port: u16, value: u8);
    /// Whether this variant can capture `IN`/`OUT` traffic.
    fn supports_io_trace(&self) -> bool;
    /// Begin capturing every `IN`/`OUT` the Z80 performs.
    fn start_io_trace(&mut self);
    /// Stop capturing and take the events collected.
    fn take_io_trace(&mut self) -> Vec<SpectrumIoEvent>;
    /// Begin tracing every `OUT ($BFFD), data` write. Variants
    /// without an AY return `Err`.
    ///
    /// # Errors
    ///
    /// Returns the reason string from the inner machine when the
    /// variant doesn't carry an AY-3-8912.
    fn start_ay_write_watch(&mut self) -> Result<(), &'static str>;
    /// Stop the AY tracer.
    fn stop_ay_write_watch(&mut self);
    /// Captured AY writes since the last `start_ay_write_watch`.
    fn ay_write_watch_records(
        &self,
    ) -> Option<&[emu198x_common_sinclair_zx_spectrum::AyWriteRecord]>;
    /// Drop captured AY records without removing the watch.
    fn clear_ay_write_watch_records(&mut self);
    /// Apply a parsed portable snapshot (`.sna` / `.z80`) to the live
    /// machine. The family-MCP path uses this to share the GUI / script
    /// portable-snapshot loader without enumerating variants at the
    /// call site.
    fn apply_snapshot(&mut self, snap: &emu198x_common_sinclair_zx_spectrum::snapshot::Snapshot);
}

impl<M: SpectrumMachine> SpectrumLiveAccess for SpectrumRuntime<M> {
    fn tape_is_loaded(&self) -> bool {
        self.machine().tape_is_loaded()
    }

    fn write_byte(&mut self, addr: u16, val: u8) {
        self.machine_mut().write_byte(addr, val);
    }

    fn read_byte(&self, addr: u16) -> u8 {
        self.machine().read_byte(addr)
    }

    fn tape_is_playing(&self) -> bool {
        self.machine().tape_is_playing()
    }

    fn tape_rewind(&mut self) {
        self.machine_mut().tape_rewind();
    }

    fn tape_seek_block(
        &mut self,
        direction: emu198x_common_sinclair_zx_spectrum::BlockSeek,
    ) -> bool {
        self.machine_mut().tape_seek_block(direction)
    }

    fn start_memory_write_watch(&mut self, addr: u16, len: u16) -> Result<(), &'static str> {
        self.machine_mut().start_memory_write_watch(addr, len)
    }

    fn stop_memory_write_watch(&mut self) {
        self.machine_mut().stop_memory_write_watch();
    }

    fn memory_write_watch_records(
        &self,
    ) -> Option<&[emu198x_common_sinclair_zx_spectrum::MemoryWriteRecord]> {
        self.machine().memory_write_watch_records()
    }

    fn memory_write_watch_range(&self) -> Option<(u16, u16)> {
        self.machine().memory_write_watch_range()
    }

    fn clear_memory_write_watch_records(&mut self) {
        self.machine_mut().clear_memory_write_watch_records();
    }

    fn z80_registers(&self) -> &emu198x_zilog_z80::Registers {
        self.machine().z80_registers()
    }

    fn z80_halted(&self) -> bool {
        self.machine().z80_halted()
    }

    fn z80_instruction_complete(&self) -> bool {
        self.machine().z80_instruction_complete()
    }

    fn step_instructions(&mut self, n: u32) -> u32 {
        let ticks = self.machine_mut().step_instructions(n);
        self.set_time(self.time_value().saturating_add(u64::from(ticks)));
        ticks
    }

    fn run_until_pc(&mut self, target: u16, max_halfcycles: u32) -> (bool, u32, u32) {
        let result = self.machine_mut().run_until_pc(target, max_halfcycles);
        self.set_time(self.time_value().saturating_add(u64::from(result.1)));
        result
    }

    fn port_read(&mut self, port: u16) -> u8 {
        self.machine_mut().port_read(port)
    }

    fn port_write(&mut self, port: u16, value: u8) {
        self.machine_mut().port_write(port, value);
    }

    fn supports_io_trace(&self) -> bool {
        self.machine().supports_io_trace()
    }

    fn start_io_trace(&mut self) {
        self.machine_mut().start_io_trace();
    }

    fn take_io_trace(&mut self) -> Vec<SpectrumIoEvent> {
        self.machine_mut().take_io_trace()
    }

    fn start_ay_write_watch(&mut self) -> Result<(), &'static str> {
        self.machine_mut().start_ay_write_watch()
    }

    fn stop_ay_write_watch(&mut self) {
        self.machine_mut().stop_ay_write_watch();
    }

    fn ay_write_watch_records(
        &self,
    ) -> Option<&[emu198x_common_sinclair_zx_spectrum::AyWriteRecord]> {
        self.machine().ay_write_watch_records()
    }

    fn clear_ay_write_watch_records(&mut self) {
        self.machine_mut().clear_ay_write_watch_records();
    }

    fn apply_snapshot(&mut self, snap: &emu198x_common_sinclair_zx_spectrum::snapshot::Snapshot) {
        SpectrumMachine::apply_snapshot(self.machine_mut(), snap);
    }
}

/// Runtime-time dispatch over every Spectrum-family variant.
///
/// Constructed by the host (typically the MCP server) — pass a fresh
/// concrete runtime in. Each concrete runtime is heap-allocated so the
/// largest variant does not determine every session and startup frame size.
/// Dispatch remains static. Re-construct (don't mutate the variant in
/// place) to swap machines mid-session; the host clears session-side
/// state separately.
pub enum SpectrumRuntimeKind {
    /// ZX Spectrum Issue 1 (16K, PAL).
    Issue1Ram16k(Box<SpectrumIssue1Ram16kRuntime>),
    /// ZX Spectrum Issue 1 (48K, PAL).
    Issue1Ram48k(Box<SpectrumIssue1Ram48kRuntime>),
    /// ZX Spectrum Issue 2 (16K, PAL).
    Issue2Ram16k(Box<SpectrumIssue2Ram16kRuntime>),
    /// ZX Spectrum Issue 2 (48K, PAL).
    Issue2Ram48k(Box<SpectrumIssue2Ram48kRuntime>),
    /// ZX Spectrum Issue 3 (16K, PAL).
    Issue3Ram16k(Box<SpectrumIssue3Ram16kRuntime>),
    /// ZX Spectrum Issue 3 (48K, PAL).
    Issue3Ram48k(Box<SpectrumIssue3Ram48kRuntime>),
    /// ZX Spectrum Issue 3B (16K, PAL).
    Issue3BRam16k(Box<SpectrumIssue3BRam16kRuntime>),
    /// ZX Spectrum Issue 3B (48K, PAL).
    Issue3BRam48k(Box<SpectrumIssue3BRam48kRuntime>),
    /// ZX Spectrum Issue 4A (16K, PAL).
    Issue4ARam16k(Box<SpectrumIssue4ARam16kRuntime>),
    /// ZX Spectrum Issue 4A (48K, PAL).
    Issue4ARam48k(Box<SpectrumIssue4ARam48kRuntime>),
    /// ZX Spectrum Issue 4B (16K, PAL).
    Issue4BRam16k(Box<SpectrumIssue4BRam16kRuntime>),
    /// ZX Spectrum Issue 4B (48K, PAL).
    Issue4BRam48k(Box<SpectrumIssue4BRam48kRuntime>),
    /// ZX Spectrum Issue 5 / 6C001E-6 (16K, PAL).
    Issue5Ula6c001e6Ram16k(Box<SpectrumIssue5Ula6c001e6Ram16kRuntime>),
    /// ZX Spectrum Issue 5 / 6C001E-6 (48K, PAL).
    Issue5Ula6c001e6Ram48k(Box<SpectrumIssue5Ula6c001e6Ram48kRuntime>),
    /// ZX Spectrum Issue 5 / 6C001E-7 (16K, PAL).
    Issue5Ula6c001e7Ram16k(Box<SpectrumIssue5Ula6c001e7Ram16kRuntime>),
    /// ZX Spectrum Issue 5 / 6C001E-7 (48K, PAL).
    Issue5Ula6c001e7Ram48k(Box<SpectrumIssue5Ula6c001e7Ram48kRuntime>),
    /// ZX Spectrum Issue 6A / Ferranti (16K, PAL).
    Issue6ARam16k(Box<SpectrumIssue6ARam16kRuntime>),
    /// ZX Spectrum Issue 6A / Ferranti (48K, PAL).
    Issue6ARam48k(Box<SpectrumIssue6ARam48kRuntime>),
    /// ZX Spectrum 128K.
    Spectrum128K(Box<Spectrum128kRuntime>),
    /// Sinclair-branded Amstrad-built grey +2.
    SpectrumPlus2(Box<SpectrumPlus2Runtime>),
    /// ZX Spectrum +2A.
    SpectrumPlus2A(Box<SpectrumPlus2ARuntime>),
    /// ZX Spectrum +2B.
    SpectrumPlus2B(Box<SpectrumPlus2BRuntime>),
    /// ZX Spectrum +3.
    SpectrumPlus3(Box<SpectrumPlus3Runtime>),
    /// Pentagon 128 — Russian clone with no contention and Beta disk.
    Pentagon128(Box<Pentagon128Runtime>),
    /// Scorpion ZS-256 — Russian extended Spectrum with 256 KB RAM.
    ScorpionZS256(Box<ScorpionZS256Runtime>),
    /// Timex TC2048 — Portuguese 48K-compatible with SCLD hi-res.
    TimexTC2048(Box<TimexTC2048Runtime>),
    /// Timex TC2068 (PAL).
    TimexTC2068(Box<TimexTC2068Runtime>),
    /// Timex TS2068 (NTSC).
    TimexTS2068(Box<TimexTS2068Runtime>),
}

impl SpectrumRuntimeKind {
    /// Master half-cycles per frame for the active variant. Different
    /// Spectrum classes run at different master clocks: the 48K family
    /// at 14 MHz / 69888 hc/frame, the 128K family at 14.16 MHz / 70908,
    /// the +2A/+2B/+3 family at 17.7 MHz / 70908, the Pentagon at
    /// 14 MHz / 71680, the Scorpion at 14 MHz / 71680, the TC2048
    /// at the 48K rate, and the TC2068/TS2068 at their SCLD rate.
    /// Framebuffer pixels emitted per second for the active variant.
    ///
    /// A 352-pixel frame takes two pixels per T-state, so its clock is the
    /// CPU clock doubled. The Timex machines' frames are 704 pixels wide in
    /// every mode, so they take four, and their clock is doubled again;
    /// counting two would present every Timex picture twice as wide as it
    /// is. The CPU clock is the master crystal over the variant's divisor,
    /// which is where the classes part company. The 48K
    /// runs 14 MHz ÷ 4 for 7.00 MHz; the 128K runs four times the PAL colour
    /// subcarrier ÷ 5 for 7.09 MHz. Close enough to look like rounding, far
    /// enough that the picture is a different shape.
    ///
    /// Taken from the same timing tables as [`Self::frame_halfcycles`] rather
    /// than restated, so a corrected crystal reaches both.
    #[must_use]
    pub fn pixel_clock_hz(&self) -> f64 {
        use emu198x_common_sinclair_zx_spectrum::timing::{
            SCREEN_WIDTH, TIMING_48K, TIMING_128K, TIMING_PENTAGON, TIMING_PLUS2A, TIMING_SCORPION,
        };
        use emu198x_machine_timex_ts2068::TIMING_TS2068;
        let timing = match self {
            Self::Issue1Ram16k(_)
            | Self::Issue1Ram48k(_)
            | Self::Issue2Ram16k(_)
            | Self::Issue2Ram48k(_)
            | Self::Issue3Ram16k(_)
            | Self::Issue3Ram48k(_)
            | Self::Issue3BRam16k(_)
            | Self::Issue3BRam48k(_)
            | Self::Issue4ARam16k(_)
            | Self::Issue4ARam48k(_)
            | Self::Issue4BRam16k(_)
            | Self::Issue4BRam48k(_)
            | Self::Issue5Ula6c001e6Ram16k(_)
            | Self::Issue5Ula6c001e6Ram48k(_)
            | Self::Issue5Ula6c001e7Ram16k(_)
            | Self::Issue5Ula6c001e7Ram48k(_)
            | Self::Issue6ARam16k(_)
            | Self::Issue6ARam48k(_) => &TIMING_48K,
            Self::Spectrum128K(_) | Self::SpectrumPlus2(_) => &TIMING_128K,
            Self::SpectrumPlus2A(_) | Self::SpectrumPlus2B(_) | Self::SpectrumPlus3(_) => {
                &TIMING_PLUS2A
            }
            Self::Pentagon128(_) => &TIMING_PENTAGON,
            Self::ScorpionZS256(_) => &TIMING_SCORPION,
            Self::TimexTC2048(_) | Self::TimexTC2068(_) => &TIMING_48K,
            Self::TimexTS2068(_) => &TIMING_TS2068,
        };
        let pixels_per_tstate = 2.0 * f64::from(self.frame_width()) / SCREEN_WIDTH as f64;
        timing.master_hz as f64 / f64::from(timing.cpu_divisor) * pixels_per_tstate
    }

    #[must_use]
    pub fn frame_halfcycles(&self) -> u32 {
        use emu198x_common_sinclair_zx_spectrum::timing::{
            TIMING_48K, TIMING_128K, TIMING_PENTAGON, TIMING_PLUS2A, TIMING_SCORPION,
        };
        use emu198x_machine_timex_ts2068::TIMING_TS2068;
        match self {
            Self::Issue1Ram16k(_)
            | Self::Issue1Ram48k(_)
            | Self::Issue2Ram16k(_)
            | Self::Issue2Ram48k(_)
            | Self::Issue3Ram16k(_)
            | Self::Issue3Ram48k(_)
            | Self::Issue3BRam16k(_)
            | Self::Issue3BRam48k(_)
            | Self::Issue4ARam16k(_)
            | Self::Issue4ARam48k(_)
            | Self::Issue4BRam16k(_)
            | Self::Issue4BRam48k(_)
            | Self::Issue5Ula6c001e6Ram16k(_)
            | Self::Issue5Ula6c001e6Ram48k(_)
            | Self::Issue5Ula6c001e7Ram16k(_)
            | Self::Issue5Ula6c001e7Ram48k(_)
            | Self::Issue6ARam16k(_)
            | Self::Issue6ARam48k(_) => TIMING_48K.halfcycles_per_frame,
            Self::Spectrum128K(_) | Self::SpectrumPlus2(_) => TIMING_128K.halfcycles_per_frame,
            Self::SpectrumPlus2A(_) | Self::SpectrumPlus2B(_) | Self::SpectrumPlus3(_) => {
                TIMING_PLUS2A.halfcycles_per_frame
            }
            Self::Pentagon128(_) => TIMING_PENTAGON.halfcycles_per_frame,
            Self::ScorpionZS256(_) => TIMING_SCORPION.halfcycles_per_frame,
            Self::TimexTC2048(_) | Self::TimexTC2068(_) => TIMING_48K.halfcycles_per_frame,
            Self::TimexTS2068(_) => TIMING_TS2068.halfcycles_per_frame,
        }
    }

    /// Returns the Issue 3 runtime with 48 KiB fitted, if selected.
    pub fn as_issue3_48k_mut(&mut self) -> Option<&mut SpectrumIssue3Ram48kRuntime> {
        if let Self::Issue3Ram48k(rt) = self {
            Some(rt)
        } else {
            None
        }
    }
}

// Keep each concrete constructor in its own stack frame. Inlining all thirteen
// into the dispatch reserves the largest temporaries even when booting a 48K
// Spectrum, overflowing the Apple host's 512 KiB worker stack.
#[inline(never)]
fn build_boxed<T>(build: impl FnOnce() -> Result<T, MachineError>) -> Result<Box<T>, MachineError> {
    build().map(Box::new)
}

impl FamilyRuntime for SpectrumRuntimeKind {
    type Model = crate::Model;

    /// Build the requested Spectrum variant — SOLID 8 + the five exotics
    /// (Pentagon, Scorpion, Timex TC2048 / TC2068 / TS2068) — by routing
    /// to its concrete `SpectrumRuntime<M>::from_firmware` constructor.
    fn from_firmware(
        model: crate::Model,
        firmware: &FirmwareSet<'_>,
    ) -> Result<Self, MachineError> {
        Ok(match model {
            crate::Model::SpectrumIssue1Ram16kPal => Self::Issue1Ram16k(build_boxed(|| {
                SpectrumIssue1Ram16kRuntime::from_firmware(firmware)
            })?),
            crate::Model::SpectrumIssue1Ram48kPal => Self::Issue1Ram48k(build_boxed(|| {
                SpectrumIssue1Ram48kRuntime::from_firmware(firmware)
            })?),
            crate::Model::SpectrumIssue2Ram16kPal => Self::Issue2Ram16k(build_boxed(|| {
                SpectrumIssue2Ram16kRuntime::from_firmware(firmware)
            })?),
            crate::Model::SpectrumIssue2Ram48kPal => Self::Issue2Ram48k(build_boxed(|| {
                SpectrumIssue2Ram48kRuntime::from_firmware(firmware)
            })?),
            crate::Model::SpectrumIssue3Ram16kPal => Self::Issue3Ram16k(build_boxed(|| {
                SpectrumIssue3Ram16kRuntime::from_firmware(firmware)
            })?),
            crate::Model::SpectrumIssue3Ram48kPal => Self::Issue3Ram48k(build_boxed(|| {
                SpectrumIssue3Ram48kRuntime::from_firmware(firmware)
            })?),
            crate::Model::SpectrumIssue3BRam16kPal => Self::Issue3BRam16k(build_boxed(|| {
                SpectrumIssue3BRam16kRuntime::from_firmware(firmware)
            })?),
            crate::Model::SpectrumIssue3BRam48kPal => Self::Issue3BRam48k(build_boxed(|| {
                SpectrumIssue3BRam48kRuntime::from_firmware(firmware)
            })?),
            crate::Model::SpectrumIssue4ARam16kPal => Self::Issue4ARam16k(build_boxed(|| {
                SpectrumIssue4ARam16kRuntime::from_firmware(firmware)
            })?),
            crate::Model::SpectrumIssue4ARam48kPal => Self::Issue4ARam48k(build_boxed(|| {
                SpectrumIssue4ARam48kRuntime::from_firmware(firmware)
            })?),
            crate::Model::SpectrumIssue4BRam16kPal => Self::Issue4BRam16k(build_boxed(|| {
                SpectrumIssue4BRam16kRuntime::from_firmware(firmware)
            })?),
            crate::Model::SpectrumIssue4BRam48kPal => Self::Issue4BRam48k(build_boxed(|| {
                SpectrumIssue4BRam48kRuntime::from_firmware(firmware)
            })?),
            crate::Model::SpectrumIssue5Ula6c001e6Ram16kPal => {
                Self::Issue5Ula6c001e6Ram16k(build_boxed(|| {
                    SpectrumIssue5Ula6c001e6Ram16kRuntime::from_firmware(firmware)
                })?)
            }
            crate::Model::SpectrumIssue5Ula6c001e6Ram48kPal => {
                Self::Issue5Ula6c001e6Ram48k(build_boxed(|| {
                    SpectrumIssue5Ula6c001e6Ram48kRuntime::from_firmware(firmware)
                })?)
            }
            crate::Model::SpectrumIssue5Ula6c001e7Ram16kPal => {
                Self::Issue5Ula6c001e7Ram16k(build_boxed(|| {
                    SpectrumIssue5Ula6c001e7Ram16kRuntime::from_firmware(firmware)
                })?)
            }
            crate::Model::SpectrumIssue5Ula6c001e7Ram48kPal => {
                Self::Issue5Ula6c001e7Ram48k(build_boxed(|| {
                    SpectrumIssue5Ula6c001e7Ram48kRuntime::from_firmware(firmware)
                })?)
            }
            crate::Model::SpectrumIssue6ARam16kPal => Self::Issue6ARam16k(build_boxed(|| {
                SpectrumIssue6ARam16kRuntime::from_firmware(firmware)
            })?),
            crate::Model::SpectrumIssue6ARam48kPal => Self::Issue6ARam48k(build_boxed(|| {
                SpectrumIssue6ARam48kRuntime::from_firmware(firmware)
            })?),
            crate::Model::Spectrum128KPal => Self::Spectrum128K(build_boxed(|| {
                Spectrum128kRuntime::from_firmware(firmware)
            })?),
            crate::Model::SpectrumPlus2 => Self::SpectrumPlus2(build_boxed(|| {
                SpectrumPlus2Runtime::from_firmware(firmware)
            })?),
            crate::Model::SpectrumPlus2A => Self::SpectrumPlus2A(build_boxed(|| {
                SpectrumPlus2ARuntime::from_firmware(firmware)
            })?),
            crate::Model::SpectrumPlus2B => Self::SpectrumPlus2B(build_boxed(|| {
                SpectrumPlus2BRuntime::from_firmware(firmware)
            })?),
            crate::Model::SpectrumPlus3 => Self::SpectrumPlus3(build_boxed(|| {
                SpectrumPlus3Runtime::from_firmware(firmware)
            })?),
            crate::Model::Pentagon128 => {
                Self::Pentagon128(build_boxed(|| Pentagon128Runtime::from_firmware(firmware))?)
            }
            crate::Model::ScorpionZS256 => Self::ScorpionZS256(build_boxed(|| {
                ScorpionZS256Runtime::from_firmware(firmware)
            })?),
            crate::Model::TimexTC2048 => {
                Self::TimexTC2048(build_boxed(|| TimexTC2048Runtime::from_firmware(firmware))?)
            }
            crate::Model::TimexTC2068 => {
                Self::TimexTC2068(build_boxed(|| TimexTC2068Runtime::from_firmware(firmware))?)
            }
            crate::Model::TimexTS2068 => {
                Self::TimexTS2068(build_boxed(|| TimexTS2068Runtime::from_firmware(firmware))?)
            }
        })
    }

    fn native_frame_ticks(&self) -> u64 {
        u64::from(self.frame_halfcycles())
    }

    fn variant_ids() -> &'static [&'static str] {
        &crate::Model::VARIANT_IDS
    }

    fn model_from_id(id: &str) -> Option<crate::Model> {
        crate::Model::from_variant_id(id)
    }

    fn variant_id(model: crate::Model) -> &'static str {
        model.variant_id()
    }

    fn profile_for(model: crate::Model) -> MachineProfile {
        crate::profile_for(model)
    }

    fn rom_convention() -> emu198x_shell::RomConvention {
        // The bundles sit directly under the root, each in its own
        // directory, so the root is the ROM directory.
        emu198x_shell::RomConvention {
            env_var: Some("EMU198X_SPECTRUM_ROM_DIR"),
            dirs: &[""],
        }
    }

    fn firmware_sources(model: crate::Model) -> Vec<emu198x_shell::FirmwareSource> {
        model.firmware_sources()
    }
}

/// Forwards one method call to the active variant across all 13
/// `SpectrumRuntimeKind` cases, so each `MachineCore` /
/// `SpectrumLiveAccess` / `SessionQueryProvider` body fits on one line.
///
/// **Deliberately a macro — leave it.** This was reviewed against two
/// alternatives and kept on purpose (June 2026, #456):
///
/// - *Explicit 13-arm `match` per forwarder* (the Amiga's style, which
///   reads fine at its 3 variants): here it expands to ~440 lines where
///   12 of every 13 lines are byte-identical — reinstating exactly the
///   duplication this collapses — and makes every future variant a
///   34-site edit instead of one arm. The Spectrum clone space
///   (Pentagon, Scorpion, Didaktik, Timex, Eastern-bloc clones) is the
///   fleet's largest, so "the variant set is closed" is a hope, not a
///   guarantee; one arm keeps that bet free.
/// - *`Box<dyn>` to erase the enum*: rejected in
///   `decisions/runtime-internal-shape.md` — it would route
///   the hot per-tick `run_until` through a vtable and the query surface
///   (`variant_query_paths`, a static method) isn't object-safe.
///
/// This is the most benign macro class: private to one file, no
/// recursion, no token munching, and it preserves **static dispatch**.
/// Do not "simplify" it into hand-forwarding or `Box<dyn>`.
macro_rules! match_kind {
    ($self:expr, |$rt:ident| $body:expr) => {
        match $self {
            SpectrumRuntimeKind::Issue1Ram16k($rt) => $body,
            SpectrumRuntimeKind::Issue1Ram48k($rt) => $body,
            SpectrumRuntimeKind::Issue2Ram16k($rt) => $body,
            SpectrumRuntimeKind::Issue2Ram48k($rt) => $body,
            SpectrumRuntimeKind::Issue3Ram16k($rt) => $body,
            SpectrumRuntimeKind::Issue3Ram48k($rt) => $body,
            SpectrumRuntimeKind::Issue3BRam16k($rt) => $body,
            SpectrumRuntimeKind::Issue3BRam48k($rt) => $body,
            SpectrumRuntimeKind::Issue4ARam16k($rt) => $body,
            SpectrumRuntimeKind::Issue4ARam48k($rt) => $body,
            SpectrumRuntimeKind::Issue4BRam16k($rt) => $body,
            SpectrumRuntimeKind::Issue4BRam48k($rt) => $body,
            SpectrumRuntimeKind::Issue5Ula6c001e6Ram16k($rt) => $body,
            SpectrumRuntimeKind::Issue5Ula6c001e6Ram48k($rt) => $body,
            SpectrumRuntimeKind::Issue5Ula6c001e7Ram16k($rt) => $body,
            SpectrumRuntimeKind::Issue5Ula6c001e7Ram48k($rt) => $body,
            SpectrumRuntimeKind::Issue6ARam16k($rt) => $body,
            SpectrumRuntimeKind::Issue6ARam48k($rt) => $body,
            SpectrumRuntimeKind::Spectrum128K($rt) => $body,
            SpectrumRuntimeKind::SpectrumPlus2($rt) => $body,
            SpectrumRuntimeKind::SpectrumPlus2A($rt) => $body,
            SpectrumRuntimeKind::SpectrumPlus2B($rt) => $body,
            SpectrumRuntimeKind::SpectrumPlus3($rt) => $body,
            SpectrumRuntimeKind::Pentagon128($rt) => $body,
            SpectrumRuntimeKind::ScorpionZS256($rt) => $body,
            SpectrumRuntimeKind::TimexTC2048($rt) => $body,
            SpectrumRuntimeKind::TimexTC2068($rt) => $body,
            SpectrumRuntimeKind::TimexTS2068($rt) => $body,
        }
    };
}

impl SpectrumRuntimeKind {
    /// Starts or reattaches Z80 instruction observation for an interactive host.
    pub fn start_instruction_observation(&mut self) {
        use crate::profiling::ProfileMachine;
        match_kind!(self, |rt| rt
            .machine_mut()
            .cpu_mut()
            .start_execution_observation());
    }

    /// Pixel width of the active variant's framebuffer: 352, or 704 on the
    /// Timex machines, whose frame holds the 512-dot high-resolution mode.
    #[must_use]
    pub fn frame_width(&self) -> u32 {
        match_kind!(self, |rt| rt.frame_width())
    }

    /// Flushes any captured tape `SAVE` on the active variant to `.tap` bytes,
    /// or `None` if nothing was recorded (or the variant does not yet capture).
    #[must_use]
    pub fn flush_tape_image(&self) -> Option<Vec<u8>> {
        match_kind!(self, |rt| rt.flush_tape_image())
    }

    /// Discards any captured tape `SAVE` signal on the active variant.
    pub fn clear_tape_recording(&mut self) {
        match_kind!(self, |rt| rt.clear_tape_recording());
    }

    /// Plugs a Multiface into the active variant with its 8 KB ROM image.
    ///
    /// # Errors
    ///
    /// Returns an error if the image is not 8 KB or the variant hosts no
    /// Multiface.
    pub fn attach_multiface(&mut self, rom: &[u8]) -> Result<(), String> {
        match_kind!(self, |rt| rt.attach_multiface(rom))
    }

    /// Plugs an Interface 1 into the active variant with its 8 KB ROM
    /// image. Microdrive cartridges then load into the `microdrive-1` …
    /// `microdrive-8` slots as [`emu198x_shell::MediaKind::Cartridge`].
    ///
    /// # Errors
    ///
    /// Returns an error if the image is not 8 KB or the variant hosts no
    /// Interface 1.
    pub fn attach_interface1(&mut self, rom: &[u8]) -> Result<(), String> {
        match_kind!(self, |rt| rt.attach_interface1(rom))
    }

    /// Plugs a DivMMC into the active variant with its 8 KB EEPROM image.
    /// An SD card image then loads into the `sd-card-1` slot as
    /// [`emu198x_shell::MediaKind::Disk`].
    ///
    /// # Errors
    ///
    /// Returns an error if the image is not 8 KB or the variant hosts no
    /// DivMMC.
    pub fn attach_divmmc(&mut self, eeprom: &[u8]) -> Result<(), String> {
        match_kind!(self, |rt| rt.attach_divmmc(eeprom))
    }
}

impl MachineCore for SpectrumRuntimeKind {
    fn cycle_profile_timing(&self) -> Option<emu198x_shell::static_cycles::CycleTiming> {
        match_kind!(self, |rt| rt.cycle_profile_timing())
    }

    fn profile_cycles(
        &mut self,
        ticks: u32,
    ) -> Result<emu198x_shell::cycle_profile::CycleCounts, MachineError> {
        match_kind!(self, |rt| rt.profile_cycles(ticks))
    }

    fn profile_cycles_observed(
        &mut self,
        ticks: u32,
        observer: &mut dyn emu198x_shell::cycle_profile::CycleObserver,
    ) -> Result<emu198x_shell::cycle_profile::CycleCounts, MachineError> {
        match_kind!(self, |rt| rt.profile_cycles_observed(ticks, observer))
    }

    fn profile(&self) -> &MachineProfile {
        match_kind!(self, |rt| rt.profile())
    }

    fn time(&self) -> MachineTime {
        match_kind!(self, |rt| rt.time())
    }

    fn reset(&mut self, kind: ResetKind) {
        match_kind!(self, |rt| rt.reset(kind))
    }

    fn load_media(&mut self, media: &MediaSet<'_>) -> Result<(), MachineError> {
        match_kind!(self, |rt| rt.load_media(media))
    }

    fn eject_media(&mut self, slot: &str) -> Result<(), MachineError> {
        match_kind!(self, |rt| rt.eject_media(slot))
    }

    fn export_media(&self, slot: &str, format: &str) -> Result<Vec<u8>, MachineError> {
        match_kind!(self, |rt| rt.export_media(slot, format))
    }

    fn run_frame(&mut self, host: &mut HostIo<'_>) -> Result<RunResult, MachineError> {
        match_kind!(self, |rt| rt.run_frame(host))
    }

    fn run_until(
        &mut self,
        target: MachineTime,
        host: &mut HostIo<'_>,
    ) -> Result<RunResult, MachineError> {
        match_kind!(self, |rt| rt.run_until(target, host))
    }

    fn snapshot(&self) -> Result<Vec<u8>, MachineError> {
        match_kind!(self, |rt| rt.snapshot())
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<(), MachineError> {
        match_kind!(self, |rt| rt.restore(bytes))
    }

    fn command(&mut self, command: &ControlCommand) -> Result<(), MachineError> {
        match_kind!(self, |rt| rt.command(command))
    }

    /// This is the case the runtime argument exists for: switching variant
    /// changes the answer while the framebuffer keeps its dimensions.
    fn display(&self) -> Option<Display> {
        let region = self.profile().region;
        Some(Display::Television {
            region,
            pixel_clock_hz: self.pixel_clock_hz(),
            lines_per_tv_height: emu198x_shell::display::active_lines(region)?,
        })
    }

    fn capabilities(&self) -> emu198x_shell::CapabilitySet {
        match_kind!(self, |rt| rt.capabilities())
    }

    // The Spectrum joins the shared debug tier via `impl DebugPrimitives`
    // (see `debug.rs`), which the shell's blanket impl turns into
    // `DebugTarget`. Always present: the family enum is always backed by a
    // live Z80 machine.
    fn debug_target(&self) -> Option<&dyn emu198x_shell::DebugTarget> {
        Some(self)
    }
    fn debug_target_mut(&mut self) -> Option<&mut dyn emu198x_shell::DebugTarget> {
        Some(self)
    }

    // The Spectrum joins the shared watch tier via `impl WatchTarget` below,
    // which the generic `watch_memory_*` / `watch_ay_*` arms drive. Memory
    // watch is always available; AY watch is advertised family-wide but
    // `start_ay_watch` errors on the AY-less variants (16K/48K/+/TC2048).
    fn watch_target(&self) -> Option<&dyn emu198x_shell::WatchTarget> {
        Some(self)
    }
    fn watch_target_mut(&mut self) -> Option<&mut dyn emu198x_shell::WatchTarget> {
        Some(self)
    }

    fn port_io_target(&self) -> Option<&dyn emu198x_shell::PortIoTarget> {
        Some(self)
    }

    fn port_io_target_mut(&mut self) -> Option<&mut dyn emu198x_shell::PortIoTarget> {
        Some(self)
    }

    fn load_basic_program<Q: emu198x_shell::SessionQueryProvider<Self>>(
        session: &mut emu198x_shell::HeadlessSession<Self, Q>,
        source: &str,
        run: bool,
    ) -> Result<emu198x_shell::BasicProgramLoaded, emu198x_shell::LoaderError> {
        let program =
            format198x_sinclair_zx_spectrum_bas::tokenise_listing(source).map_err(|err| {
                emu198x_shell::LoaderError::Failed(format!("failed to tokenise: {err}"))
            })?;
        let result = crate::basic_loader::load_basic_program(
            session,
            &program,
            run,
            crate::basic_loader::DEFAULT_BASIC_LOADER_BOOT_FRAMES,
        )
        .map_err(|err| emu198x_shell::LoaderError::Failed(err.to_string()))?;
        Ok(emu198x_shell::BasicProgramLoaded {
            program_bytes: result.program_bytes,
            ran: result.ran,
        })
    }

    fn autoload_tape<Q: emu198x_shell::SessionQueryProvider<Self>>(
        session: &mut emu198x_shell::HeadlessSession<Self, Q>,
        slot: &str,
        max_boot_frames: u32,
    ) -> Result<emu198x_shell::TapeAutoloaded, emu198x_shell::LoaderError> {
        let frames = if max_boot_frames == 0 {
            crate::autoload::DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES
        } else {
            max_boot_frames
        };
        // Autoload starts from power-on. A machine that has already run has
        // usually cleared the copyright banner the helper waits for, and the
        // wait timed out with "boot was not detected" (#1569). Reset it,
        // keeping the tape in the deck; a machine that has not run yet is
        // left alone, so a fresh session still boots once.
        if session.time() != MachineTime::default() {
            session
                .reset(ResetKind::Hard)
                .map_err(|err| emu198x_shell::LoaderError::Failed(err.to_string()))?;
        }
        let result = crate::autoload::autoload_basic_tape(session, slot, frames)
            .map_err(|err| emu198x_shell::LoaderError::Failed(err.to_string()))?;
        Ok(emu198x_shell::TapeAutoloaded {
            slot: result.slot,
            boot_frames: result.boot.frames,
        })
    }

    fn set_machine<Q: emu198x_shell::SessionQueryProvider<Self>>(
        session: &mut emu198x_shell::HeadlessSession<Self, Q>,
        machine: &str,
    ) -> Result<emu198x_shell::VariantSwitched, emu198x_shell::LoaderError> {
        emu198x_shell::swap_variant(session, machine)
    }

    fn keyboard_target(&self) -> Option<&dyn emu198x_shell::KeyboardTarget> {
        Some(self)
    }
}

/// Characters the Spectrum puts on a red Symbol Shift legend, paired with the
/// keycap that carries them.
///
/// Without this the machine could type letters, digits, space and newline and
/// nothing else — every punctuation mark on a Spectrum is a Symbol Shift
/// chord, so `type_string` refused all of them and `PRINT 2+3` was not
/// typeable on the family the curriculum leans on hardest.
///
/// Measured on the real ROM: Symbol Shift chorded with every key, read back
/// through `screen.text.lines`. Chords that produce a BASIC token rather than
/// a character — `STOP`, `STEP`, `TO`, `THEN`, `AT`, `NOT`, `OR`, `AND` — and
/// the two-glyph operators `<=`, `>=`, `<>` are deliberately absent: they are
/// not single characters, and `press_keys` reaches them.
const SYMBOL_LEGENDS: &[(char, &str)] = &[
    ('!', "1"),
    ('@', "2"),
    ('#', "3"),
    ('$', "4"),
    ('%', "5"),
    ('&', "6"),
    ('\'', "7"),
    ('(', "8"),
    (')', "9"),
    ('_', "0"),
    ('*', "B"),
    ('?', "C"),
    ('^', "H"),
    ('-', "J"),
    ('+', "K"),
    ('=', "L"),
    ('.', "M"),
    (',', "N"),
    (';', "O"),
    ('"', "P"),
    ('<', "R"),
    ('>', "T"),
    ('/', "V"),
    // Spectrum character 96 is £, not ASCII's backtick (BASIC manual, Appendix A).
    ('£', "X"),
    (':', "Z"),
];

impl emu198x_shell::KeyboardTarget for SpectrumRuntimeKind {
    fn key_name_is_valid(&self, name: &str) -> bool {
        emu198x_common_sinclair_zx_spectrum::keyboard::SpectrumKey::from_name(name).is_some()
    }

    fn key_names_hint(&self) -> &'static str {
        "A-Z, 0-9, Space, Enter, CapsShift, SymbolShift; compound names \
         Edit, CapsLock, TrueVideo, InvVideo, Up/Down/Left/Right, Graphics, \
         Delete, Break, ExtendMode"
    }

    fn keys_for_char(&self, ch: char) -> Option<Vec<String>> {
        // Uppercase needs CapsShift; the default charset draws letters in
        // upper case, so a lowercase source char presses the bare keycap.
        let (key_name, needs_caps_shift) = match ch {
            'a'..='z' => (ch.to_ascii_uppercase().to_string(), false),
            'A'..='Z' => (ch.to_string(), true),
            '0'..='9' => (ch.to_string(), false),
            ' ' => ("Space".to_owned(), false),
            '\n' => ("Enter".to_owned(), false),
            // Everything else printable lives on a red Symbol Shift legend.
            _ => {
                let (_, key) = SYMBOL_LEGENDS.iter().find(|(c, _)| *c == ch)?;
                emu198x_common_sinclair_zx_spectrum::keyboard::SpectrumKey::from_name(key)?;
                return Some(vec!["SymbolShift".to_owned(), (*key).to_owned()]);
            }
        };
        // Skip anything the layout doesn't actually name.
        emu198x_common_sinclair_zx_spectrum::keyboard::SpectrumKey::from_name(&key_name)?;
        Some(if needs_caps_shift {
            vec!["CapsShift".to_owned(), key_name]
        } else {
            vec![key_name]
        })
    }

    fn key_timing(&self) -> emu198x_shell::KeyTiming {
        emu198x_shell::KeyTiming {
            default_hold_frames: 3,
            max_hold_frames: 600,
            press_settle_frames: 1,
            inter_key_settle_frames: 1,
            repeat_settle_frames: 3,
            default_type_settle_frames: 10,
        }
    }

    fn expand_named_key(&self, name: &str) -> Option<Vec<String>> {
        // The Spectrum's 40-key keyboard has no dedicated cursor/Edit/video
        // keys: those legends printed above the number row are CapsShift
        // chords. Expose them as friendly single names so `press_key("Edit")`
        // stands in for `press_keys ["CapsShift", "1"]`. Mapping per the
        // Spectrum keyboard faceplate (CapsShift + 1-0 = Edit / Caps Lock /
        // True Video / Inv Video / ← ↓ ↑ → / Graphics / Delete).
        let caps = |second: &str| Some(vec!["CapsShift".to_owned(), second.to_owned()]);
        // Normalise: drop whitespace/underscores, lower-case.
        let key: String = name
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '_')
            .flat_map(char::to_lowercase)
            .collect();
        match key.as_str() {
            "edit" => caps("1"),
            "capslock" => caps("2"),
            "truevideo" => caps("3"),
            "invvideo" | "inversevideo" => caps("4"),
            "left" | "arrowleft" | "cursorleft" => caps("5"),
            "down" | "arrowdown" | "cursordown" => caps("6"),
            "up" | "arrowup" | "cursorup" => caps("7"),
            "right" | "arrowright" | "cursorright" => caps("8"),
            "graph" | "graphics" => caps("9"),
            "delete" | "del" | "backspace" => caps("0"),
            "break" => caps("Space"),
            "extend" | "extendmode" => caps("SymbolShift"),
            _ => None,
        }
    }
}

impl emu198x_shell::WatchTarget for SpectrumRuntimeKind {
    fn supports_memory_watch(&self) -> bool {
        true
    }

    fn start_memory_watch(
        &mut self,
        addr: u32,
        len: u32,
    ) -> Result<u32, emu198x_shell::WatchError> {
        let start = u16::try_from(addr).map_err(|_| {
            emu198x_shell::WatchError::Invalid(format!(
                "address ${addr:08X} is outside the Z80 0000-FFFF address space"
            ))
        })?;
        let len_u16 = u16::try_from(len).map_err(|_| {
            emu198x_shell::WatchError::Invalid(format!(
                "`len` {len} exceeds the Z80 64 KiB address space"
            ))
        })?;
        self.start_memory_write_watch(start, len_u16)
            .map_err(|err| emu198x_shell::WatchError::Invalid(err.to_owned()))?;
        Ok(emu198x_common_sinclair_zx_spectrum::DEFAULT_WATCH_CAP as u32)
    }

    fn clear_memory_watch(&mut self) -> (bool, u32) {
        let captured = self
            .memory_write_watch_records()
            .map_or(0, |r| r.len() as u32);
        let had_watch = self.memory_write_watch_records().is_some();
        self.stop_memory_write_watch();
        (had_watch, captured)
    }

    fn memory_watch_range(&self) -> Option<(u32, u32)> {
        self.memory_write_watch_range()
            .map(|(lo, len)| (u32::from(lo), u32::from(len)))
    }

    fn memory_watch_records(&self) -> Option<Vec<emu198x_shell::WatchMemoryRecord>> {
        self.memory_write_watch_records().map(|records| {
            records
                .iter()
                .map(|r| emu198x_shell::WatchMemoryRecord {
                    pc: u32::from(r.pc),
                    addr: u32::from(r.addr),
                    value: u32::from(r.value),
                    cck: None,
                    size_bytes: 1,
                    source: None,
                })
                .collect()
        })
    }

    fn supports_ay_watch(&self) -> bool {
        true
    }

    fn start_ay_watch(&mut self) -> Result<u32, emu198x_shell::WatchError> {
        self.start_ay_write_watch()
            .map_err(|err| emu198x_shell::WatchError::Invalid(err.to_owned()))?;
        Ok(emu198x_common_sinclair_zx_spectrum::DEFAULT_AY_WATCH_CAP as u32)
    }

    fn clear_ay_watch(&mut self) -> (bool, u32) {
        let captured = self.ay_write_watch_records().map_or(0, |r| r.len() as u32);
        let had_watch = self.ay_write_watch_records().is_some();
        self.stop_ay_write_watch();
        (had_watch, captured)
    }

    fn ay_watch_records(&self) -> Option<Vec<emu198x_shell::WatchAyRecord>> {
        self.ay_write_watch_records().map(|records| {
            records
                .iter()
                .map(|r| emu198x_shell::WatchAyRecord {
                    pc: u32::from(r.pc),
                    register: r.register,
                    value: r.value,
                })
                .collect()
        })
    }
}

/// The shell's port-space verbs (`port_read` / `port_write`) over the
/// family's live bus access, so every variant gets them from the shared
/// executor and MCP registrar rather than a binary-side intercept.
impl emu198x_shell::PortIoTarget for SpectrumRuntimeKind {
    fn port_read(&mut self, port: u16) -> u8 {
        SpectrumLiveAccess::port_read(self, port)
    }

    fn port_write(&mut self, port: u16, value: u8) {
        SpectrumLiveAccess::port_write(self, port, value);
    }
}

impl SpectrumLiveAccess for SpectrumRuntimeKind {
    fn tape_is_loaded(&self) -> bool {
        match_kind!(self, |rt| rt.tape_is_loaded())
    }

    fn write_byte(&mut self, addr: u16, val: u8) {
        match_kind!(self, |rt| rt.write_byte(addr, val))
    }

    fn read_byte(&self, addr: u16) -> u8 {
        match_kind!(self, |rt| rt.read_byte(addr))
    }

    fn tape_is_playing(&self) -> bool {
        match_kind!(self, |rt| rt.tape_is_playing())
    }

    fn tape_rewind(&mut self) {
        match_kind!(self, |rt| rt.tape_rewind())
    }

    fn tape_seek_block(
        &mut self,
        direction: emu198x_common_sinclair_zx_spectrum::BlockSeek,
    ) -> bool {
        match_kind!(self, |rt| rt.tape_seek_block(direction))
    }

    fn start_memory_write_watch(&mut self, addr: u16, len: u16) -> Result<(), &'static str> {
        match_kind!(self, |rt| rt.start_memory_write_watch(addr, len))
    }

    fn stop_memory_write_watch(&mut self) {
        match_kind!(self, |rt| rt.stop_memory_write_watch())
    }

    fn memory_write_watch_records(
        &self,
    ) -> Option<&[emu198x_common_sinclair_zx_spectrum::MemoryWriteRecord]> {
        match_kind!(self, |rt| rt.memory_write_watch_records())
    }

    fn memory_write_watch_range(&self) -> Option<(u16, u16)> {
        match_kind!(self, |rt| rt.memory_write_watch_range())
    }

    fn clear_memory_write_watch_records(&mut self) {
        match_kind!(self, |rt| rt.clear_memory_write_watch_records())
    }

    fn z80_registers(&self) -> &emu198x_zilog_z80::Registers {
        match_kind!(self, |rt| rt.z80_registers())
    }

    fn z80_halted(&self) -> bool {
        match_kind!(self, |rt| rt.z80_halted())
    }

    fn z80_instruction_complete(&self) -> bool {
        match_kind!(self, |rt| rt.z80_instruction_complete())
    }

    fn step_instructions(&mut self, n: u32) -> u32 {
        match_kind!(self, |rt| rt.step_instructions(n))
    }

    fn run_until_pc(&mut self, target: u16, max_halfcycles: u32) -> (bool, u32, u32) {
        match_kind!(self, |rt| rt.run_until_pc(target, max_halfcycles))
    }

    fn supports_io_trace(&self) -> bool {
        match_kind!(self, |rt| rt.supports_io_trace())
    }

    fn start_io_trace(&mut self) {
        match_kind!(self, |rt| rt.start_io_trace());
    }

    fn take_io_trace(&mut self) -> Vec<SpectrumIoEvent> {
        match_kind!(self, |rt| rt.take_io_trace())
    }

    fn port_read(&mut self, port: u16) -> u8 {
        match_kind!(self, |rt| rt.port_read(port))
    }

    fn port_write(&mut self, port: u16, value: u8) {
        match_kind!(self, |rt| rt.port_write(port, value))
    }

    fn start_ay_write_watch(&mut self) -> Result<(), &'static str> {
        match_kind!(self, |rt| rt.start_ay_write_watch())
    }

    fn stop_ay_write_watch(&mut self) {
        match_kind!(self, |rt| rt.stop_ay_write_watch())
    }

    fn ay_write_watch_records(
        &self,
    ) -> Option<&[emu198x_common_sinclair_zx_spectrum::AyWriteRecord]> {
        match_kind!(self, |rt| rt.ay_write_watch_records())
    }

    fn clear_ay_write_watch_records(&mut self) {
        match_kind!(self, |rt| rt.clear_ay_write_watch_records())
    }

    fn apply_snapshot(&mut self, snap: &emu198x_common_sinclair_zx_spectrum::snapshot::Snapshot) {
        match_kind!(self, |rt| rt.apply_snapshot(snap))
    }
}

impl SessionQueryProvider<SpectrumRuntimeKind> for SpectrumSessionQueryProvider {
    fn query_paths(&self, runtime: &SpectrumRuntimeKind, prefix: Option<&str>) -> Vec<String> {
        match_kind!(runtime, |rt| self.query_paths(rt.as_ref(), prefix))
    }

    fn query(
        &self,
        runtime: &SpectrumRuntimeKind,
        path: &str,
    ) -> Result<Option<QueryResult>, QueryError> {
        match_kind!(runtime, |rt| self.query(rt.as_ref(), path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu198x_shell::{ResetKind, SessionQueryProvider};

    #[test]
    fn machine_core_dispatches_to_inner_variants() {
        let mut kind =
            SpectrumRuntimeKind::Issue3Ram48k(Box::new(SpectrumIssue3Ram48kRuntime::blank()));
        // Sanity: profile id starts with the family slug.
        assert!(kind.profile().profile_id.as_str().contains("48k"));
        // Reset is a no-op-ish call but must not panic across the
        // dispatch boundary.
        kind.reset(ResetKind::Hard);
    }

    #[test]
    fn query_provider_dispatches_to_inner_variants() {
        let kind =
            SpectrumRuntimeKind::Issue3Ram48k(Box::new(SpectrumIssue3Ram48kRuntime::blank()));
        let provider = SpectrumSessionQueryProvider;
        let paths = provider.query_paths(&kind, Some("tape."));
        assert!(
            paths.iter().any(|p| p.starts_with("tape.")),
            "expected at least one spectrum.tape.* path; got {paths:?}"
        );
    }

    #[test]
    fn step_advances_pc_through_runtime_kind() {
        let mut kind =
            SpectrumRuntimeKind::Issue3Ram48k(Box::new(SpectrumIssue3Ram48kRuntime::blank()));
        // Blank machine: PC=0, RAM/ROM uninitialised → opcodes are 0xFF
        // (RST $38) which pushes PC and jumps to $0038. Single-step
        // should leave PC != 0.
        let pc_before = kind.z80_registers().pc;
        let halfcycles = kind.step_instructions(1);
        let pc_after = kind.z80_registers().pc;
        assert_ne!(pc_after, pc_before, "step should advance PC");
        assert!(halfcycles > 0, "step should consume cycles");
    }

    #[test]
    fn ay_write_watch_dispatches_through_runtime_kind() {
        // 48K has no AY — start should error.
        let mut k48 =
            SpectrumRuntimeKind::Issue3Ram48k(Box::new(SpectrumIssue3Ram48kRuntime::blank()));
        assert!(k48.start_ay_write_watch().is_err());
        assert!(k48.ay_write_watch_records().is_none());

        // 128K has an AY — start should succeed, range should be present.
        let mut k128 = SpectrumRuntimeKind::Spectrum128K(Box::new(Spectrum128kRuntime::blank()));
        k128.start_ay_write_watch()
            .expect("128K supports the AY watch");
        assert!(k128.ay_write_watch_records().is_some());
        assert_eq!(
            k128.ay_write_watch_records()
                .expect("128K AY watch active")
                .len(),
            0
        );

        k128.stop_ay_write_watch();
        assert!(k128.ay_write_watch_records().is_none());
    }

    #[test]
    fn port_round_trips_through_runtime_kind() {
        // Port $FE on a 48K writes the border colour in bits 0-2.
        // After port_write(0xFE, 5), spectrum.border.colour should be 5.
        // Using a port_read on $FE returns the keyboard scan, not the
        // border, so we don't round-trip the value through port_read —
        // we only verify both methods reach the inner machine without
        // panic and don't return a fixed sentinel.
        let mut kind =
            SpectrumRuntimeKind::Issue3Ram48k(Box::new(SpectrumIssue3Ram48kRuntime::blank()));
        let before = kind.port_read(0x00FE);
        kind.port_write(0x00FE, 5);
        let after = kind.port_read(0x00FE);
        // Both reads should produce defined values (not panic). On a
        // blank machine with no keys pressed the high bits are stable
        // and the EAR bit is set/clear deterministically.
        assert_eq!(before, after, "no key press → keyboard scan unchanged");
    }

    #[test]
    fn run_until_pc_returns_within_budget() {
        let mut kind =
            SpectrumRuntimeKind::Issue3Ram48k(Box::new(SpectrumIssue3Ram48kRuntime::blank()));
        // Target an unlikely PC; budget is tiny so we expect timeout.
        let (reached, _hc, _instr) = kind.run_until_pc(0xCAFE, 1000);
        assert!(!reached, "0xCAFE should not be reached in a 1000-hc budget");
    }

    #[test]
    fn z80_registers_dispatch_through_runtime_kind() {
        let kind =
            SpectrumRuntimeKind::Issue3Ram48k(Box::new(SpectrumIssue3Ram48kRuntime::blank()));
        // Fresh Z80 has the well-known boot reset state: PC=0, SP=0xFFFF, AF=0xFFFF.
        let regs = kind.z80_registers();
        assert_eq!(regs.pc, 0x0000);
        assert_eq!(regs.sp, 0xFFFF);
        assert_eq!(regs.af, 0xFFFF);
        assert!(!kind.z80_halted());
    }

    #[test]
    fn named_compound_keys_expand_to_capsshift_chords() {
        use emu198x_shell::KeyboardTarget;
        let kind =
            SpectrumRuntimeKind::Issue3Ram48k(Box::new(SpectrumIssue3Ram48kRuntime::blank()));

        let caps = |s: &str| Some(vec!["CapsShift".to_owned(), s.to_owned()]);
        // The number-row legends, per the Spectrum faceplate.
        assert_eq!(kind.expand_named_key("Edit"), caps("1"));
        assert_eq!(kind.expand_named_key("True Video"), caps("3"));
        assert_eq!(kind.expand_named_key("inv video"), caps("4"));
        assert_eq!(kind.expand_named_key("graphics"), caps("9"));
        assert_eq!(kind.expand_named_key("delete"), caps("0"));
        // Cursor keys (CapsShift + 5-8) and the two non-digit chords.
        assert_eq!(kind.expand_named_key("up"), caps("7"));
        assert_eq!(kind.expand_named_key("ArrowRight"), caps("8"));
        assert_eq!(kind.expand_named_key("Break"), caps("Space"));
        assert_eq!(kind.expand_named_key("Extend Mode"), caps("SymbolShift"));
        // A plain key is not a compound name — it stays a single keystroke.
        assert_eq!(kind.expand_named_key("A"), None);
        assert_eq!(kind.expand_named_key("CapsShift"), None);
    }

    #[test]
    fn memory_write_watch_dispatches_through_runtime_kind() {
        let mut kind =
            SpectrumRuntimeKind::Issue3Ram48k(Box::new(SpectrumIssue3Ram48kRuntime::blank()));
        assert!(kind.memory_write_watch_range().is_none());
        assert!(kind.memory_write_watch_records().is_none());

        kind.start_memory_write_watch(0x4000, 0x300)
            .expect("48K supports the write watch");
        assert_eq!(kind.memory_write_watch_range(), Some((0x4000, 0x300)));
        assert!(kind.memory_write_watch_records().is_some());

        kind.stop_memory_write_watch();
        assert!(kind.memory_write_watch_range().is_none());
        assert!(kind.memory_write_watch_records().is_none());
    }
}

#[cfg(test)]
mod symbol_legend_tests {
    use super::SYMBOL_LEGENDS;
    use emu198x_common_sinclair_zx_spectrum::keyboard::SpectrumKey;

    /// A legend naming a key the layout does not have is refused rather than
    /// typed, so a typo here costs a character and reports nothing.
    #[test]
    fn every_legend_names_a_key_this_machine_has() {
        assert!(SpectrumKey::from_name("SymbolShift").is_some());
        for (legend, key) in SYMBOL_LEGENDS {
            assert!(
                SpectrumKey::from_name(key).is_some(),
                "legend {legend:?} names {key:?}, which the layout does not have"
            );
        }
    }

    /// Two legends on one keycap would mean the second is unreachable, and
    /// two keycaps for one character means one of them is wrong.
    #[test]
    fn legends_are_one_to_one() {
        let mut chars: Vec<char> = SYMBOL_LEGENDS.iter().map(|(c, _)| *c).collect();
        chars.sort_unstable();
        let before = chars.len();
        chars.dedup();
        assert_eq!(before, chars.len(), "a character is listed twice");

        let mut keys: Vec<&str> = SYMBOL_LEGENDS.iter().map(|(_, k)| *k).collect();
        keys.sort_unstable();
        let before = keys.len();
        keys.dedup();
        assert_eq!(before, keys.len(), "a keycap carries two legends");
    }

    /// Every punctuation mark on a Spectrum is a Symbol Shift chord, so
    /// without these the machine cannot be given an expression at all.
    #[test]
    fn the_punctuation_a_basic_line_needs_is_reachable() {
        for ch in [
            '+', '-', '*', '/', '=', '<', '>', '"', ';', ':', ',', '.', '?', '(', ')', '$',
        ] {
            assert!(
                SYMBOL_LEGENDS.iter().any(|(c, _)| *c == ch),
                "{ch:?} is still unreachable"
            );
        }
    }

    /// These keycaps carry BASIC *tokens* under Symbol Shift, not characters —
    /// Shift-A is `STOP`, Shift-Q is `<=`. Listing one would map a character
    /// onto a chord that inserts a whole keyword.
    #[test]
    fn keys_carrying_tokens_are_not_legends() {
        for key in ["A", "D", "E", "F", "G", "I", "Q", "S", "U", "W", "Y"] {
            assert!(
                !SYMBOL_LEGENDS.iter().any(|(_, k)| *k == key),
                "{key:?} carries a token under Symbol Shift, not a character"
            );
        }
    }
}
