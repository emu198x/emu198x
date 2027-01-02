//! Shared ECS board wiring for fixed A500+ and A600 owners.
//!
//! The machine composes the shared ECS chipset substrate into A500+ and A600
//! board configurations. A600 construction adds the Gayle IDE / PCMCIA gate
//! array; A500+ construction leaves that bus component absent.

mod agnus;
mod denise;
use std::collections::VecDeque;

use common_commodore_amiga::board::{
    BusResponse, BusTransaction, TICKS_PER_CCK, WatchingChipRamBus,
};
use common_commodore_amiga::denise_thread::{BlankingInputs, BlankingRule};
use common_commodore_amiga::driver::{AmigaDriver, CpuBoundary};
pub use common_commodore_amiga::{
    AMIGA_CPU_BOUNDARY_QUEUE_CAPACITY, AmigaInputDiagnosticSnapshot, AmigaMemoryWriteRecord,
    AmigaMemoryWriteSource, AmigaSchedulerDiagnosticSnapshot, AmigaTrackStreamDiagnosticSnapshot,
    BlitterInterruptStage, ExtraJoysticks, ParallelJoysticks, ParallelPort, PaulaIplStage,
    PcmciaSlot, PcmciaSlotSave, PcmciaSlotState, RamCard, SlotCard,
};
use common_commodore_amiga::{ActiveCpu, CpuClock, CpuDomainPhase, cia, copper, memory, rtc};

pub use agnus::{
    Agnus, AgnusEcs, AgnusRegion, BlitterCckOutcome, CckBusPlan, NTSC_CCKS_PER_FRAME,
    NTSC_FRAME_TICKS, NTSC_LINES_PER_FRAME, PAL_CCKS_PER_FRAME, PAL_FRAME_LINES, PAL_FRAME_TICKS,
    PAL_LINE_CCKS, PAL_LINE_TICKS, PAL_LINES_PER_FRAME, SlotOwner, VBL_END_LINE, bits,
};
pub use cia::{Cia, CiaExt};
pub use copper::Copper;
pub use denise::{Denise, DeniseEcs, FB_HEIGHT, FB_WIDTH};
pub use emu198x_commodore_amiga_autoconfig::{AutoconfigBoard, AutoconfigState};
pub use emu198x_commodore_denise_ecs::DeniseEcsBlankingStages;
pub use emu198x_commodore_gary::{ChipSelect, Gary};
use emu198x_commodore_gayle::{
    AGA_GAYLE_ID_PORT, CompactFlashCard, GayleRegisterState, PCMCIA_ATTR_START,
};
pub use emu198x_commodore_gayle::{Gayle, GayleDiagnosticSnapshot, GayleIdeState, IdeGeometry};
use emu198x_commodore_paula_8364::bits::{
    POTGOR_BTN_PORT0_MIDDLE, POTGOR_BTN_PORT0_RIGHT, POTGOR_BTN_PORT1_MIDDLE,
    POTGOR_BTN_PORT1_RIGHT, POTGOR_DAT_ALL,
};
use emu198x_commodore_paula_8364::decode as paula_decode;
pub use emu198x_commodore_paula_8364::{
    AudioControls, AudioField, IntSource, Paula8364, PaulaChannel, PotCharge, SerialPort,
};
pub use emu198x_peripheral_commodore_amiga_floppy::Adf;
pub use emu198x_peripheral_commodore_amiga_floppy::{
    AmigaFloppyChain, AmigaFloppyDrive, DriveStatus, MAX_DRIVES,
};
pub use emu198x_peripheral_commodore_amiga_keyboard::AmigaKeyboard;
pub use memory::{CHIP_RAM_SIZE, DEFAULT_CHIP_RAM_SIZE, Memory};
pub use rtc::{Msm6242RtcDiagnosticSnapshot, RTC_BASE};

use motorola_68000::Cpu68000;
pub use motorola_68000::CpuModel;
use rtc::Msm6242Rtc;

const CUSTOM_BASE: u32 = 0x00DF_0000;
const CUSTOM_TOP: u32 = 0x00E0_0000;
const SLOW_RAM_BASE: u32 = 0x00C0_0000;
/// `$D80000-$DDFFFF`: the part of Gary's `$C00000-$DFFFFF` bank that does
/// not answer as the custom registers on a 5719 Gary board.
const GARY_CUSTOM_GAP_BASE: u32 = 0x00D8_0000;
const GARY_CUSTOM_GAP_TOP: u32 = 0x00DE_0000;
/// `$E00000-$E7FFFF`: the 5719 Gary's second Kickstart window.
const GARY_ROM_ALIAS_BASE: u32 = 0x00E0_0000;
const GARY_ROM_ALIAS_TOP: u32 = 0x00E8_0000;
const KICKSTART_BASE: u32 = 0x00F8_0000;
/// Zorro-II autoconfig probe window — the first unconfigured board
/// answers here until `expansion.library` writes its base-address
/// pair to `$E8004A` / `$E80048`.
const AUTOCONFIG_BASE: u32 = 0x00E8_0000;
const AUTOCONFIG_TOP: u32 = 0x00E8_0080;

/// RAM layout for an Amiga instance.
///
/// Chip RAM lives at `$000000` and is required. Slow RAM is the A501-
/// style trapdoor expansion at `$C00000`. Fast RAM is a Zorro-II
/// autoconfig board; `fast_kb` keeps the runtime preset surface stable across
/// the autoconfig wiring.
///
/// One entry in the diagnostic blit log.
pub type BlitLogEntry = (u64, u32, u16, u16, u32, u32, u32, u32, u16);

pub use common_commodore_amiga::RamConfig;
use common_commodore_amiga::raw_track::{feed_raw_cell, raw_track_words};

/// Convert drive status (active-high booleans) into the CIA-A PRA
/// external-input byte Kickstart reads via `$BFE001`.
///
/// Non-disk bits (PA0=OVL out, PA1=/LED out, PA6=FIR0, PA7=FIR1)
/// default high. Disk bits default high and are pulled low when the
/// corresponding drive signal is asserted.
fn drive_pra_byte(s: &DriveStatus) -> u8 {
    let mut v = 0b1111_1111u8;
    if s.disk_change {
        v &= !(1 << 2);
    }
    if s.write_protect {
        v &= !(1 << 3);
    }
    if s.track0 {
        v &= !(1 << 4);
    }
    if s.ready {
        v &= !(1 << 5);
    }
    v
}

fn joydat(x: u8, y: u8) -> u16 {
    (u16::from(y) << 8) | u16::from(x)
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct JoystickState {
    up: bool,
    down: bool,
    left: bool,
    right: bool,
    fire: bool,
    /// Second / third fire buttons (two-button or CD32-style pad). Read
    /// back via POTGOR, not CIA-A PRA — see `set_joystick_control`.
    button2: bool,
    button3: bool,
}

impl JoystickState {
    fn set_control(&mut self, name: &str, pressed: bool) -> bool {
        match name.to_ascii_lowercase().as_str() {
            "up" => self.up = pressed,
            "down" => self.down = pressed,
            "left" => self.left = pressed,
            "right" => self.right = pressed,
            "fire" | "button" | "button1" => self.fire = pressed,
            "fire2" | "button2" => self.button2 = pressed,
            "fire3" | "button3" => self.button3 = pressed,
            _ => return false,
        }
        true
    }

    fn switches(self) -> [bool; 7] {
        [
            self.up,
            self.down,
            self.left,
            self.right,
            self.fire,
            self.button2,
            self.button3,
        ]
    }

    fn from_switches([up, down, left, right, fire, button2, button3]: [bool; 7]) -> Self {
        Self {
            up,
            down,
            left,
            right,
            fire,
            button2,
            button3,
        }
    }

    // Amiga joysticks are cross-wired into the two pot pairs: the X pair
    // (JOYxDAT bits 1,0) carries RIGHT (both bits) and DOWN (low-bit
    // toggle); the Y pair (bits 9,8) carries LEFT and UP. Verified
    // against vAmiga Joystick::joydat() + HRM Appendix A:
    //   Right = X1 · Left = Y1 · Down = X0 xor X1 · Up = Y0 xor Y1
    fn x_bits(self) -> u8 {
        let right = self.right && !self.left;
        let down = self.down && !self.up;
        (u8::from(right) << 1) | u8::from(right ^ down)
    }

    fn y_bits(self) -> u8 {
        let left = self.left && !self.right;
        let up = self.up && !self.down;
        (u8::from(left) << 1) | u8::from(left ^ up)
    }
}

const DEBUG_RTC_LOG_LIMIT: usize = 4096;

// `ChipRamBus`, `BusTransaction`, `BusResponse`, `TICKS_PER_CCK`, and
// `CIA_E_CLOCK_DIVISOR` are shared board glue, relocated to
// `common_commodore_amiga::board` (#34) and imported above.

/// Fixed construction identity for shared ECS board wiring.
pub trait Configuration: 'static {
    /// Physical video standard.
    const REGION: AgnusRegion;
    /// A600 Gayle fitting.
    const HAS_GAYLE: bool;
    /// Historical A500+ onboard clock, independent of expansions.
    const ONBOARD_RTC: bool = !Self::HAS_GAYLE;
    /// Registry owner ID.
    const MACHINE_ID: &'static str;
    /// Stock RAM fitted to the board.
    const DEFAULT_RAM: RamConfig = RamConfig {
        chip_kb: 1024,
        slow_kb: 0,
        fast_kb: 0,
    };
}

/// Shared ECS wiring fixed by its owner marker.
pub struct EcsCore<C: Configuration> {
    _configuration: std::marker::PhantomData<C>,
    cpu: ActiveCpu,
    /// Exact active-CPU edges emitted per Amiga system tick.
    cpu_clock: CpuClock,
    /// Unconsumed CPU edges when exact instruction stepping stops part-way
    /// through one Amiga system tick.
    cpu_domain_phase: CpuDomainPhase,
    /// C1 bus-cycle state carried between system ticks.
    c1_bus_sync: common_commodore_amiga::c1_sync::C1BusSync,
    memory: Memory,
    /// Floppy drives DF0 to DF3 — head / motor / MFM track encoder per
    /// drive. They respond to CIA-B PRB control pulses and feed CIA-A
    /// PRA status bits + MFM words into Paula's disk DMA engine.
    drives: AmigaFloppyChain,
    /// Cached encoded MFM track for the DMA drive's current (unit, cyl,
    /// head). Re-encoded on demand when the head moves, another drive
    /// is selected or a new disk is inserted; `None` if no disk is present or the head is at a
    /// cylinder we haven't encoded yet this access.
    track_cache: Option<(usize, u32, u32, Vec<u8>)>,
    /// Word cursor into `track_cache.3` — next word to feed to Paula. On a
    /// raw track, `common_commodore_amiga::raw_track` keeps its cell here.
    track_word_cursor: usize,
    /// CCKs remaining before the next MFM word is pushed to Paula.
    /// One word every `DISK_BYTE_CCK_SLOW * 2` CCKs in 250 kbit/s
    /// (ADKCON.FAST clear) mode, or `DISK_BYTE_CCK_FAST * 2` in fast.
    track_pacer: u16,
    /// Keyboard controller — produces $FD + $FE power-up sequence and
    /// encoded key events, ticked at the CIA E-clock rate.
    keyboard: AmigaKeyboard,
    /// Last-observed CIA-A CRA bit 6 (SPMODE). The keyboard treats a
    /// 0→1 transition as a handshake: the host has read SDR and is
    /// ready for the next byte.
    prev_cia_a_spmode: bool,
    /// Address decoder — maps 24-bit CPU addresses to chip selects.
    /// Configured once at construction (A500 + slow RAM) and read-
    /// only thereafter.
    gary: Gary,
    /// Battery-backed old-address RTC (`$DC0000`) used by A500+A501-
    /// style configurations. Advances from completed emulated system ticks.
    rtc: Msm6242Rtc,
    /// Zorro-II autoconfig board, present when the `RamConfig` asks
    /// for fast RAM. `None` when `fast_kb == 0`. Answers at the probe
    /// window `$E80000-$E8007F` until `expansion.library` writes both
    /// halves of the base-address pair; thereafter serves RAM from
    /// its assigned base.
    autoconfig: Option<AutoconfigBoard>,
    cia_a: Cia,
    cia_b: Cia,
    paula: Paula8364,
    /// Mouse/joystick counter state for controller port 0 (JOY0DAT).
    joy0_x: u8,
    joy0_y: u8,
    /// Mouse/joystick counter state for controller port 1 (JOY1DAT).
    joy1_x: u8,
    joy1_y: u8,
    /// Active-low left mouse/fire buttons sampled through CIA-A PRA.
    port0_left_button_pressed: bool,
    port1_left_button_pressed: bool,
    /// Digital joystick state for controller port 1.
    /// A digital joystick in control port 1, where the mouse usually is.
    joystick0: JoystickState,
    joystick1: JoystickState,
    parallel_port: ParallelPort,
    agnus: AgnusEcs,
    copper: Copper,
    denise: Denise,
    /// A600 Gayle gate array. Absent on A500+ board configurations.
    ///
    /// The current component implements IDE task-file and control-register
    /// decode at `$DA0000-$DBFFFF`; an IDE backend remains absent.
    gayle: Option<Gayle>,
    /// The PCMCIA slot an A600's Gayle decodes. Always empty without a Gayle.
    pcmcia: PcmciaSlot,
    tick_count: u64,
    /// Sub-CCK phase: 0 at the first tick of a CCK (fetch/reload
    /// events fire here), 1 at the second tick. Flips each tick.
    cck_phase: u8,
    /// Previous vertical-blank interval state. The transition into
    /// blanking generates the once-per-frame `VERTB` request. Other
    /// frame-start events use their own beam predicates.
    prev_vertb_level: bool,
    /// Last sampled CIA-A interrupt-input state. Retained in machine
    /// snapshots; Paula request generation is level-sensitive.
    prev_cia_a_irq: bool,
    /// Last sampled CIA-B interrupt-input state.
    prev_cia_b_irq: bool,
    /// Paula's IPL output stage: the levels on their way to the CPU.
    paula_ipl: PaulaIplStage,
    /// Blitter interrupts between Agnus and INTREQ.
    blitter_interrupt: BlitterInterruptStage,
    e_clock_phase: u64,
    /// Bounded instruction-boundary observations. This diagnostic queue is
    /// intentionally excluded from machine snapshots.
    cpu_boundaries: VecDeque<CpuBoundary>,
    /// Diagnostic: count of unique custom-register read offsets seen
    /// since reset, indexed by offset / 2.
    pub debug_reg_read_counts: std::collections::HashMap<u16, u64>,
    /// Diagnostic: peak INTENA value seen during boot. Bit 14 set
    /// here would prove the boot has reached the master-enable code
    /// path even if INTENA is later cleared.
    pub debug_peak_intena: u16,
    /// Diagnostic: cumulative count of CPU writes to INTENA ($DFF09A).
    pub debug_intena_writes: u64,
    /// Diagnostic: per-write log of every INTENA store, captured to
    /// help trace the master-enable lifecycle. Each entry is
    /// `(cck, pc, written_word, intena_before, intena_after)`. Only
    /// writes that actually change INTENA are kept (purely-no-op
    /// writes still count toward `debug_intena_writes`).
    pub debug_intena_log: Vec<(u64, u32, u16, u16, u16)>,
    /// Diagnostic: log of COP1LC writes (when either high or low
    /// half is written). Entry: (cck, pc, new_cop1lc). Lets us see
    /// who installs the strap copper list (or doesn't).
    pub debug_cop1lc_log: Vec<(u64, u32, u32)>,
    /// Same for COP2LC.
    pub debug_cop2lc_log: Vec<(u64, u32, u32)>,
    /// Diagnostic: log of Paula disk-register writes. Entry is
    /// `(cck, pc, reg_offset, value)` where reg_offset is the
    /// custom-register offset ($020/$022 = DSKPT, $024 = DSKLEN,
    /// $026 = DSKDAT, $07E = DSKSYNC). Lets us see how trackdisk
    /// pokes the disk controller before we add any behaviour.
    pub debug_dsk_log: Vec<(u64, u32, u16, u16)>,
    /// Diagnostic: log of DMACON writes. Entry is
    /// `(cck, pc, raw_val, dmacon_before, dmacon_after)`. Captures
    /// every write to $DFF096; lets us see who enables / disables
    /// BPLEN / SPREN / etc. during boot.
    pub debug_dmacon_log: Vec<(u64, u32, u16, u16, u16)>,
    /// Diagnostic: count of BLTSIZE writes (every one starts a
    /// blit). Independent of whether the blit actually touched
    /// chip RAM — just counts the "CPU kicked a blit" events.
    pub debug_blit_starts: u64,
    /// Diagnostic: log of BLTSIZE writes that triggered a blit.
    /// Entry is `(cck, pc, bltcon0, bltcon1, bltapt, bltbpt,
    /// bltcpt, bltdpt, bltsize)`. Captures the parameters at the
    /// moment the blit was kicked off — so we can replay any
    /// suspicious blit and find issues with B→D copy paths.
    pub debug_blit_log: Vec<BlitLogEntry>,
    /// Diagnostic: log of CIA-A register writes. Entry is
    /// `(cck, pc, reg, raw_val)` where reg is 0..=$F. Lets us see
    /// how timer.device and other code start/stop the CIA-A timers.
    pub debug_cia_a_cr_log: Vec<(u64, u32, u8, u8)>,
    /// Same for CIA-B.
    pub debug_cia_b_cr_log: Vec<(u64, u32, u8, u8)>,
    /// Diagnostic: log of Copper MOVEs routed through the custom
    /// register dispatcher. Entry is `(cck, vpos, hpos, reg, val)`.
    /// Useful for confirming which BPLCON0 mode word is actually
    /// applied during the visible desktop, rather than inferring
    /// from the source template in RAM.
    pub debug_copper_move_log: Vec<(u64, u16, u16, u16, u16)>,
    /// Diagnostic: log of CPU custom-register writes. Entry is
    /// `(cck, pc, addr24, offset, raw_val, is_word)`. Used to catch
    /// byte-write behaviour differences against the archive machine,
    /// especially for display registers like BPLCON0.
    pub debug_custom_write_log: Vec<(u64, u32, u32, u16, u16, bool)>,
    /// Diagnostic: half-open memory range observed by both the legacy
    /// CPU-only tuple stream and the source-aware all-writer stream.
    pub debug_watch_addr: Option<(u32, u32)>,
    /// Source-aware write stream used by the shared runtime watch. CPU entries
    /// mirror `debug_watch_writes`; blitter D and disk read-DMA writes appear
    /// only here.
    pub debug_memory_watch_writes: Vec<AmigaMemoryWriteRecord>,
    /// Legacy CPU-only tuple stream retained for existing diagnostics.
    pub debug_watch_writes: Vec<(u64, u32, u32, u16, bool)>,
    /// Diagnostic: bounded log of CPU RTC bus accesses. Entry is
    /// `(cck, pc, addr24, is_read, is_word, value)`, where `value`
    /// is the delivered word/byte payload. Used to trace KS 1.3's
    /// direct old-address clock probes at `$DC0000`.
    pub debug_rtc_log: Vec<(u64, u32, u32, bool, bool, u16)>,
    /// Diagnostic: log of every BPLCON0 (`$0100`) write. Entry is
    /// `(cck, pc, val)`. Mirrored from the A1200 instrumentation so
    /// the family MCP `bplcon0_log` tool surfaces data on every
    /// chipset. Bounded at 8192 entries.
    pub debug_bplcon0_log: Vec<(u64, u32, u16)>,
    /// Diagnostic: log of palette writes — COLOR (`$0180..$01BE`),
    /// BPLCON3 (`$0106`) and BPLCON4 (`$010C`). Entry is `(cck, pc,
    /// reg_offset, value, bplcon3_at_write)`. ECS has a real BPLCON3
    /// register (carrying sprite-resolution / programmable-sync /
    /// border-blank bits) so the fifth field is `Some` with the live
    /// value at write-time. ECS doesn't drive AGA-style palette
    /// banking (that's Lisa-only) — the bank bits decoded from
    /// BPLCON3 are simply unused on ECS hardware.
    pub debug_palette_log: Vec<(u64, u32, u16, u16, Option<u16>)>,
    /// Diagnostic: log of every CPU read from a chipset register.
    /// Entry is `(cck, pc, offset, returned_value)`.
    pub debug_reg_read_log: Vec<(u64, u32, u16, u16)>,
}

/// Persistable Amiga (OCS) machine state.
///
/// Captures every chip + every machine-level field whose value affects
/// future behaviour. Diagnostic logs (`debug_*`) are deliberately
/// excluded — they are observability, not state. Disk media is also
/// excluded; the runtime envelope re-mounts disks separately so
/// snapshots reference disks by source rather than embedding ~1 MiB of
/// MFM bytes per inserted floppy.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct AmigaEcsSnapshot {
    cpu: ActiveCpu,
    cpu_clock: CpuClock,
    cpu_domain_phase: CpuDomainPhase,
    /// The runtime envelope carries this as its trailing field (version 69),
    /// so saves from versions 66 to 68 keep their byte layout.
    #[serde(
        serialize_with = "common_commodore_amiga::c1_sync::serialize_in_machine",
        deserialize_with = "common_commodore_amiga::c1_sync::deserialize_in_machine"
    )]
    c1_bus_sync: common_commodore_amiga::c1_sync::C1BusSync,
    memory: Memory,
    drives: AmigaFloppyChain,
    track_cache: Option<(usize, u32, u32, Vec<u8>)>,
    track_word_cursor: usize,
    track_pacer: u16,
    keyboard: AmigaKeyboard,
    prev_cia_a_spmode: bool,
    gary: Gary,
    rtc: Msm6242Rtc,
    autoconfig: Option<AutoconfigBoard>,
    cia_a: Cia,
    cia_b: Cia,
    paula: Paula8364,
    joy0_x: u8,
    joy0_y: u8,
    joy1_x: u8,
    joy1_y: u8,
    port0_left_button_pressed: bool,
    port1_left_button_pressed: bool,
    joystick1: JoystickState,
    agnus: AgnusEcs,
    copper: Copper,
    denise: Denise,
    gayle: Option<GayleRegisterState>,
    tick_count: u64,
    cck_phase: u8,
    prev_vertb_level: bool,
    prev_cia_a_irq: bool,
    prev_cia_b_irq: bool,
    e_clock_phase: u64,
    #[serde(with = "common_commodore_amiga::paula_ipl::stage_field")]
    paula_ipl: PaulaIplStage,
    /// Blitter interrupts between Agnus and INTREQ.
    #[serde(with = "common_commodore_amiga::blitter_interrupt::stage_field")]
    blitter_interrupt: BlitterInterruptStage,
}

impl AmigaEcsSnapshot {
    pub fn blitter_b_shift_latch(&self) -> Option<(u16, u16)> {
        self.agnus.blitter_b_shift_latch()
    }

    pub fn restore_blitter_b_shift_latch(&mut self, latch: Option<(u16, u16)>) {
        self.agnus.restore_blitter_b_shift_latch(latch);
    }

    /// The last word the blitter made for D.
    #[must_use]
    pub fn blitter_d_hold(&self) -> u16 {
        self.agnus.blitter_d_hold()
    }

    /// Replace the last word the blitter made for D.
    pub fn restore_blitter_d_hold(&mut self, word: u16) {
        self.agnus.restore_blitter_d_hold(word);
    }

    /// Whether sprite DMA was enabled as each of the last two CCKs ended.
    #[must_use]
    pub fn sprite_enable_history(&self) -> [bool; 2] {
        self.agnus.sprite_enable_history()
    }

    /// Restore that history, or take the current setting if a save lacks it.
    pub fn restore_sprite_enable_history(&mut self, history: Option<[bool; 2]>) {
        self.agnus.restore_sprite_enable_history(history);
    }

    /// Denise's BPLCON writes still on their way to the shifters, for the
    /// runtime envelope: the scroll in use, and the word being finished.
    #[must_use]
    pub fn denise_shifter_stages(&self) -> (Option<(u16, u8)>, (u8, u8)) {
        let chip = self.denise.ocs.as_inner();
        (chip.held_scroll(), chip.unfinished_word())
    }

    /// Restore those stages. An older save had none in flight.
    pub fn restore_denise_shifter_stages(&mut self, (scroll, word): (Option<(u16, u8)>, (u8, u8))) {
        let chip = self.denise.ocs.as_inner_mut();
        chip.set_held_scroll(scroll);
        chip.set_unfinished_word(word);
    }

    /// What the 8372A and Alice bitplane run logic remembers from earlier
    /// CCKs, packed for the runtime envelope.
    #[must_use]
    pub fn display_gate_delay(&self) -> u8 {
        self.agnus.display_gate_delay()
    }

    /// Restore that state, or take the current settings if a save lacks it.
    ///
    /// # Errors
    ///
    /// Returns an error if the value sets bits that are never saved.
    pub fn restore_display_gate_delay(&mut self, delay: Option<u8>) -> Result<(), String> {
        let vertical = self.agnus.vertical_diw_active();
        self.agnus.restore_display_gate_delay(delay, vertical)
    }

    /// The beam readback held by ERSY, stored in the runtime envelope.
    #[must_use]
    pub fn ersy_beam_readback(&self) -> Option<[u16; 2]> {
        self.agnus.ersy_beam_readback()
    }

    /// Restore held readback or seed an older save from its beam position.
    pub fn restore_ersy_beam_readback(&mut self, readback: Option<[u16; 2]>) {
        self.agnus.restore_ersy_beam_readback(readback);
    }

    /// A Copper jump strobed while Copper DMA was off, stored in the runtime
    /// envelope.
    #[must_use]
    pub fn copper_pending_jump(&self) -> Option<u8> {
        self.copper.pending_jump
    }

    /// Restore a Copper jump strobed while Copper DMA was off.
    ///
    /// # Errors
    ///
    /// Returns the reason when the jump names a list other than 1 or 2.
    pub fn restore_copper_pending_jump(&mut self, jump: Option<u8>) -> Result<(), String> {
        if let Some(list) = jump
            && list != 1
            && list != 2
        {
            return Err(format!("pending Copper jump names list {list}"));
        }
        self.copper.pending_jump = jump;
        Ok(())
    }

    /// Fill the Paula IPL stage of a snapshot saved before the stage was:
    /// that save drove the CPU's pins with Paula's level directly, so the
    /// stage holds that level with no change in flight.
    pub fn settle_paula_ipl_stage(&mut self) {
        self.paula_ipl = PaulaIplStage::settled(self.paula.compute_ipl());
    }
}

impl AmigaEcsSnapshot {
    /// C1 bus-cycle state, which travels outside this struct's serde layout.
    #[must_use]
    pub fn c1_bus_sync(&self) -> common_commodore_amiga::c1_sync::C1BusSync {
        self.c1_bus_sync
    }

    /// Install C1 bus-cycle state read from the runtime envelope.
    pub fn set_c1_bus_sync(&mut self, sync: common_commodore_amiga::c1_sync::C1BusSync) {
        self.c1_bus_sync = sync;
    }

    /// The 68000's prefetch interrupt latch, which travels outside this
    /// struct's serde layout.
    #[must_use]
    pub fn prefetch_interrupt_level(&self) -> Option<u8> {
        self.cpu.as_base().prefetch_interrupt_level()
    }

    /// Install the prefetch interrupt latch read from the runtime envelope.
    ///
    /// # Errors
    /// A level above 7 does not fit the three IPL lines.
    pub fn restore_prefetch_interrupt_level(&mut self, level: Option<u8>) -> Result<(), String> {
        self.cpu
            .as_base_mut()
            .restore_prefetch_interrupt_level(level)
    }

    /// The 68000's interrupt level history, which travels outside this
    /// struct's serde layout.
    #[must_use]
    pub fn interrupt_level_history(
        &self,
    ) -> motorola_68000::interrupt_sample::InterruptLevelHistory {
        self.cpu.as_base().interrupt_level_history()
    }

    /// Install the interrupt level history read from the runtime envelope.
    pub fn restore_interrupt_level_history(
        &mut self,
        history: motorola_68000::interrupt_sample::InterruptLevelHistory,
    ) {
        self.cpu
            .as_base_mut()
            .restore_interrupt_level_history(history);
    }

    /// Paula's IPL output stage, which travels outside this struct's serde
    /// layout.
    #[must_use]
    pub fn paula_ipl_stage(&self) -> PaulaIplStage {
        self.paula_ipl
    }

    /// Install Paula's IPL output stage read from the runtime envelope.
    pub fn set_paula_ipl_stage(&mut self, stage: PaulaIplStage) {
        self.paula_ipl = stage;
    }

    /// Blitter interrupts between Agnus and INTREQ.
    #[must_use]
    pub fn blitter_interrupt_stage(&self) -> BlitterInterruptStage {
        self.blitter_interrupt
    }

    /// Replace the blitter interrupts between Agnus and INTREQ.
    pub fn set_blitter_interrupt_stage(&mut self, stage: BlitterInterruptStage) {
        self.blitter_interrupt = stage;
    }
}

impl AmigaEcsSnapshot {
    /// Whether the saved decoder exposes a fitted RTC.
    #[must_use]
    pub const fn rtc_present(&self) -> bool {
        self.gary.rtc_present()
    }

    /// Repair the legacy A500+ decode flag without replacing clock history.
    pub fn enable_onboard_rtc(&mut self) {
        self.gary.set_rtc_present(true);
    }
}

impl<C: Configuration> EcsCore<C> {
    fn apply_drive_control_from_cia_b(&mut self) {
        let prb = self.cia_b.port_b_output();
        self.drives.update_control(prb);
        // The selected drive drives the CIA-A status lines (HRM
        // Appendix E), so a select change reaches them at once: software
        // reads /DSKRDY straight after each select pulse when it reads a
        // drive's ID.
        self.refresh_cia_a_external_inputs();
    }

    fn refresh_cia_a_external_inputs(&mut self) {
        let mut pra = drive_pra_byte(&self.drives.status());
        // CIA-A PRA fire bits are active-low: PA6 = /FIR0 (controller
        // port 0 — mouse left button), PA7 = /FIR1 (controller port 1).
        if self.port0_left_button_pressed {
            pra &= !(1 << 6);
        }
        if self.port1_left_button_pressed {
            pra &= !(1 << 7);
        }
        self.cia_a.set_external_a(pra);
    }

    /// Build a fixed ECS board with the given Kickstart ROM image
    /// and its stock RAM layout (no expansion).
    #[must_use]
    pub fn new(kickstart: Vec<u8>) -> Self {
        Self::with_ram_config(kickstart, C::DEFAULT_RAM)
    }

    /// Build a fixed ECS board with the given Kickstart ROM image
    /// plus a trapdoor slow-RAM expansion at `$C00000` (common A500
    /// config: 512 KiB). Chip RAM retains the owner stock default. Thin wrapper
    /// around `with_ram_config` for test / integration callers that
    /// don't need a full `RamConfig`.
    #[must_use]
    pub fn with_slow_ram(kickstart: Vec<u8>, slow_ram_bytes: usize) -> Self {
        Self::with_ram_config(
            kickstart,
            RamConfig {
                chip_kb: C::DEFAULT_RAM.chip_kb,
                slow_kb: (slow_ram_bytes / 1024) as u32,
                fast_kb: 0,
            },
        )
    }

    /// Construct this fixed board with an explicit supported RAM layout.
    /// Panics for an unsupported RAM combination.
    #[must_use]
    pub fn with_ram_config(kickstart: Vec<u8>, cfg: RamConfig) -> Self {
        assert!(cfg.is_valid(), "RamConfig out of range: {cfg:?}");
        let memory = Memory::new_with_ram(
            kickstart,
            cfg.chip_kb as usize * 1024,
            cfg.slow_kb as usize * 1024,
        );
        let mut machine = Self::with_memory_config(memory, cfg, true, C::REGION, C::HAS_GAYLE);
        if C::ONBOARD_RTC {
            machine.gary.set_rtc_present(true);
        }
        machine
    }

    /// Fixed registry identity.
    #[must_use]
    pub const fn machine_id(&self) -> &'static str {
        C::MACHINE_ID
    }

    fn with_memory_config(
        memory: Memory,
        cfg: RamConfig,
        slow_ram_decode: bool,
        region: AgnusRegion,
        has_gayle: bool,
    ) -> Self {
        // Autoconfig only supports the eight Zorro-II sizes; other
        // (still-valid) fast_kb values are rounded down to the nearest
        // supported size, dropping the remainder. In practice the
        // preset surface only asks for supported sizes.
        let autoconfig = if cfg.fast_kb == 0 {
            None
        } else {
            let size = Self::zorro_size_for_kib(cfg.fast_kb);
            size.map(AutoconfigBoard::fast_ram)
        };
        let mut cpu = ActiveCpu::M68000(Cpu68000::new());
        let ssp = memory.read_long(0x000000);
        let pc = memory.read_long(0x000004);
        cpu.reset_to(ssp, pc);
        // CIA-A PRA disk-subsystem input pins (per the Amiga HRM's
        // "Disk Subsystem" table — the ROM reads /DSKCHANGE via
        // `btst #2, $BFE001`, confirming these live on CIA-A PRA,
        // not CIA-B). Bits are active-low — 1 = deasserted, 0 = asserted:
        //   PA5 /DSKRDY — reflects drive-ID stream when motor off,
        //                 otherwise motor-at-speed.
        //   PA4 /DSKTRACK0 — low when head is at cylinder 0.
        //   PA3 /DSKPROT — low when disk is write-protected.
        //   PA2 /DSKCHANGE — low when disk changed since last step.
        // The other bits (PA0=OVL output, PA1=/LED output, PA6=FIR0,
        // PA7=FIR1) default high / inactive.
        //
        // Prior to the floppy port we used a static `$EB` constant
        // here. That still matches `drive_pra_byte(drives.status())`
        // on a fresh drive with no disk, so boot reaches the insert-
        // disk screen identically.
        let drives = AmigaFloppyChain::new();
        let mut cia_a = Cia::new();
        cia_a.set_external_a(drive_pra_byte(&drives.status()));
        // Gary decode is model-shaped here, not hard-coded to the
        // A500 path: even machines without installed slow RAM still
        // need the `Cxxxxx` aperture so KS 1.x can detect the
        // mirrored custom-register side effects in absent blocks.
        let mut gary = Gary::new();
        gary.set_slow_ram_present(slow_ram_decode);
        gary.set_rtc_present(cfg.slow_kb > 0);
        gary.set_gayle_present(has_gayle);
        Self {
            _configuration: std::marker::PhantomData,
            cpu,
            cpu_clock: CpuClock::from_ratio(1, 1),
            cpu_domain_phase: CpuDomainPhase::default(),
            c1_bus_sync: common_commodore_amiga::c1_sync::C1BusSync::default(),
            memory,
            drives,
            track_cache: None,
            track_word_cursor: 0,
            track_pacer: 0,
            keyboard: AmigaKeyboard::new(),
            prev_cia_a_spmode: false,
            gary,
            rtc: Msm6242Rtc::new(),
            autoconfig,
            cia_a,
            cia_b: Cia::new(),
            paula: Paula8364::new(),
            joy0_x: 0,
            joy0_y: 0,
            joy1_x: 0,
            joy1_y: 0,
            port0_left_button_pressed: false,
            port1_left_button_pressed: false,
            joystick0: JoystickState::default(),
            joystick1: JoystickState::default(),
            parallel_port: ParallelPort::default(),
            agnus: AgnusEcs::from_ocs(Agnus::new_with_region(region)),
            copper: Copper::new(),
            denise: Denise::new(),
            gayle: has_gayle.then_some(Gayle::new().for_a600()),
            pcmcia: PcmciaSlot::default(),
            tick_count: 0,
            cck_phase: 0,
            // Initialise as `true` because at reset the beam is at
            // vpos=0 (inside the VBL window), so the level signal is
            // already high. A `false` initial value would fake a
            // rising edge on the first tick and spuriously fire VERTB
            // before the first real frame.
            prev_vertb_level: true,
            prev_cia_a_irq: false,
            prev_cia_b_irq: false,
            paula_ipl: PaulaIplStage::settled(0),
            blitter_interrupt: BlitterInterruptStage::default(),
            e_clock_phase: 0,
            cpu_boundaries: VecDeque::new(),
            debug_reg_read_counts: std::collections::HashMap::new(),
            debug_peak_intena: 0,
            debug_intena_writes: 0,
            debug_intena_log: Vec::new(),
            debug_cop1lc_log: Vec::new(),
            debug_cop2lc_log: Vec::new(),
            debug_dsk_log: Vec::new(),
            debug_dmacon_log: Vec::new(),
            debug_blit_starts: 0,
            debug_blit_log: Vec::new(),
            debug_cia_a_cr_log: Vec::new(),
            debug_cia_b_cr_log: Vec::new(),
            debug_copper_move_log: Vec::new(),
            debug_custom_write_log: Vec::new(),
            debug_watch_addr: None,
            debug_memory_watch_writes: Vec::new(),
            debug_watch_writes: Vec::new(),
            debug_rtc_log: Vec::new(),
            debug_bplcon0_log: Vec::new(),
            debug_palette_log: Vec::new(),
            debug_reg_read_log: Vec::new(),
        }
    }

    fn log_rtc_access(&mut self, addr24: u32, is_read: bool, is_word: bool, value: u16) {
        if self.debug_rtc_log.len() >= DEBUG_RTC_LOG_LIMIT {
            return;
        }
        self.debug_rtc_log.push((
            self.tick_count / TICKS_PER_CCK,
            self.cpu.regs.pc,
            addr24,
            is_read,
            is_word,
            value,
        ));
    }

    /// Read-only Agnus access.
    #[must_use]
    pub fn agnus(&self) -> &Agnus {
        &self.agnus
    }

    /// Read-only access to the ECS wrapper and its extension state.
    #[must_use]
    pub const fn agnus_ecs(&self) -> &AgnusEcs {
        &self.agnus
    }

    /// Active video region — PAL or NTSC. Drives runtime frame timing
    /// and is exposed to the runtime layer so query callers and the
    /// `AmigaMachine` impl can ask the machine which region it's
    /// emulating without poking into Agnus directly.
    #[must_use]
    pub fn region(&self) -> AgnusRegion {
        self.agnus.region
    }

    /// Read-only Copper access.
    #[must_use]
    pub fn copper(&self) -> &Copper {
        &self.copper
    }

    /// Let Super Denise draw in runs while nothing looks at the display.
    ///
    /// Turn it off again before reading the framebuffer or Denise's state.
    pub fn set_display_deferral(&mut self, enabled: bool) {
        self.denise.set_blanking_rule(BlankingRule {
            advance: |denise, _, phase, inputs| {
                denise.advance_csync_blanking(phase, inputs.routed_level);
                denise::HorizontalBlanking::from_level(denise.programmed_hblank_active())
            },
            steady: |denise, inputs| {
                denise.csync_blanking_settled()
                    && denise.csync_blanking().output_level == inputs.routed_level
            },
        });
        self.denise.set_deferral(enabled);
    }

    /// Let Super Denise draw on a second thread while [`Self::set_display_deferral`]
    /// is on, where the host has one to spare.
    pub fn set_drawing_thread(&mut self, enabled: bool) {
        self.denise.set_drawing_thread(enabled);
    }

    /// Read-only Denise access.
    #[must_use]
    pub fn denise(&self) -> &Denise {
        &self.denise
    }

    /// Direct read-only access to the ECS Super Denise wrapper and its
    /// enhanced display state.
    #[must_use]
    pub const fn denise_ecs(&self) -> &emu198x_commodore_denise_ecs::DeniseEcs {
        &self.denise.ocs
    }

    /// Attach a raw image to device 0 of an A600's internal IDE bus. Guest
    /// writes, if `writable`, stay in memory.
    ///
    /// # Errors
    ///
    /// Returns the reason when the board has no IDE bus, or `geometry` doesn't
    /// describe `bytes`.
    pub fn attach_ide(
        &mut self,
        bytes: Vec<u8>,
        geometry: IdeGeometry,
        writable: bool,
    ) -> Result<(), String> {
        let gayle = self.gayle.as_mut().ok_or("the board has no IDE bus")?;
        if writable {
            gayle.attach_writable_ide(bytes, geometry)
        } else {
            gayle.attach_read_only_ide(bytes, geometry)
        }
        .map_err(|err| err.to_string())
    }

    /// Whether an IDE drive is attached.
    #[must_use]
    pub fn has_ide(&self) -> bool {
        self.gayle.as_ref().is_some_and(Gayle::has_ide)
    }

    /// Export committed bytes from a writable image with no write in flight.
    #[must_use]
    pub fn export_writable_ide(&self) -> Option<&[u8]> {
        self.gayle.as_ref()?.export_writable_ide()
    }

    /// Capture the IDE transport and media independently of the board snapshot.
    #[must_use]
    pub fn ide_snapshot(&self) -> Option<GayleIdeState> {
        self.gayle.as_ref()?.ide_state()
    }

    /// Restore the IDE transport and media after restoring the board registers.
    ///
    /// # Errors
    ///
    /// Returns the reason when the board has no IDE bus or the state is invalid.
    pub fn restore_ide_snapshot(&mut self, state: GayleIdeState) -> Result<(), String> {
        self.gayle
            .as_mut()
            .ok_or("the board has no IDE bus")?
            .restore_ide_state(Some(state))
            .map_err(|_| "invalid Gayle IDE state".into())
    }

    /// Move a mounted drive to a freshly rebuilt board, resetting its task file.
    pub fn remount_ide_from(&mut self, previous: &mut Self) {
        if previous.has_ide()
            && let (Some(gayle), Some(old)) = (self.gayle.as_mut(), previous.gayle.as_mut())
        {
            std::mem::swap(gayle, old);
            gayle.reset();
        }
    }

    /// Put a card in an A600's PCMCIA slot, returning any card it replaces.
    /// Gayle sees it arrive, and can interrupt, on the next tick.
    ///
    /// # Errors
    ///
    /// Gives the card back when the board has no slot.
    pub fn insert_pcmcia_card(&mut self, card: SlotCard) -> Result<Option<SlotCard>, SlotCard> {
        if C::HAS_GAYLE {
            Ok(self.pcmcia.insert(card))
        } else {
            Err(card)
        }
    }

    /// Put a RAM card in an A600's PCMCIA slot, where a save will hold it.
    ///
    /// # Errors
    ///
    /// Gives the card back when the board has no slot.
    pub fn insert_ram_card(&mut self, card: RamCard) -> Result<Option<SlotCard>, RamCard> {
        if C::HAS_GAYLE {
            Ok(self.pcmcia.insert_ram(card))
        } else {
            Err(card)
        }
    }

    /// The RAM card in the PCMCIA slot.
    #[must_use]
    pub fn ram_card(&self) -> Option<&RamCard> {
        self.pcmcia.ram_card()
    }

    /// Put a CompactFlash card in an A600's PCMCIA slot, where a save will hold
    /// it.
    ///
    /// # Errors
    ///
    /// Gives the card back when the board has no slot.
    pub fn insert_compact_flash(
        &mut self,
        card: CompactFlashCard,
    ) -> Result<Option<SlotCard>, Box<CompactFlashCard>> {
        if C::HAS_GAYLE {
            Ok(self.pcmcia.insert_compact_flash(card))
        } else {
            Err(Box::new(card))
        }
    }

    /// The CompactFlash card in the PCMCIA slot.
    #[must_use]
    pub fn compact_flash(&self) -> Option<&CompactFlashCard> {
        self.pcmcia.compact_flash()
    }

    /// Take the card out of the PCMCIA slot.
    pub fn remove_pcmcia_card(&mut self) -> Option<SlotCard> {
        self.pcmcia.remove()
    }

    /// Move a card to a freshly rebuilt board, as if its power had been cycled.
    pub fn remount_pcmcia_from(&mut self, previous: &mut Self) {
        if let Some(gayle) = self.gayle.as_mut() {
            self.pcmcia.power_cycle_from(&mut previous.pcmcia, gayle);
        }
    }

    /// Keep the card of the board that a loaded save replaces.
    pub fn keep_pcmcia_card_from(&mut self, previous: &mut Self) {
        self.pcmcia.keep_card_from(&mut previous.pcmcia);
    }

    /// The slot as a save holds it, beyond the board snapshot's Gayle
    /// registers. `None` when those are enough.
    #[must_use]
    pub fn save_pcmcia_slot(&self) -> Option<PcmciaSlotSave> {
        self.pcmcia.save(self.gayle.as_ref()?)
    }

    /// Restore the slot state after restoring the board registers.
    ///
    /// # Errors
    ///
    /// Returns the reason when the board has no slot.
    pub fn restore_pcmcia_slot(&mut self, save: PcmciaSlotSave) -> Result<(), String> {
        let gayle = self.gayle.as_mut().ok_or("the board has no PCMCIA slot")?;
        self.pcmcia.restore(gayle, Some(save));
        Ok(())
    }

    /// Whether the PCMCIA slot answers a CPU access to `addr`.
    fn pcmcia_answers(&self, addr: u32) -> bool {
        self.pcmcia.has_card()
            && self.gayle.as_ref().is_some_and(|gayle| {
                let fast_ram = self.autoconfig_fast_ram_read_byte(addr).is_some();
                self.pcmcia.answers(gayle, addr, fast_ram)
            })
    }

    /// The PCMCIA slot's windows at `$600000-$A5FFFF`, when a card has them.
    fn dispatch_pcmcia(&mut self, tx: &BusTransaction) -> Option<BusResponse> {
        if !self.pcmcia_answers(tx.addr) {
            return None;
        }
        let gayle = self.gayle.as_mut()?;
        Some(self.pcmcia.access(gayle, tx))
    }

    /// Read-only memory access (for tests inspecting OVL state etc.).
    #[must_use]
    pub fn memory(&self) -> &Memory {
        &self.memory
    }

    /// Read-only CIA-A access.
    #[must_use]
    pub fn cia_a(&self) -> &Cia {
        &self.cia_a
    }

    /// Mutable CIA-A access. Counterpart to `cia_b_mut` — for tests
    /// driving input-pin-level behaviour (e.g. `receive_serial_byte`
    /// for the keyboard path). Not used by the runtime tick loop.
    pub fn cia_a_mut(&mut self) -> &mut Cia {
        &mut self.cia_a
    }

    /// Read-only CIA-B access.
    #[must_use]
    pub fn cia_b(&self) -> &Cia {
        &self.cia_b
    }

    /// Side-effect-free state of the board's battery-backed clock.
    #[must_use]
    pub fn rtc_diagnostic_snapshot(&self) -> Msm6242RtcDiagnosticSnapshot {
        self.rtc.diagnostic_snapshot()
    }

    /// Side-effect-free Gayle state for A600 board configurations.
    ///
    /// Returns `None` for A500+ configurations, where no Gayle component is
    /// installed and its bus window remains unclaimed.
    #[must_use]
    pub fn gayle_diagnostic_snapshot(&self) -> Option<GayleDiagnosticSnapshot> {
        self.gayle.as_ref().map(Gayle::diagnostic_snapshot)
    }

    /// Mutable CIA-B access. Only for tests/integrations that need to
    /// drive input pins the machine itself doesn't yet wire — currently
    /// the floppy index pulse via `flag_falling_edge()`. Runtime code
    /// must not reach across this boundary.
    pub fn cia_b_mut(&mut self) -> &mut Cia {
        &mut self.cia_b
    }

    /// Convenience: CIA-A PRA byte (the latched data register).
    #[must_use]
    pub fn cia_a_pra(&self) -> u8 {
        self.cia_a.port_a_latch()
    }

    /// Convenience: CIA-A DDRA byte.
    #[must_use]
    pub fn cia_a_ddra(&self) -> u8 {
        self.cia_a.ddr_a()
    }

    /// Convenience: current INTENA value (from Paula).
    #[must_use]
    pub fn intena(&self) -> u16 {
        self.paula.intena()
    }

    /// Convenience: current INTREQ value (from Paula).
    #[must_use]
    pub fn intreq(&self) -> u16 {
        self.paula.intreq()
    }

    /// Convenience: current DMACON value.
    #[must_use]
    pub fn dmacon(&self) -> u16 {
        self.agnus.dmacon
    }

    /// Convenience: current ADKCON value (from Paula).
    #[must_use]
    pub fn adkcon(&self) -> u16 {
        self.paula.adkcon()
    }

    /// Read-only Paula access.
    #[must_use]
    pub fn paula(&self) -> &Paula8364 {
        &self.paula
    }

    /// Mutable Paula access for tests / integrations that need to
    /// drive input pins the machine itself doesn't yet wire — currently
    /// `flag_falling_edge` via CIA-B. Runtime code must not reach
    /// across this boundary.
    pub fn paula_mut(&mut self) -> &mut Paula8364 {
        &mut self.paula
    }

    /// Current host-side Paula audio controls.
    #[must_use]
    pub const fn audio_controls(&self) -> AudioControls {
        self.paula.audio_controls()
    }

    /// Replace all host-side Paula audio controls.
    pub fn set_audio_controls(&mut self, controls: AudioControls) {
        self.paula.set_audio_controls(controls);
    }

    /// Enable or disable one Paula channel in the host mixer.
    pub fn set_audio_channel_enabled(&mut self, channel: PaulaChannel, enabled: bool) {
        self.paula.set_audio_channel_enabled(channel, enabled);
    }

    /// Set one Paula channel's host mixer gain.
    pub fn set_audio_channel_gain(&mut self, channel: PaulaChannel, gain: f32) {
        self.paula.set_audio_channel_gain(channel, gain);
    }

    /// Read-only DF0 drive access.
    #[must_use]
    pub fn drive(&self) -> &AmigaFloppyDrive {
        self.drives.df0()
    }

    /// Read-only access to every drive position, DF0 to DF3.
    #[must_use]
    pub fn drives(&self) -> &AmigaFloppyChain {
        &self.drives
    }

    /// Fit an empty drive at `unit` (1 to 3). Kickstart counts drives by
    /// reading their IDs at reset, so a drive fitted after boot is seen
    /// from the next reset. Returns `false` for a unit beyond DF3.
    pub fn fit_drive(&mut self, unit: usize) -> bool {
        let fitted = self.drives.fit(unit);
        self.refresh_cia_a_external_inputs();
        fitted
    }

    /// Canonical DF0 mount. `change_pending = true` leaves `/DSKCHANGE`
    /// pending (a "newly inserted" disk); `false` acknowledges it ("disk
    /// ready"). `writable = false` mounts read-only — an archive that
    /// reports `/DSKPROT` and rejects a SAVE (#97). The three `insert_adf*`
    /// helpers are thin presets over this.
    pub fn mount_adf(&mut self, adf: Adf, change_pending: bool, writable: bool) {
        self.mount_adf_in(0, adf, change_pending, writable);
    }

    /// Mount an ADF in the drive at `unit`, fitting that drive if the
    /// position is empty. Flags as for [`Self::mount_adf`]. Returns
    /// `false`, mounting nothing, for a unit beyond DF3.
    pub fn mount_adf_in(
        &mut self,
        unit: usize,
        adf: Adf,
        change_pending: bool,
        writable: bool,
    ) -> bool {
        if !self.drives.fit(unit) {
            return false;
        }
        let Some(drive) = self.drives.drive_mut(unit) else {
            return false;
        };
        drive.insert_disk_writable(adf, writable);
        if !change_pending {
            drive.acknowledge_disk_change();
        }
        self.track_cache = None;
        self.refresh_cia_a_external_inputs();
        true
    }

    /// Reconnect snapshot-owned DF0 media without generating a physical
    /// insertion event or invalidating the restored encoded-track stream.
    pub fn reattach_adf(&mut self, adf: Adf, writable: bool) {
        self.reattach_adf_in(0, adf, writable);
    }

    /// Reconnect snapshot-owned media to the drive at `unit`, as
    /// [`Self::reattach_adf`] does for DF0. Returns `false` when no drive
    /// is fitted there.
    pub fn reattach_adf_in(&mut self, unit: usize, adf: Adf, writable: bool) -> bool {
        let Some(drive) = self.drives.drive_mut(unit) else {
            return false;
        };
        drive.reattach_disk_writable(adf, writable);
        true
    }

    /// Insert an ADF into DF0, writable, acknowledging the change so
    /// Kickstart sees "disk ready" rather than "newly inserted".
    pub fn insert_adf(&mut self, adf: Adf) {
        self.mount_adf(adf, false, true);
    }

    /// Insert an ADF into DF0 with an explicit writability (archives
    /// mount read-only), acknowledging the change (#97).
    pub fn insert_adf_writable(&mut self, adf: Adf, writable: bool) {
        self.mount_adf(adf, false, writable);
    }

    /// Insert an ADF into DF0, writable, but leave `/DSKCHANGE` pending
    /// (a "newly inserted" disk still awaiting acknowledgement).
    pub fn insert_adf_with_change_pending(&mut self, adf: Adf) {
        self.mount_adf(adf, true, true);
    }

    /// Eject the disk from DF0.
    pub fn eject_disk(&mut self) {
        self.eject_disk_in(0);
    }

    /// Eject the disk from the drive at `unit`. The drive stays fitted.
    pub fn eject_disk_in(&mut self, unit: usize) {
        if let Some(drive) = self.drives.drive_mut(unit) {
            drive.eject_disk();
        }
        self.track_cache = None;
        self.refresh_cia_a_external_inputs();
    }

    /// Move the emulated mouse in controller port 0. JOY0DAT stores
    /// wrapping 8-bit relative counters; right and down increment.
    pub fn move_mouse_port0(&mut self, dx: i32, dy: i32) {
        self.joy0_x = self.joy0_x.wrapping_add(dx.rem_euclid(256) as u8);
        self.joy0_y = self.joy0_y.wrapping_add(dy.rem_euclid(256) as u8);
    }

    /// Set one emulated mouse button for controller port 0.
    pub fn set_mouse_button_port0(&mut self, button: &str, pressed: bool) {
        match button {
            "left" => {
                self.port0_left_button_pressed = pressed;
                self.refresh_cia_a_external_inputs();
            }
            "right" => self
                .paula
                .set_pot_pin_level(POTGOR_BTN_PORT0_RIGHT, !pressed),
            "middle" => self
                .paula
                .set_pot_pin_level(POTGOR_BTN_PORT0_MIDDLE, !pressed),
            _ => {}
        }
    }

    /// Set one digital joystick control. Ports 0 and 1 are the controller
    /// ports, read through JOY0DAT and JOY1DAT; the mouse is usually in port
    /// 0. Ports 2 and 3 are joysticks 3 and 4 on the parallel port adapter.
    ///
    /// Returns `false` when the control name is unknown, or nothing is fitted
    /// at the port.
    pub fn set_joystick_control(&mut self, port: u8, name: &str, pressed: bool) -> bool {
        match port {
            0 => self.set_port0_joystick_control(name, pressed),
            1 => self.set_port1_joystick_control(name, pressed),
            2 | 3 => {
                let set = self
                    .parallel_port
                    .joysticks_mut()
                    .is_some_and(|adapter| adapter.set_control(port + 1, name, pressed));
                self.refresh_parallel_port_inputs();
                set
            }
            _ => false,
        }
    }

    /// Unplug whatever is in both controller ports, or plug it back in.
    ///
    /// A mouse or joystick pulls its button lines up. With nothing there, a
    /// line the program doesn't drive keeps the charge it last had.
    pub fn set_controller_ports_empty(&mut self, empty: bool) {
        self.paula
            .set_pot_pull_ups(if empty { 0 } else { POTGOR_DAT_ALL });
    }

    /// The charge on the controller ports' button lines, which a saved state
    /// keeps outside [`Self::snapshot_state`].
    #[must_use]
    pub fn pot_charge(&self) -> PotCharge {
        self.paula.pot_charge()
    }

    /// Restore it after [`Self::restore_snapshot_state`].
    pub fn restore_pot_charge(&mut self, charge: PotCharge) {
        self.paula.restore_pot_charge(charge);
    }

    /// Words in flight on the serial port. Paula's saved form leaves it out.
    #[must_use]
    pub fn serial_port(&self) -> SerialPort {
        self.paula.serial_port()
    }

    /// Restore [`Self::serial_port`] on a machine whose state is in place.
    pub fn restore_serial_port(&mut self, port: SerialPort) {
        self.paula.restore_serial_port(port);
    }

    /// Clocks the CPU still owes its instruction's minimum time. The CPU's
    /// saved form leaves it out.
    #[must_use]
    pub const fn cpu_clocks_owed(&self) -> i32 {
        self.cpu.as_base().clocks_owed()
    }

    /// Restore [`Self::cpu_clocks_owed`] on a machine whose state is in place.
    pub const fn restore_cpu_clocks_owed(&mut self, clocks: i32) {
        self.cpu.as_base_mut().restore_clocks_owed(clocks);
    }

    /// Fit or remove the four-player adapter in the parallel port.
    pub fn set_parallel_joysticks(&mut self, fitted: bool) {
        self.change_parallel_port(|port| {
            port.set_joysticks(fitted.then(ParallelJoysticks::default));
        });
    }

    /// The parallel port, and whatever is plugged into it.
    #[must_use]
    pub fn parallel_port(&self) -> &ParallelPort {
        &self.parallel_port
    }

    /// Change what is plugged into the parallel port, or its state, and put
    /// the levels it then drives on the CIAs' pins.
    pub fn change_parallel_port<R>(&mut self, change: impl FnOnce(&mut ParallelPort) -> R) -> R {
        let result = change(&mut self.parallel_port);
        self.refresh_parallel_port_inputs();
        result
    }

    /// The joysticks a saved state keeps outside [`Self::snapshot_state`].
    #[must_use]
    pub fn extra_joysticks(&self) -> ExtraJoysticks {
        ExtraJoysticks {
            control_port_1: self.joystick0.switches(),
            parallel: self.parallel_port.joysticks(),
        }
    }

    /// Restore them after [`Self::restore_snapshot_state`], which holds the
    /// levels they put on the chips.
    pub fn restore_extra_joysticks(&mut self, joysticks: ExtraJoysticks) {
        self.joystick0 = JoystickState::from_switches(joysticks.control_port_1);
        self.change_parallel_port(|port| port.set_joysticks(joysticks.parallel));
    }

    fn refresh_parallel_port_inputs(&mut self) {
        self.cia_a.set_external_b(self.parallel_port.data_lines());
        self.cia_b
            .set_external_a(self.parallel_port.control_lines());
    }

    fn set_port0_joystick_control(&mut self, name: &str, pressed: bool) -> bool {
        if !self.joystick0.set_control(name, pressed) {
            return false;
        }
        self.port0_left_button_pressed = self.joystick0.fire;
        self.joy0_x = (self.joy0_x & 0xFC) | self.joystick0.x_bits();
        self.joy0_y = (self.joy0_y & 0xFC) | self.joystick0.y_bits();
        self.paula
            .set_pot_pin_level(POTGOR_BTN_PORT0_RIGHT, !self.joystick0.button2);
        self.paula
            .set_pot_pin_level(POTGOR_BTN_PORT0_MIDDLE, !self.joystick0.button3);
        self.refresh_cia_a_external_inputs();
        true
    }

    fn set_port1_joystick_control(&mut self, name: &str, pressed: bool) -> bool {
        if !self.joystick1.set_control(name, pressed) {
            return false;
        }
        self.port1_left_button_pressed = self.joystick1.fire;
        self.joy1_x = (self.joy1_x & 0xFC) | self.joystick1.x_bits();
        self.joy1_y = (self.joy1_y & 0xFC) | self.joystick1.y_bits();
        // Second / third fire buttons sit on port 1's POTGOR pot lines
        // (active-low), the same pins the mouse right / middle buttons
        // use. Per vAmiga Joystick::changePotgo: button2 → the RIGHT
        // pin, button3 → the MIDDLE pin.
        self.paula
            .set_pot_pin_level(POTGOR_BTN_PORT1_RIGHT, !self.joystick1.button2);
        self.paula
            .set_pot_pin_level(POTGOR_BTN_PORT1_MIDDLE, !self.joystick1.button3);
        self.refresh_cia_a_external_inputs();
        true
    }

    /// Read-only JOY0DAT (`$DFF00A`, controller port 0 / mouse) — the
    /// raw 16-bit pot-counter register a program reads to sense the
    /// mouse or a joystick plugged into port 0.
    #[must_use]
    pub fn joy0dat(&self) -> u16 {
        joydat(self.joy0_x, self.joy0_y)
    }

    /// Read-only JOY1DAT (`$DFF00C`, controller port 1 / joystick) —
    /// the raw 16-bit pot-counter register. Digital-joystick direction
    /// bits are decoded here exactly as the hardware presents them, so
    /// a headless query sees the same value `Joyx(1)`/`Joyy(1)` would.
    #[must_use]
    pub fn joy1dat(&self) -> u16 {
        joydat(self.joy1_x, self.joy1_y)
    }

    /// Read-only keyboard controller access — useful for tests
    /// inspecting the power-up state or queued key count.
    #[must_use]
    pub fn keyboard(&self) -> &AmigaKeyboard {
        &self.keyboard
    }

    /// Queue a keyboard event for transmission to the host. `pressed`
    /// = true sets the raw keycode (bit 7 clear); `pressed` = false
    /// raises bit 7 to signal key-up. Bytes are rotated + inverted
    /// before they leave via CIA-A SDR.
    pub fn key_event(&mut self, keycode: u8, pressed: bool) {
        self.keyboard.key_event(keycode, pressed);
    }

    /// Read-only Gary access — useful for tests / diagnostics that
    /// want to inspect the chip-select decode.
    #[must_use]
    pub fn gary(&self) -> &Gary {
        &self.gary
    }

    /// Read-only access to the Zorro-II fast-RAM autoconfig board, if
    /// one is present. `None` when the `RamConfig` had `fast_kb == 0`
    /// or the size wasn't one of the supported autoconfig sizes.
    #[must_use]
    pub fn autoconfig(&self) -> Option<&AutoconfigBoard> {
        self.autoconfig.as_ref()
    }

    /// Round an arbitrary fast-RAM size in KiB down to the nearest
    /// Zorro-II board size. `None` for zero or sub-64 KiB requests.
    /// Zorro-II boards come in {64, 128, 256, 512, 1024, 2048, 4096,
    /// 8192} KiB; smaller-than-max requests that fall between tiers
    /// round down (e.g. 1024 + 64 → 1024).
    fn zorro_size_for_kib(kib: u32) -> Option<u32> {
        const TIERS: &[u32] = &[8192, 4096, 2048, 1024, 512, 256, 128, 64];
        TIERS.iter().copied().find(|&t| kib >= t)
    }

    /// Read a word from the autoconfig board's RAM window, if the
    /// board is configured and the address lands inside its assigned
    /// range. Returns `None` otherwise so the caller falls through to
    /// the next handler.
    fn autoconfig_fast_ram_read_word(&self, addr24: u32) -> Option<u16> {
        let board = self.autoconfig.as_ref()?;
        let hi = board.read_ram_byte(addr24)?;
        let lo = board.read_ram_byte(addr24.wrapping_add(1)).unwrap_or(0);
        Some((u16::from(hi) << 8) | u16::from(lo))
    }

    /// Read a byte from the autoconfig board's RAM window, if the
    /// board is configured and the address lands inside its assigned
    /// range. Returns `None` otherwise.
    fn autoconfig_fast_ram_read_byte(&self, addr24: u32) -> Option<u8> {
        self.autoconfig.as_ref()?.read_ram_byte(addr24)
    }

    /// Write a byte to the autoconfig board's RAM window if the
    /// address lands inside its range. Returns `true` when the write
    /// was absorbed by the board, `false` to let the caller continue
    /// with the default handler.
    fn autoconfig_fast_ram_write_byte(&mut self, addr24: u32, val: u8) -> bool {
        let Some(board) = self.autoconfig.as_mut() else {
            return false;
        };
        let Some(base) = board.base() else {
            return false;
        };
        let size = board.ram_size();
        if addr24 < base || addr24 >= base + size {
            return false;
        }
        board.write_ram_byte(addr24, val);
        true
    }

    /// Write a word to the autoconfig board's RAM window if the
    /// address lands inside its range. Returns `true` on absorption.
    fn autoconfig_fast_ram_write_word(&mut self, addr24: u32, val: u16) -> bool {
        if !self.autoconfig_fast_ram_write_byte(addr24, (val >> 8) as u8) {
            return false;
        }
        self.autoconfig_fast_ram_write_byte(addr24.wrapping_add(1), val as u8);
        true
    }

    /// Decode a 24-bit CPU address to its chip select. Convenience
    /// wrapper around `gary.decode(addr)`.
    #[must_use]
    pub fn chip_select(&self, addr: u32) -> ChipSelect {
        self.gary.decode(addr)
    }

    /// Resolve a CPU-visible custom-register offset for `addr24`.
    ///
    /// Besides the normal `$DFFxxx` window, Kickstart 1.x probes
    /// absent A500/A2000 slow-RAM blocks via addresses like
    /// `$C0F09A` / `$C0F01C`. On real hardware those unbacked
    /// addresses alias to the custom-register window; backed slow RAM
    /// must still win and behave like RAM.
    fn custom_offset_for_addr(&self, addr24: u32) -> Option<u16> {
        if (CUSTOM_BASE..CUSTOM_TOP).contains(&addr24) {
            return Some((addr24 - CUSTOM_BASE) as u16 & 0x1FE);
        }
        self.slow_ram_hole_custom_offset(addr24)
    }

    /// The unbacked part of the slow-RAM aperture that answers as the
    /// custom registers. Installed slow RAM masks it completely.
    ///
    /// On a 5719 Gary board, every unbacked address in `$C00000-$D7FFFF`
    /// and `$DE0000-$DFFFFF` reaches register `addr & $1FE`, and
    /// `$D80000-$DDFFFF` does not answer. The vAmigaTS Memory/Rom/mirror
    /// `custC` and `custD` A500 photos and the `customC1`-`customD2` A500+
    /// photos show this. Kickstart 1.x relies on it to find absent slow RAM
    /// through `$C0F09A` / `$C0F01C`. Other boards keep only the `$xxFxxx`
    /// alias.
    fn slow_ram_hole_custom_offset(&self, addr24: u32) -> Option<u16> {
        if self.gary.decode(addr24) != ChipSelect::SlowRam {
            return None;
        }
        let slow_off = addr24.checked_sub(SLOW_RAM_BASE)? as usize;
        if slow_off < self.memory.slow_ram_size() {
            return None;
        }
        let mirrored = if !C::HAS_GAYLE {
            !(GARY_CUSTOM_GAP_BASE..GARY_CUSTOM_GAP_TOP).contains(&addr24)
        } else {
            (addr24 & 0x0000_F000) == 0x0000_F000
        };
        mirrored.then_some((addr24 & 0x1FE) as u16)
    }

    /// Where a memory read at `addr` lands. The 5719 Gary also selects the
    /// Kickstart ROM at `$E00000-$E7FFFF` (NROM in the A500/A2000 Gary
    /// specification), with the same bytes as `$F80000-$FFFFFF`, as the
    /// vAmigaTS `kickmirror1` A500 and A500+ photos show. A fitted extended
    /// ROM keeps its own window.
    fn gary_rom_alias(&self, addr: u32) -> u32 {
        if !C::HAS_GAYLE
            && (GARY_ROM_ALIAS_BASE..GARY_ROM_ALIAS_TOP).contains(&addr)
            && self.gary.decode(addr) == ChipSelect::Unmapped
        {
            addr - GARY_ROM_ALIAS_BASE + KICKSTART_BASE
        } else {
            addr
        }
    }

    /// Push the next rotational MFM word from the drive's encoded track
    /// buffer into Paula's disk FIFO. Re-encodes the track when the
    /// drive head has moved since the last word, or when no cache
    /// exists yet. Cache replacement preserves the spindle's word phase
    /// modulo the new track length. Rotates the cursor back to 0 at end of
    /// track so successive revolutions keep delivering words.
    ///
    /// This advances the rotating stream and DSKBYTR/DSKDATR state only.
    /// Agnus-granted cells independently move queued words to chip RAM.
    ///
    /// A raw track moves one cell at a time instead: see
    /// [`common_commodore_amiga::raw_track`]. Returns the CCKs until the next
    /// word or cell.
    fn feed_next_mfm_word(&mut self) -> u16 {
        let word_interval = self.disk_word_cck_interval();
        let e_clock_hz = self.e_clock_hz();
        let unit = self.drives.dma_unit();
        let drive = self.drives.dma_drive();
        let cyl = drive.cylinder();
        let head = drive.head();
        let need_refresh = match &self.track_cache {
            Some((u, c, h, _)) => *u != unit || *c != cyl || *h != head,
            None => true,
        };
        if need_refresh {
            let Some(bytes) = drive.encode_mfm_track() else {
                self.track_cache = None;
                return word_interval;
            };
            let word_count = bytes.len() / 2;
            self.track_word_cursor = if word_count == 0 {
                0
            } else if drive.may_have_raw_tracks() {
                // Beside raw tracks, every track starts at the index pulse.
                drive.position_in(word_count as u32, e_clock_hz) as usize
            } else {
                self.track_word_cursor % word_count
            };
            self.track_cache = Some((unit, cyl, head, bytes));
        }
        let Some((_, _, _, bytes)) = &self.track_cache else {
            return word_interval;
        };
        let drive = self.drives.dma_drive();
        if let Some(cells) = drive.raw_track_cells() {
            return feed_raw_cell(
                &mut self.track_word_cursor,
                bytes,
                cells,
                drive,
                e_clock_hz,
                &mut self.paula,
            );
        }
        let word_count = bytes.len() / 2;
        if word_count == 0 {
            return word_interval;
        }
        // Wrap the cursor at end-of-track so a DMA transfer that
        // exceeds one revolution gets a second copy of the track's
        // front sectors, just like a real disk rotating continuously.
        // KS 1.3's trackdisk *relies* on this wrap: when it decodes
        // sector N>0 it scans forward `(11 - N) * 1088` bytes from
        // the current sync and expects to find sector 0's sync (the
        // start of the next revolution). Returning $AAAA filler
        // past the end of the track would starve that scan and
        // every sector past sector 0 would decode to garbage, so
        // wrap deliberately.
        if self.track_word_cursor >= word_count {
            self.track_word_cursor = 0;
        }
        let i = self.track_word_cursor * 2;
        let word = (u16::from(bytes[i]) << 8) | u16::from(bytes[i + 1]);
        self.track_word_cursor += 1;

        self.paula.receive_disk_read_word(word);
        word_interval
    }

    /// Drain one rotational write-stream word from Paula's FIFO to the drive.
    fn feed_next_write_word(&mut self) {
        if let Some(write_word) = self.paula.take_disk_write_stream_word() {
            self.drives.dma_drive_mut().note_write_mfm_word(write_word);
            if !self.paula.disk_write_stream_active()
                && self.drives.dma_drive_mut().flush_write_capture() > 0
            {
                self.track_cache = None;
            }
        }
    }

    /// Convenience: current BPLCON0 value.
    #[must_use]
    pub fn bplcon0(&self) -> u16 {
        self.agnus.bplcon0
    }

    /// Convenience: a colour table entry.
    #[must_use]
    pub fn color(&self, idx: usize) -> u16 {
        self.denise.color(idx)
    }

    /// Backdoor for tests: write a word as if the CPU did it.
    pub fn poke_word(&mut self, addr: u32, val: u16) {
        let addr24 = addr & 0xFF_FFFF;
        // Zorro-II autoconfig probe window: base-address assignment
        // and shut-up writes go here. Test harnesses use this path
        // to walk the `expansion.library` probe scan step by step.
        if (AUTOCONFIG_BASE..AUTOCONFIG_TOP).contains(&addr24) {
            if let Some(board) = self.autoconfig.as_mut() {
                board.write_word((addr24 - AUTOCONFIG_BASE) as u16, val);
            }
            return;
        }
        if self
            .dispatch_pcmcia(&BusTransaction {
                addr: addr24,
                is_read: false,
                is_word: true,
                data: val,
            })
            .is_some()
        {
            return;
        }
        // Fast-RAM window for a configured autoconfig board.
        if self.autoconfig_fast_ram_write_word(addr24, val) {
            return;
        }
        if let Some(offset) = self.custom_offset_for_addr(addr24) {
            self.dispatch_custom_write(offset, val);
            return;
        }
        if self.selects_gayle(addr24)
            && let Some(gayle) = self.gayle.as_mut()
        {
            gayle.write_word(addr24, val);
            return;
        }
        match self.gary.decode(addr24) {
            ChipSelect::Rtc => self.rtc.write_word(addr24, val),
            _ => self.memory.write_word(addr24, val),
        }
    }

    /// Dispatch a Copper MOVE before Denise renders the current output tick.
    fn dispatch_copper_write(&mut self, offset: u16, val: u16) {
        if matches!(offset, 0x08E | 0x090 | 0x1E4) {
            self.denise.write_word_before_output_tick(offset, val);
            match offset {
                0x08E => self.agnus.write_diwstrt(val),
                0x090 => self.agnus.write_diwstop(val),
                _ => {
                    self.agnus.write_timing_register(offset, val);
                }
            }
            return;
        }
        if (0x0180..=0x01BE).contains(&offset) && offset.is_multiple_of(2) {
            self.denise.write_word_before_output_tick(offset, val);
            self.record_palette_write(offset, val);
        } else {
            self.dispatch_custom_write(offset, val);
        }
    }

    fn record_palette_write(&mut self, offset: u16, val: u16) {
        // ECS has a real BPLCON3 selector/comparator register. BANK and LOCT
        // remain unused until Lisa, but the live value identifies the write
        // context for diagnostics.
        if (((0x180..=0x1BE).contains(&offset) && offset.is_multiple_of(2))
            || offset == 0x0106
            || offset == 0x010C)
            && self.debug_palette_log.len() < 262144
        {
            let bplcon3 = self.denise.ocs.bplcon3;
            self.debug_palette_log.push((
                self.tick_count / TICKS_PER_CCK,
                self.cpu.regs.pc,
                offset,
                val,
                Some(bplcon3),
            ));
        }
    }

    /// Dispatch a custom-register word write to the right submodule.
    /// Shared between `poke_word` and the CPU bus servicer.
    fn dispatch_custom_write(&mut self, offset: u16, val: u16) {
        if matches!(offset, 0x08E | 0x090 | 0x1E4) {
            self.denise.write_word(offset, val);
        }
        if self.agnus.write_timing_register(offset, val) {
            return;
        }
        let intena_before = self.paula.intena();
        match offset {
            0x080 => {
                self.copper.cop1lc = (self.copper.cop1lc & 0x0000_FFFF) | (u32::from(val) << 16);
                self.debug_cop1lc_log.push((
                    self.tick_count / TICKS_PER_CCK,
                    self.cpu.regs.pc,
                    self.copper.cop1lc,
                ));
            }
            0x082 => {
                self.copper.cop1lc = (self.copper.cop1lc & 0xFFFF_0000) | u32::from(val & 0xFFFE);
                self.debug_cop1lc_log.push((
                    self.tick_count / TICKS_PER_CCK,
                    self.cpu.regs.pc,
                    self.copper.cop1lc,
                ));
            }
            0x084 => {
                self.copper.cop2lc = (self.copper.cop2lc & 0x0000_FFFF) | (u32::from(val) << 16);
                self.debug_cop2lc_log.push((
                    self.tick_count / TICKS_PER_CCK,
                    self.cpu.regs.pc,
                    self.copper.cop2lc,
                ));
            }
            0x086 => {
                self.copper.cop2lc = (self.copper.cop2lc & 0xFFFF_0000) | u32::from(val & 0xFFFE);
                self.debug_cop2lc_log.push((
                    self.tick_count / TICKS_PER_CCK,
                    self.cpu.regs.pc,
                    self.copper.cop2lc,
                ));
            }
            0x088 => {
                let copper_dma = self
                    .agnus
                    .dma_enabled(emu198x_commodore_agnus_ocs::bits::DMACON_COPEN);
                self.copper.strobe_jump(1, copper_dma);
            }
            0x08A => {
                let copper_dma = self
                    .agnus
                    .dma_enabled(emu198x_commodore_agnus_ocs::bits::DMACON_COPEN);
                self.copper.strobe_jump(2, copper_dma);
            }
            0x02E => self.copper.write_copcon(val),
            // VPOSW: "Write vert most signif. bit (and frame flop)" (HRM
            // 1989 register summary), with VPOSR's bit layout, so bit 15
            // sets LOF and the field length follows it (emu198x#2497). The
            // V8 counter bit is not written yet: no test shows when a write
            // to the running counter takes effect.
            0x02A => self.agnus.lof = val & 0x8000 != 0,
            // Paula-owned register space: INTENA / INTREQ / ADKCON.
            0x096 => {
                let before = self.agnus.dmacon;
                self.agnus.write_dmacon(val);
                let after = self.agnus.dmacon;
                self.paula.sync_audio_dma_control(after);
                if before != after {
                    self.debug_dmacon_log.push((
                        self.tick_count / TICKS_PER_CCK,
                        self.cpu.regs.pc,
                        val,
                        before,
                        after,
                    ));
                }
            }
            0x09A => self.paula.write_intena(val),
            0x09C => self.paula.write_intreq(val),
            0x09E => self.paula.write_adkcon(val),
            // Paula-owned audio channel storage ($0A0..=$0DA).
            0x0A0..=0x0DA => {
                if let Some((ch, field)) = paula_decode::audio_register(offset) {
                    self.paula.write_audio(ch, field, val);
                }
            }
            // Paula-owned disk registers.
            0x024 => self.paula.write_dsklen(val),
            0x026 => self.paula.write_dskdat(val),
            0x07E => self.paula.set_dsksync(val),
            // Paula-owned serial registers.
            0x030 => self.paula.write_serdat(val),
            0x032 => self.paula.write_serper(val),
            // Paula-owned POTGO (\$034).
            0x034 => self.paula.write_potgo(val),
            // Denise JOYTEST ($036): writes the upper six bits of all
            // four mouse counters; low two bits remain live switch
            // state on real hardware, so leave them untouched.
            0x036 => {
                self.joy0_x = (self.joy0_x & 0x03) | ((val as u8) & 0xFC);
                self.joy0_y = (self.joy0_y & 0x03) | (((val >> 8) as u8) & 0xFC);
                self.joy1_x = (self.joy1_x & 0x03) | ((val as u8) & 0xFC);
                self.joy1_y = (self.joy1_y & 0x03) | (((val >> 8) as u8) & 0xFC);
            }
            // ECS-only blitter extension registers — intercept BEFORE
            // the legacy $040..=$074 catchall so the OCS Agnus's
            // "drop $05A..=$05E silently" fallback doesn't swallow
            // these. KS 2.x / 3.x uses BLTCON0L for cheap LF-only
            // updates and BLTSIZV/BLTSIZH for the bulk of text + icon
            // blits; without these handlers WB content never renders.
            0x05A => {
                self.agnus.write_bltcon0l(val);
            }
            0x05C => {
                self.agnus.write_bltsizv(val);
            }
            0x05E => {
                // BLTSIZH starts the ECS large blit; `write_bltsizh`
                // arms the incremental scheduler. Each granted CCK then
                // consumes a startup outcome or one DMA operation in the
                // tick loop (#31) instead of completing here.
                self.agnus.write_bltsizh(val);
                self.debug_blit_starts += 1;
                self.debug_blit_log.push((
                    self.tick_count / TICKS_PER_CCK,
                    self.cpu.regs.pc,
                    self.agnus.bltcon0,
                    self.agnus.bltcon1,
                    self.agnus.blt_apt,
                    self.agnus.blt_bpt,
                    self.agnus.blt_cpt,
                    self.agnus.blt_dpt,
                    self.agnus.bltsize,
                ));
            }
            // Agnus-owned blitter registers. BLTSIZE ($058) arms the
            // incremental scheduler via `start_blit`; each granted CCK
            // consumes a startup outcome or one DMA operation in the tick
            // loop (#31). Mid-blit writes land at their normally arbitrated
            // CCK; software must WaitBlit before changing active state.
            0x040..=0x074 => {
                if self.agnus.write_blitter_register(offset, val) && offset == 0x058 {
                    self.debug_blit_starts += 1;
                    self.debug_blit_log.push((
                        self.tick_count / TICKS_PER_CCK,
                        self.cpu.regs.pc,
                        self.agnus.bltcon0,
                        self.agnus.bltcon1,
                        self.agnus.blt_apt,
                        self.agnus.blt_bpt,
                        self.agnus.blt_cpt,
                        self.agnus.blt_dpt,
                        self.agnus.bltsize,
                    ));
                }
            }
            // Agnus-owned bitplane + display-window + DSK pointer.
            0x020 => self.agnus.write_dsk_pointer(true, val),
            0x022 => self.agnus.write_dsk_pointer(false, val),
            0x028 => self.agnus.write_refptr(val),
            0x08E => self.agnus.write_diwstrt(val),
            0x090 => self.agnus.write_diwstop(val),
            0x092 => self.agnus.write_ddfstrt(val),
            0x094 => self.agnus.write_ddfstop(val),
            0x100 => {
                self.agnus.write_bplcon0(val);
                // The register mirror is immediate; the ECSENA copy used by
                // programmable blanking crosses Denise's normal output stages.
                self.denise.write_word(offset, val);
                if self.debug_bplcon0_log.len() < 8192 {
                    self.debug_bplcon0_log.push((
                        self.tick_count / TICKS_PER_CCK,
                        self.cpu.regs.pc,
                        val,
                    ));
                }
            }
            0x108 => self.agnus.write_bpl1mod(val),
            0x10A => self.agnus.write_bpl2mod(val),
            0x0E0..=0x0F6 => {
                let plane_idx = ((offset - 0x0E0) / 4) as usize;
                let high = (offset & 2) == 0;
                self.agnus.write_bpl_pointer(plane_idx, high, val);
            }
            // Agnus-owned sprite pointers SPR0PTH..SPR7PTL at $120..=$13E.
            // Per HRM 4-4, pointer low-word write commits the pair.
            0x120..=0x13E => {
                let sprite = ((offset - 0x120) / 4) as usize;
                let high = (offset & 2) == 0;
                self.agnus.write_sprite_pointer_reg(sprite, high, val);
            }
            // Direct (CPU/copper) writes to SPRxPOS ($140+8n) / SPRxCTL
            // ($142+8n) must update Agnus's VSTART/VSTOP comparators, not
            // just Denise — otherwise a DMA sprite positioned by direct
            // register writes (Blitz `ShowSprite`, whose chip-RAM control
            // words stay zero) never activates. Mirrors vAmiga, where
            // every SPRxPOS/CTL write pokes both Agnus and Denise (#455).
            0x140..=0x17F => {
                let channel = ((offset - 0x140) / 8) as usize;
                match offset & 0x7 {
                    0 => self.agnus.poke_sprite_pos(channel, val),
                    2 => self.agnus.poke_sprite_ctl(channel, val),
                    _ => {} // SPRxDATA / SPRxDATB are Denise-only.
                }
                self.denise.write_word(offset, val);
            }
            _ => self.denise.write_word(offset, val),
        }
        if matches!(offset, 0x020 | 0x022 | 0x024 | 0x026 | 0x07E) {
            self.debug_dsk_log.push((
                self.tick_count / TICKS_PER_CCK,
                self.cpu.regs.pc,
                offset,
                val,
            ));
        }
        self.record_palette_write(offset, val);
        if offset == 0x09A {
            self.debug_intena_writes += 1;
            let intena_after = self.paula.intena();
            if intena_after > self.debug_peak_intena {
                self.debug_peak_intena = intena_after;
            }
            if intena_after != intena_before {
                self.debug_intena_log.push((
                    self.tick_count / TICKS_PER_CCK,
                    self.cpu.regs.pc,
                    val,
                    intena_before,
                    intena_after,
                ));
            }
        }
    }

    /// Backdoor for tests: write a byte as if the CPU did it.
    pub fn poke_byte(&mut self, addr: u32, val: u8) {
        if self
            .dispatch_pcmcia(&BusTransaction {
                addr: addr & 0xFF_FFFF,
                is_read: false,
                is_word: false,
                data: u16::from(val),
            })
            .is_some()
        {
            return;
        }
        if let Some(reg) = cia::decode_cia_a(addr) {
            self.cia_a.write(reg, val);
            self.memory.set_overlay(self.cia_a.ovl());
        } else if let Some(reg) = cia::decode_cia_b(addr) {
            self.cia_b.write(reg, val);
            if matches!(reg, 0x01 | 0x03) {
                self.apply_drive_control_from_cia_b();
            }
        } else if let Some(offset) = self.custom_offset_for_addr(addr & 0xFF_FFFF) {
            // Custom registers are word-only; a byte write lands in both
            // halves, as on the CPU bus path.
            let word = u16::from(val) << 8 | u16::from(val);
            self.dispatch_custom_write(offset, word);
        } else if self.selects_gayle(addr & 0xFF_FFFF)
            && let Some(gayle) = self.gayle.as_mut()
        {
            gayle.write(addr & 0xFF_FFFF, val);
        } else if self.gary.decode(addr) == ChipSelect::Rtc {
            self.rtc.write_byte(addr, val);
        } else {
            self.memory.write_byte(addr, val);
        }
    }

    /// Shared MC68000-compatible CPU state (read-only — mutating outside the
    /// tick loop breaks invariants).
    #[must_use]
    pub fn cpu(&self) -> &Cpu68000 {
        self.cpu.as_base()
    }

    /// Runtime-selected processor, including its concrete model identity.
    #[must_use]
    pub const fn active_cpu(&self) -> &ActiveCpu {
        &self.cpu
    }

    /// Exact active-CPU clock conversion, including serialized phase.
    #[must_use]
    pub const fn cpu_clock(&self) -> CpuClock {
        self.cpu_clock
    }

    /// VPOSR and VHPOSR as the installed processor's read sees them.
    ///
    /// A stock 68000 reads them in the DRAM half of its cell, when the
    /// counters already hold the next count.
    fn beam_readback(&self) -> [u16; 2] {
        let stock = common_commodore_amiga::c1_sync::stock_c1_processor(
            self.cpu_base(),
            false,
            self.cpu_clock,
        );
        self.agnus.beam_readback(u16::from(stock))
    }

    /// Whether persisted partial CPU-domain progress is compatible with the
    /// configured CPU clock.
    #[must_use]
    pub fn cpu_domain_phase_is_coherent(&self) -> bool {
        self.cpu_domain_phase
            .snapshot_is_coherent(self.cpu_clock, self.tick_count)
            && self.c1_bus_sync.coherent_with(self.cpu_base())
    }

    /// Drain instruction boundaries retained since the previous observation.
    ///
    /// The queue is bounded and diagnostic-only; draining it does not change
    /// emulated machine state.
    pub fn drain_cpu_boundaries(&mut self) -> std::collections::vec_deque::Drain<'_, CpuBoundary> {
        self.cpu_boundaries.drain(..)
    }

    /// Total Amiga system ticks (master/4, the lores pixel rate) elapsed
    /// since construction. The stock MC68000 clock domain is 1:1 with
    /// this counter.
    #[must_use]
    pub fn tick_count(&self) -> u64 {
        self.tick_count
    }

    /// Total Agnus CCKs (colour clocks, master/8) elapsed since
    /// construction. Derived from `tick_count` — 2 ticks per CCK.
    /// Useful for comparing timestamps against HRM beam-coordinate
    /// register values.
    #[must_use]
    pub fn cck_count(&self) -> u64 {
        self.tick_count / TICKS_PER_CCK
    }

    /// Side-effect-free board scheduler and CPU-domain state.
    #[must_use]
    pub fn scheduler_diagnostic_snapshot(&self) -> AmigaSchedulerDiagnosticSnapshot {
        AmigaSchedulerDiagnosticSnapshot {
            tick_count: self.tick_count,
            cck_count: self.cck_count(),
            cck_phase: self.cck_phase,
            e_clock_phase: self.e_clock_phase,
            prev_vertb_level: self.prev_vertb_level,
            prev_cia_a_irq: self.prev_cia_a_irq,
            prev_cia_b_irq: self.prev_cia_b_irq,
            prev_cia_a_spmode: self.prev_cia_a_spmode,
            cpu_clock_numerator: self.cpu_clock.numerator(),
            cpu_clock_denominator: self.cpu_clock.denominator(),
            cpu_clock_phase: self.cpu_clock.phase(),
            cpu_clock_maximum_edges_per_tick: self.cpu_clock.maximum_edges_per_tick(),
            cpu_domain_idle: self.cpu_domain_phase.is_idle(),
            cpu_domain_edges_remaining: self.cpu_domain_phase.edges_remaining(),
            cpu_domain_motherboard_slot_pending: self.cpu_domain_phase.motherboard_slot_pending(),
            cpu_domain_coherent: self.cpu_domain_phase_is_coherent(),
            pending_cpu_boundaries: self.cpu_boundaries.iter().copied().collect(),
            pending_cpu_boundary_capacity: AMIGA_CPU_BOUNDARY_QUEUE_CAPACITY,
        }
    }

    /// Side-effect-free encoded-track cache and delivery-pacer state.
    #[must_use]
    pub fn track_stream_diagnostic_snapshot(&self) -> AmigaTrackStreamDiagnosticSnapshot {
        let (cache_cylinder, cache_head, cache_bytes) = self
            .track_cache
            .as_ref()
            .map_or((None, None, 0), |(_, cylinder, head, bytes)| {
                (Some(*cylinder), Some(*head), bytes.len())
            });
        let (word_cursor, word_interval_ccks) = match self.drives.dma_drive().raw_track_cells() {
            Some(cells) => raw_track_words(self.track_word_cursor, cells, self.e_clock_hz()),
            None => (self.track_word_cursor, self.disk_word_cck_interval()),
        };
        AmigaTrackStreamDiagnosticSnapshot {
            cache_present: self.track_cache.is_some(),
            cache_cylinder,
            cache_head,
            cache_bytes,
            word_count: cache_bytes / 2,
            word_cursor,
            pacer_ccks: self.track_pacer,
            word_interval_ccks,
        }
    }

    /// Side-effect-free controller-port counters and host input latches.
    #[must_use]
    pub fn input_diagnostic_snapshot(&self) -> AmigaInputDiagnosticSnapshot {
        AmigaInputDiagnosticSnapshot {
            joy0_x: self.joy0_x,
            joy0_y: self.joy0_y,
            joy0dat: joydat(self.joy0_x, self.joy0_y),
            joy1_x: self.joy1_x,
            joy1_y: self.joy1_y,
            joy1dat: joydat(self.joy1_x, self.joy1_y),
            port0_primary_button_pressed: self.port0_left_button_pressed,
            port1_primary_button_pressed: self.port1_left_button_pressed,
            joystick1_up: self.joystick1.up,
            joystick1_down: self.joystick1.down,
            joystick1_left: self.joystick1.left,
            joystick1_right: self.joystick1.right,
            joystick1_fire: self.joystick1.fire,
            joystick1_button2: self.joystick1.button2,
            joystick1_button3: self.joystick1.button3,
        }
    }

    /// Read a word at the given 24-bit address — peeks state without
    /// side effects (does NOT clear ICR etc). For inspecting state
    /// during tests; not equivalent to a CPU bus cycle.
    #[must_use]
    pub fn read_word(&self, addr: u32) -> u16 {
        self.peek_bus_word(addr & 0xFF_FFFF)
    }

    /// Read a word as if the CPU did the bus cycle. Side-effecting:
    /// CIA-A ICR reads clear ICR; future read-side-effect registers
    /// behave like the CPU sees them.
    pub fn cpu_read_word(&mut self, addr: u32) -> u16 {
        let addr24 = addr & 0xFF_FFFF;
        if let Some(reg) = cia::decode_cia_a(addr24) {
            return u16::from(self.cia_a.read(reg));
        }
        if let Some(reg) = cia::decode_cia_b(addr24) {
            return u16::from(self.cia_b.read(reg));
        }
        self.bus_read_word(addr24)
    }

    /// Read a longword (big-endian) at the given 24-bit address.
    #[must_use]
    pub fn read_long(&self, addr: u32) -> u32 {
        let hi = self.peek_bus_word(addr & 0xFF_FFFF);
        let lo = self.peek_bus_word(addr.wrapping_add(2) & 0xFF_FFFF);
        (u32::from(hi) << 16) | u32::from(lo)
    }

    fn bus_read_word(&self, addr24: u32) -> u16 {
        self.inspect_bus_word(addr24, true)
    }

    fn peek_bus_word(&self, addr24: u32) -> u16 {
        self.inspect_bus_word(addr24, false)
    }

    fn inspect_bus_word(&self, addr24: u32, drive_memory_bus: bool) -> u16 {
        if let Some(reg) = cia::decode_cia_a(addr24) {
            return u16::from(self.cia_a.peek(reg));
        }
        if let Some(reg) = cia::decode_cia_b(addr24) {
            return u16::from(self.cia_b.peek(reg));
        }
        if self.selects_gayle(addr24)
            && let Some(gayle) = self.gayle.as_ref()
        {
            return gayle.peek_bus_word(addr24);
        }
        if self.pcmcia_answers(addr24)
            && let Some(gayle) = self.gayle.as_ref()
        {
            return self.pcmcia.peek_word(gayle, addr24);
        }
        // Zorro-II autoconfig probe window.
        if (AUTOCONFIG_BASE..AUTOCONFIG_TOP).contains(&addr24) {
            if let Some(board) = &self.autoconfig {
                return board.read_word((addr24 - AUTOCONFIG_BASE) as u16);
            }
            return 0xFFFF;
        }
        // Fast-RAM window served by a configured autoconfig board.
        if let Some(val) = self.autoconfig_fast_ram_read_word(addr24) {
            return val;
        }
        if self.gary.decode(addr24) == ChipSelect::Rtc {
            return self.rtc.read_word(addr24);
        }
        if let Some(offset) = self.custom_offset_for_addr(addr24) {
            return match offset {
                0x002 => self.agnus.dmaconr(),
                0x004 => self.agnus.beam_readback(0)[0],
                0x006 => self.agnus.beam_readback(0)[1],
                0x00A => joydat(self.joy0_x, self.joy0_y),
                0x00C => joydat(self.joy1_x, self.joy1_y),
                // CLXDAT — debug peek, non-clearing (the real CPU read
                // clears on read via `dispatch_custom_register`).
                0x00E => self.denise.peek_clxdat(),
                // Paula-owned read-side registers.
                0x01C => self.paula.intena(),
                0x01E => self.paula.intreq(),
                0x010 => self.paula.adkcon(),
                0x01A => self.paula.peek_dskbytr(self.agnus.dmacon),
                0x018 => self.paula.peek_serdatr(),
                // Paula POT read registers (read-only).
                0x012 => self.paula.pot0dat(),
                0x014 => self.paula.pot1dat(),
                0x016 => self.paula.peek_potgor(),
                0x0A0..=0x0DA => paula_decode::audio_register(offset)
                    .map(|(ch, f)| self.paula.read_audio(ch, f))
                    .unwrap_or(0xFFFF),
                _ => 0xFFFF,
            };
        }
        let addr24 = self.gary_rom_alias(addr24);
        if drive_memory_bus {
            self.memory.read_word(addr24)
        } else {
            self.memory.peek_word(addr24)
        }
    }

    /// Read a chip-RAM byte directly, ignoring the OVL overlay.
    #[must_use]
    pub fn read_chip_ram_byte(&self, addr: u32) -> u8 {
        self.memory.read_chip_ram_byte(addr)
    }

    /// Tick one primary period — master/4 = 68000 CPU clock = lores
    /// pixel rate (7.09 MHz PAL). This is the finest granularity in
    /// the machine; everything coarser (CCK, CIA E-clock, 68000 bus
    /// cycle) derives from it.
    ///
    /// Two ticks make one Agnus CCK, so chip-side events that the HRM
    /// describes at CCK granularity (beam advance, copper fetch slot,
    /// bitplane fetch, shift-register reload) fire on alternate ticks
    /// (`cck_phase == 0`). Per-tick events (CPU clock, lores pixel
    /// output, CIA E-clock divisor, CPU bus service) fire every tick.
    /// One machine tick. The per-CCK body is the shared
    /// [`AmigaDriver::tick`]; this inherent method delegates so the many
    /// existing `EcsCore::<C>::tick` callers (tests, the `AmigaMachine` impl,
    /// MCP) keep working unchanged.
    pub fn tick(&mut self) {
        <Self as AmigaDriver>::tick(self);
    }

    /// Advance either to the next active-CPU instruction boundary or through
    /// one complete Amiga system tick when no boundary is crossed.
    #[must_use]
    pub fn advance_to_cpu_boundary(&mut self) -> bool {
        <Self as AmigaDriver>::advance_to_cpu_boundary(self)
    }

    /// The CIAs (Amiga Hardware Reference Manual, appendix F). CIA-A drives
    /// data bits 7-0 and CIA-B bits 15-8, so a byte read takes the CIA on
    /// its lane and a word read both halves. A lane no selected CIA drives
    /// floats; on the 68000 WinUAE gives it the prefetch word, as here. The
    /// 68000 puts a written byte on both lanes, so each selected CIA takes
    /// it; a word write gives CIA-B the high byte and CIA-A the low.
    fn dispatch_cias(&mut self, tx: &BusTransaction) -> Option<BusResponse> {
        let select = cia::decode_cia_select(tx.addr, self.cia_decoder())?;
        let reg = select.reg;
        if tx.is_read {
            let floating = self.cpu_base().irc;
            let high = |amiga: &mut Self| {
                if select.b {
                    amiga.cia_b.read(reg)
                } else {
                    (floating >> 8) as u8
                }
            };
            let low = |amiga: &mut Self| {
                if select.a {
                    if reg == cia::PRB {
                        amiga.parallel_port.port_b_accessed();
                    }
                    amiga.cia_a.read(reg)
                } else {
                    floating as u8
                }
            };
            return Some(if tx.is_word {
                let hi = high(self);
                let lo = low(self);
                BusResponse::Word((u16::from(hi) << 8) | u16::from(lo))
            } else if tx.addr & 1 == 1 {
                BusResponse::Byte(low(self))
            } else {
                BusResponse::Byte(high(self))
            });
        }
        let (high_byte, low_byte) = if tx.is_word {
            ((tx.data >> 8) as u8, tx.data as u8)
        } else {
            (tx.data as u8, tx.data as u8)
        };
        if select.b {
            self.debug_cia_b_cr_log.push((
                self.tick_count / TICKS_PER_CCK,
                self.cpu.regs.pc,
                reg,
                high_byte,
            ));
            self.cia_b.write(reg, high_byte);
            if matches!(reg, 0x01 | 0x03) {
                self.apply_drive_control_from_cia_b();
            }
        }
        if select.a {
            self.debug_cia_a_cr_log.push((
                self.tick_count / TICKS_PER_CCK,
                self.cpu.regs.pc,
                reg,
                low_byte,
            ));
            self.cia_a.write(reg, low_byte);
            self.memory.set_overlay(self.cia_a.ovl());
            if reg == cia::PRB {
                self.parallel_port.port_b_accessed();
            }
        }
        Some(BusResponse::WriteAck)
    }

    /// Gayle's registers, and its identification port at `$DE1000`. Every real
    /// Gayle identifies itself. Here one does only with a drive, or a card in
    /// the slot, so that a machine with neither still boots as it always has.
    fn selects_gayle(&self, addr: u32) -> bool {
        (0x00DA_0000..0x00DC_0000).contains(&addr)
            || (addr == AGA_GAYLE_ID_PORT && (self.has_ide() || self.pcmcia.has_card()))
    }

    /// A600 Gayle gate-array window at `$DA0000-$DBFFFF`.
    ///
    /// IDE task-file registers at `$DA0000-$DA3FFF` and the four Gayle control
    /// registers at `$DA8000-$DABFFF`, as on the A1200. A500+ configurations
    /// return `None` without claiming the address.
    fn dispatch_gayle(&mut self, tx: &BusTransaction) -> Option<BusResponse> {
        if !self.selects_gayle(tx.addr) {
            return None;
        }
        let gayle = self.gayle.as_mut()?;
        Some(if tx.is_read {
            if tx.is_word {
                BusResponse::Word(gayle.read_bus_word(tx.addr))
            } else {
                BusResponse::Byte(gayle.read_bus(tx.addr))
            }
        } else {
            if tx.is_word {
                gayle.write_word(tx.addr, tx.data);
            } else {
                gayle.write(tx.addr, tx.data as u8);
            }
            BusResponse::WriteAck
        })
    }

    /// Old-address battery-backed RTC at `$DC0000-$DC003F`. Word
    /// accesses route through `read_word` / `write_word`; byte
    /// accesses through `read_byte` / `write_byte`. Either path logs
    /// the access for the `amiga.debug.rtc` query surface.
    fn dispatch_rtc(&mut self, tx: &BusTransaction) -> Option<BusResponse> {
        if self.gary.decode(tx.addr) != ChipSelect::Rtc {
            return None;
        }
        Some(if tx.is_read {
            let val = if tx.is_word {
                self.rtc.read_word(tx.addr)
            } else {
                u16::from(self.rtc.read_byte(tx.addr))
            };
            self.log_rtc_access(tx.addr, true, tx.is_word, val);
            if tx.is_word {
                BusResponse::Word(val)
            } else {
                BusResponse::Byte(val as u8)
            }
        } else {
            self.log_rtc_access(tx.addr, false, tx.is_word, tx.data);
            if tx.is_word {
                self.rtc.write_word(tx.addr, tx.data);
            } else {
                self.rtc.write_byte(tx.addr, tx.data as u8);
            }
            BusResponse::WriteAck
        })
    }

    /// Zorro-II autoconfig probe window `$E80000-$E8007F`. The board
    /// drives every nibble on D15-D12, so byte writes at even
    /// addresses deliver their data via the high byte — mirror it
    /// into the high half before handing the word to the board.
    fn dispatch_autoconfig(&mut self, tx: &BusTransaction) -> Option<BusResponse> {
        if !(AUTOCONFIG_BASE..AUTOCONFIG_TOP).contains(&tx.addr) {
            return None;
        }
        let offset = (tx.addr - AUTOCONFIG_BASE) as u16;
        Some(if tx.is_read {
            let val = self
                .autoconfig
                .as_ref()
                .map_or(0xFFFF, |b| b.read_word(offset));
            BusResponse::Word(val)
        } else {
            if let Some(board) = self.autoconfig.as_mut() {
                let written = if tx.is_word {
                    tx.data
                } else if tx.addr & 1 == 0 {
                    (tx.data & 0xFF) << 8
                } else {
                    tx.data & 0xFF
                };
                board.write_word(offset, written);
            }
            BusResponse::WriteAck
        })
    }

    /// Fast-RAM window served by the configured autoconfig board.
    /// Checked before custom-register / memory dispatch so writes
    /// land in the board's backing store.
    fn dispatch_fast_ram(&mut self, tx: &BusTransaction) -> Option<BusResponse> {
        if tx.is_read {
            let word = self.autoconfig_fast_ram_read_word(tx.addr)?;
            if tx.is_word {
                Some(BusResponse::Word(word))
            } else {
                let byte = self.autoconfig_fast_ram_read_byte(tx.addr).unwrap_or(0);
                Some(BusResponse::Byte(byte))
            }
        } else {
            let absorbed = if tx.is_word {
                self.autoconfig_fast_ram_write_word(tx.addr, tx.data)
            } else {
                self.autoconfig_fast_ram_write_byte(tx.addr, tx.data as u8)
            };
            absorbed.then_some(BusResponse::WriteAck)
        }
    }

    /// Custom-register space (`$DFF000-$DFFFFE`) dispatches to the
    /// chipset module. DSKBYTR has a read side-effect; everything
    /// else is pure-read or routed via `dispatch_custom_write`.
    fn dispatch_custom_register(&mut self, tx: &BusTransaction) -> Option<BusResponse> {
        let offset = self.custom_offset_for_addr(tx.addr)?;
        Some(if tx.is_read {
            *self.debug_reg_read_counts.entry(offset).or_insert(0) += 1;
            let val = match offset {
                0x004 => self.beam_readback()[0],
                0x006 => self.beam_readback()[1],
                0x00A => joydat(self.joy0_x, self.joy0_y),
                0x00C => joydat(self.joy1_x, self.joy1_y),
                // CLXDAT — latched sprite/playfield collisions, cleared on read.
                0x00E => self.denise.read_clxdat(),
                0x01C => self.paula.intena(),
                0x01E => self.paula.intreq(),
                0x010 => self.paula.adkcon(),
                0x01A => self.paula.read_dskbytr(self.agnus.dmacon),
                0x018 => self.paula.read_serdatr(),
                0x012 => self.paula.pot0dat(),
                0x014 => self.paula.pot1dat(),
                0x016 => self.paula.peek_potgor(),
                0x002 => self.agnus.dmaconr(),
                // DENISEID at $07C. ECS Denise 8373 returns `$FFFC`,
                // distinguishing it from OCS Denise ($FFFF open bus)
                // and AGA Lisa ($FFF8). KS 2.x reads this during chip
                // discovery to decide whether the ECS-feature code
                // paths (BPLCON3 BRDRBLNK / KILLEHB, programmable
                // sync) are available.
                0x07C => self.denise.deniseid(),
                // Every other register is write-only or absent. The read
                // still selects it, and it takes whatever the data bus holds:
                // "Reading a write-only register will trash the register"
                // (Amiga Hardware Reference Manual, 1989). Photographs of an
                // A500 show that to be the word last moved on the chip bus,
                // which for a program in chip or slow RAM is usually its own
                // prefetch (vAmigaTS CPU/Timing MOVE1W).
                _ => {
                    let bus = self.memory.last_bus_value();
                    self.dispatch_custom_write(offset, bus);
                    bus
                }
            };
            if self.debug_reg_read_log.len() < 262144 {
                self.debug_reg_read_log.push((
                    self.tick_count / TICKS_PER_CCK,
                    self.cpu.regs.pc,
                    offset,
                    val,
                ));
            }
            BusResponse::Word(val)
        } else {
            if self.debug_custom_write_log.len() < 1_048_576 {
                self.debug_custom_write_log.push((
                    self.tick_count / TICKS_PER_CCK,
                    self.cpu.regs.pc,
                    tx.addr,
                    offset,
                    tx.data,
                    tx.is_word,
                ));
            }
            // A 68000 byte write drives the byte on both halves of the data
            // bus, and the custom registers take the whole word: `move.b`
            // writes the byte into both halves (vAmigaTS byteacc1 on an A500;
            // the project's own notes on the vAmigaTS hardware photos,
            // unpublished). Chip RAM honours the
            // byte strobes, so this applies to custom registers only.
            let data = if tx.is_word {
                tx.data
            } else {
                let byte = tx.data & 0x00FF;
                byte << 8 | byte
            };
            self.dispatch_custom_write(offset, data);
            BusResponse::WriteAck
        })
    }

    /// Memory fallback: chip RAM (with OVL gating reads to ROM), slow
    /// RAM, ROM, and unmapped reads (floating bus) all live here.
    /// Writes go through the watch-range diagnostic before landing.
    fn dispatch_memory(&mut self, tx: &BusTransaction) -> BusResponse {
        if tx.is_read {
            let addr = self.gary_rom_alias(tx.addr);
            if tx.is_word {
                BusResponse::Word(self.memory.read_word(addr))
            } else {
                BusResponse::Byte(self.memory.read_byte(addr))
            }
        } else {
            self.record_memory_watch_write(
                AmigaMemoryWriteSource::Cpu,
                tx.addr,
                tx.data,
                tx.is_word,
            );
            if tx.is_word {
                self.memory.write_word(tx.addr, tx.data);
            } else {
                self.memory.write_byte(tx.addr, tx.data as u8);
            }
            BusResponse::WriteAck
        }
    }

    fn record_memory_watch_write(
        &mut self,
        source: AmigaMemoryWriteSource,
        addr: u32,
        data: u16,
        is_word: bool,
    ) {
        if let Some((lo, len)) = self.debug_watch_addr {
            let hi = lo.wrapping_add(len);
            let access_len = if is_word { 2u32 } else { 1 };
            let access_hi = addr.wrapping_add(access_len);
            if addr < hi && access_hi > lo {
                let record = AmigaMemoryWriteRecord {
                    cck: self.tick_count / TICKS_PER_CCK,
                    pc: self.cpu.regs.pc,
                    addr,
                    value: data,
                    is_word,
                    source,
                };
                self.debug_memory_watch_writes.push(record);
                if source == AmigaMemoryWriteSource::Cpu {
                    self.debug_watch_writes
                        .push((record.cck, record.pc, addr, data, is_word));
                }
            }
        }
    }

    /// Build a persistable snapshot of the live machine state.
    ///
    /// Diagnostic logs (`debug_*` fields) are intentionally excluded —
    /// they are observability, not state. The inserted disk is also
    /// excluded; the runtime envelope is responsible for re-inserting
    /// disk media on restore.
    #[must_use]
    pub fn snapshot_state(&self) -> AmigaEcsSnapshot {
        AmigaEcsSnapshot {
            cpu: self.cpu.clone(),
            cpu_clock: self.cpu_clock,
            cpu_domain_phase: self.cpu_domain_phase,
            c1_bus_sync: self.c1_bus_sync,
            memory: self.memory.clone(),
            drives: self.drives.clone(),
            track_cache: self.track_cache.clone(),
            track_word_cursor: self.track_word_cursor,
            track_pacer: self.track_pacer,
            keyboard: self.keyboard.clone(),
            prev_cia_a_spmode: self.prev_cia_a_spmode,
            gary: self.gary.clone(),
            rtc: self.rtc.snapshot_state(),
            autoconfig: self.autoconfig.clone(),
            cia_a: self.cia_a.clone(),
            cia_b: self.cia_b.clone(),
            paula: self.paula.clone(),
            joy0_x: self.joy0_x,
            joy0_y: self.joy0_y,
            joy1_x: self.joy1_x,
            joy1_y: self.joy1_y,
            port0_left_button_pressed: self.port0_left_button_pressed,
            port1_left_button_pressed: self.port1_left_button_pressed,
            joystick1: self.joystick1,
            agnus: self.agnus.clone(),
            copper: self.copper.clone(),
            denise: self.denise.clone(),
            gayle: self.gayle.as_ref().map(Gayle::register_state),
            tick_count: self.tick_count,
            cck_phase: self.cck_phase,
            prev_vertb_level: self.prev_vertb_level,
            prev_cia_a_irq: self.prev_cia_a_irq,
            prev_cia_b_irq: self.prev_cia_b_irq,
            e_clock_phase: self.e_clock_phase,
            paula_ipl: self.paula_ipl,
            blitter_interrupt: self.blitter_interrupt,
        }
    }

    /// Restore machine state from a snapshot. Diagnostic logs are
    /// cleared (snapshots do not preserve observability state). Disk
    /// media is not restored here — re-mount via `insert_disk` after
    /// restore.
    pub fn restore_snapshot_state(&mut self, snap: AmigaEcsSnapshot) -> Result<(), String> {
        if snap.agnus.region != C::REGION
            || snap.gayle.is_some() != C::HAS_GAYLE
            || snap.gary.gayle_present() != C::HAS_GAYLE
        {
            return Err("snapshot does not match fixed ECS region/Gayle fitting".into());
        }
        if C::ONBOARD_RTC && !snap.gary.rtc_present() {
            return Err("A500+ onboard RTC must be present".into());
        }
        self.cpu = snap.cpu;
        self.cpu_clock = snap.cpu_clock;
        self.cpu_domain_phase = snap.cpu_domain_phase;
        self.c1_bus_sync = snap.c1_bus_sync;
        self.memory = snap.memory;
        self.drives = snap.drives;
        self.track_cache = snap.track_cache;
        self.track_word_cursor = snap.track_word_cursor;
        self.track_pacer = snap.track_pacer;
        self.keyboard = snap.keyboard;
        self.prev_cia_a_spmode = snap.prev_cia_a_spmode;
        self.gary = snap.gary;
        self.rtc = snap.rtc;
        self.autoconfig = snap.autoconfig;
        self.cia_a = snap.cia_a;
        self.cia_b = snap.cia_b;
        self.paula = snap.paula;
        self.joy0_x = snap.joy0_x;
        self.joy0_y = snap.joy0_y;
        self.joy1_x = snap.joy1_x;
        self.joy1_y = snap.joy1_y;
        self.port0_left_button_pressed = snap.port0_left_button_pressed;
        self.port1_left_button_pressed = snap.port1_left_button_pressed;
        self.joystick1 = snap.joystick1;
        self.agnus = snap.agnus;
        self.copper = snap.copper;
        self.denise = snap.denise;
        self.gayle = snap
            .gayle
            .map(|registers| Gayle::from_register_state(registers).for_a600());
        if let Some(gayle) = self.gayle.as_mut() {
            self.pcmcia.restore(gayle, None);
        }
        self.tick_count = snap.tick_count;
        self.cck_phase = snap.cck_phase;
        self.prev_vertb_level = snap.prev_vertb_level;
        self.prev_cia_a_irq = snap.prev_cia_a_irq;
        self.prev_cia_b_irq = snap.prev_cia_b_irq;
        self.e_clock_phase = snap.e_clock_phase;
        self.paula_ipl = snap.paula_ipl;
        self.blitter_interrupt = snap.blitter_interrupt;

        self.debug_reg_read_counts.clear();
        self.debug_peak_intena = 0;
        self.debug_intena_writes = 0;
        self.debug_intena_log.clear();
        self.debug_cop1lc_log.clear();
        self.debug_cop2lc_log.clear();
        self.debug_dsk_log.clear();
        self.debug_dmacon_log.clear();
        self.debug_blit_starts = 0;
        self.debug_blit_log.clear();
        self.debug_cia_a_cr_log.clear();
        self.debug_cia_b_cr_log.clear();
        self.debug_copper_move_log.clear();
        self.debug_custom_write_log.clear();
        self.debug_watch_addr = None;
        self.debug_memory_watch_writes.clear();
        self.debug_watch_writes.clear();
        self.debug_rtc_log.clear();
        self.debug_bplcon0_log.clear();
        self.debug_palette_log.clear();
        self.debug_reg_read_log.clear();
        self.cpu_boundaries.clear();
        Ok(())
    }
}

// The shared per-CCK driver (#34). Common Agnus state is exposed
// through base-typed accessors, while behavior that ECS overrides
// resolves through concrete helpers before coercion. The optional Gayle arm
// is active only for A600 board configurations; the stock MC68000 is held
// through ActiveCpu.
impl<C: Configuration> AmigaDriver for EcsCore<C> {
    fn agnus(&self) -> &Agnus {
        &self.agnus
    }
    fn agnus_mut(&mut self) -> &mut Agnus {
        &mut self.agnus
    }
    fn copper(&self) -> &Copper {
        &self.copper
    }
    fn copper_mut(&mut self) -> &mut Copper {
        &mut self.copper
    }
    fn paula(&self) -> &Paula8364 {
        &self.paula
    }
    fn paula_mut(&mut self) -> &mut Paula8364 {
        &mut self.paula
    }
    fn cia_decoder(&self) -> cia::CiaDecoder {
        if self.pcmcia_answers(PCMCIA_ATTR_START) {
            cia::CiaDecoder::GayleWithCard
        } else if self.gayle.is_some() {
            cia::CiaDecoder::Gayle
        } else {
            cia::CiaDecoder::Gary
        }
    }

    fn cia_a(&self) -> &Cia {
        &self.cia_a
    }
    fn cia_a_mut(&mut self) -> &mut Cia {
        &mut self.cia_a
    }
    fn cia_b(&self) -> &Cia {
        &self.cia_b
    }
    fn cia_b_mut(&mut self) -> &mut Cia {
        &mut self.cia_b
    }
    fn drives(&self) -> &AmigaFloppyChain {
        &self.drives
    }
    fn drives_mut(&mut self) -> &mut AmigaFloppyChain {
        &mut self.drives
    }
    fn keyboard_mut(&mut self) -> &mut AmigaKeyboard {
        &mut self.keyboard
    }
    fn memory(&self) -> &Memory {
        &self.memory
    }
    fn cpu_custom_register_offset(&self, addr24: u32) -> Option<u16> {
        self.custom_offset_for_addr(addr24)
    }
    fn cpu_board_uses_chip_bus(&self, addr24: u32) -> bool {
        // The A500 Plus retains the 5719 Gary's BANK6 slowdown. The A600's
        // Gayle has its own address decode.
        !C::HAS_GAYLE && (SLOW_RAM_BASE..CUSTOM_TOP).contains(&addr24)
    }
    fn memory_mut(&mut self) -> &mut Memory {
        &mut self.memory
    }
    fn rtc_mut(&mut self) -> &mut Msm6242Rtc {
        &mut self.rtc
    }
    fn cpu_base(&self) -> &motorola_68000::Cpu68000 {
        self.cpu.as_base()
    }
    fn cpu_base_mut(&mut self) -> &mut motorola_68000::Cpu68000 {
        self.cpu.as_base_mut()
    }
    fn cpu_clock_mut(&mut self) -> &mut CpuClock {
        &mut self.cpu_clock
    }
    fn cpu_domain_phase(&self) -> &CpuDomainPhase {
        &self.cpu_domain_phase
    }
    fn cpu_domain_phase_mut(&mut self) -> &mut CpuDomainPhase {
        &mut self.cpu_domain_phase
    }
    fn c1_bus_sync(&self) -> &common_commodore_amiga::c1_sync::C1BusSync {
        &self.c1_bus_sync
    }
    fn c1_bus_sync_mut(&mut self) -> &mut common_commodore_amiga::c1_sync::C1BusSync {
        &mut self.c1_bus_sync
    }

    /// Apply the reset the CPU's `RESET` instruction drives onto `/RST`.
    ///
    /// The 1989 *Amiga Hardware Reference Manual*'s pin tables give Agnus,
    /// Fat Agnus and Paula a reset input, and the 8520 CIAs have one; Denise
    /// has none. The same manual says `RESET` "works much like external
    /// reset or power on": memory disappears and the ROM appears at 0
    /// again. That comes from CIA-A: its reset makes port A an input, `OVL`
    /// floats high and the overlay returns. Agnus's reset stops all DMA
    /// (`DMACON` clear), and Paula's clears its interrupt enables and
    /// requests and `ADKCON`. Only Paula's registers are cleared, not the
    /// whole chip model, so the host's audio settings and the controller
    /// pins survive.
    fn reset_external_devices_from_cpu(&mut self) {
        self.cia_a.reset();
        self.cia_b.reset();
        self.memory.set_overlay(self.cia_a.ovl());
        self.apply_drive_control_from_cia_b();
        self.change_parallel_port(ParallelPort::reset);
        self.agnus.write_dmacon(0x7FFF);
        self.paula.write_intena(0x7FFF);
        self.paula.write_intreq(0x7FFF);
        self.paula.write_adkcon(0x7FFF);
        if let Some(gayle) = self.gayle.as_mut() {
            self.pcmcia.reset_gayle(gayle);
        }
        if let Some(board) = self.autoconfig.as_mut() {
            board.reset();
        }
    }

    fn vertical_count(&self) -> u16 {
        self.agnus.vertical_count().0
    }

    fn copper_wrap_cell_available(&self) -> bool {
        self.agnus.copper_wrap_cell_available()
    }

    fn copper_tick_cck(
        &mut self,
        vpos: u16,
        hpos: u16,
        copper_slot_granted: bool,
        blitter_busy: bool,
    ) -> Option<(u16, u16)> {
        debug_assert_eq!(hpos, self.agnus.hpos);
        let comparator_hp = self.agnus.copper_comparator_hpos();
        self.copper.tick_cck(
            &self.memory,
            vpos,
            comparator_hp,
            copper_slot_granted,
            blitter_busy,
        )
    }

    fn blitter_dma_step(&mut self, progress_granted: bool) -> BlitterCckOutcome {
        let mut bus = WatchingChipRamBus::new(&mut self.memory);
        let outcome = self.agnus.tick_blitter_cck(progress_granted, &mut bus);
        let write = bus.take_write();
        if let Some((addr, value)) = write {
            self.record_memory_watch_write(AmigaMemoryWriteSource::Blitter, addr, value, true);
        }
        outcome
    }

    fn service_blitter_dma(
        &mut self,
        transfer: emu198x_commodore_agnus_ocs::DmaTransfer,
    ) -> BlitterCckOutcome {
        let mut bus = WatchingChipRamBus::new(&mut self.memory);
        let outcome = self.agnus.service_blitter_dma(transfer, &mut bus);
        let write = bus.take_write();
        if let Some((addr, value)) = write {
            self.record_memory_watch_write(AmigaMemoryWriteSource::Blitter, addr, value, true);
        }
        outcome
    }

    fn generate_display_dma(&mut self) {
        self.agnus.generate_display_dma();
    }

    fn service_addressed_sprite_dma(&mut self, transfer: emu198x_commodore_agnus_ocs::DmaTransfer) {
        let (emu198x_commodore_agnus_ocs::DmaTransferTarget::Display { reservation, .. }
        | emu198x_commodore_agnus_ocs::DmaTransferTarget::DisplayRefresh {
            reservation, ..
        }) = transfer.target
        else {
            panic!("non-display descriptor reached sprite adapter");
        };
        let emu198x_commodore_agnus_ocs::DisplayDmaChannel::Sprite {
            channel,
            second_word,
            control: _,
        } = reservation.channel
        else {
            panic!("non-sprite display descriptor reached sprite adapter");
        };
        let width = self.agnus.spr_fetch_width();
        let memory = &self.memory;
        let (is_control, value) = self
            .agnus
            .service_retained_sprite_dma(transfer, width, |addr| memory.read_chip_ram_word(addr));
        let channel = usize::from(channel);
        if is_control {
            let reg = 0x140 + (channel as u16) * 8 + if second_word { 2 } else { 0 };
            self.denise.write_word(reg, value as u16);
        } else if second_word {
            self.denise.change_chip(
                |denise, channel, value| denise.write_sprite_datb_wide(channel, value),
                channel,
                value,
            );
        } else {
            self.denise.change_chip(
                |denise, channel, value| denise.write_sprite_data_wide(channel, value),
                channel,
                value,
            );
        }
    }

    fn record_disk_dma_memory_write(&mut self, addr: u32, value: u16) {
        self.record_memory_watch_write(AmigaMemoryWriteSource::DiskDma, addr, value, true);
    }

    fn audio_tick_cck(&mut self, dmacon: u16, slot: Option<u8>) {
        let memory = &self.memory;
        self.paula
            .finish_audio_cck(dmacon, slot, |addr| memory.read_chip_ram_byte(addr));
    }

    fn service_sprite_dma(&mut self, channel: u8, second_word: bool) {
        let width = self.agnus.spr_fetch_width();
        let memory = &self.memory;
        let fetched =
            self.agnus
                .service_sprite_dma_cyc(channel as usize, second_word, width, |addr| {
                    memory.read_chip_ram_word(addr)
                });
        if let Some((is_control, value)) = fetched {
            let channel = channel as usize;
            if is_control {
                let reg = 0x140 + (channel as u16) * 8 + if second_word { 2 } else { 0 };
                self.denise.write_word(reg, value as u16);
            } else if second_word {
                self.denise.change_chip(
                    |denise, channel, value| denise.write_sprite_datb_wide(channel, value),
                    channel,
                    value,
                );
            } else {
                self.denise.change_chip(
                    |denise, channel, value| denise.write_sprite_data_wide(channel, value),
                    channel,
                    value,
                );
            }
        }
    }

    fn service_denise_timing_strobe(&mut self, strobe: emu198x_commodore_agnus_ocs::DmaStrobe) {
        self.denise.service_timing_strobe(strobe);
    }

    fn denise_tick_with_dma(
        &mut self,
        phase: u8,
        bitplane_dma_fetch_plane: Option<u8>,
        serviced_bitplane: Option<emu198x_commodore_agnus_ocs::DmaTransfer>,
    ) {
        let width_words = self.agnus.bpl_fetch_width();
        let vertical_diw_active = self.agnus.vertical_diw_active();
        let line_ccks = self.agnus.current_line_ccks();
        let routed_blanking =
            self.agnus.programmed_hblank_routed_active() && self.agnus.blanken_enabled();
        if bitplane_dma_fetch_plane.is_none()
            && self.denise.defer_tick(
                phase,
                serviced_bitplane.map(denise::BitplaneDmaInput::Serviced),
                vertical_diw_active,
                BlankingInputs::from_routed_level(routed_blanking),
                &mut self.agnus,
                &self.memory,
                line_ccks,
            )
        {
            return;
        }
        self.denise.settled_chip();
        self.denise
            .ocs
            .advance_csync_blanking(phase, routed_blanking);
        let horizontal_blanking_active = self.denise.ocs.programmed_hblank_active();
        let horizontal_blanking =
            denise::HorizontalBlanking::from_level(horizontal_blanking_active);
        let bitplane_dma_fetch = serviced_bitplane
            .map(denise::BitplaneDmaInput::Serviced)
            .or_else(|| {
                bitplane_dma_fetch_plane.map(|plane| {
                    denise::BitplaneDmaInput::Granted(denise::BitplaneDmaFetch {
                        plane,
                        width_words,
                    })
                })
            });
        assert!(
            serviced_bitplane.is_none() || bitplane_dma_fetch_plane.is_none(),
            "duplicate bitplane memory service"
        );
        self.denise.tick_with_dma_output_signals(
            phase,
            bitplane_dma_fetch,
            denise::DeniseOutputSignals::new(vertical_diw_active, horizontal_blanking),
            &mut self.agnus,
            &self.memory,
            line_ccks,
        );
    }

    fn cck_phase(&self) -> u8 {
        self.cck_phase
    }
    fn set_cck_phase(&mut self, value: u8) {
        self.cck_phase = value;
    }
    fn prev_vertb_level(&self) -> bool {
        self.prev_vertb_level
    }
    fn set_prev_vertb_level(&mut self, value: bool) {
        self.prev_vertb_level = value;
    }
    fn prev_cia_a_spmode(&self) -> bool {
        self.prev_cia_a_spmode
    }
    fn set_prev_cia_a_spmode(&mut self, value: bool) {
        self.prev_cia_a_spmode = value;
    }
    fn prev_cia_a_irq(&self) -> bool {
        self.prev_cia_a_irq
    }
    fn set_prev_cia_a_irq(&mut self, value: bool) {
        self.prev_cia_a_irq = value;
    }
    fn prev_cia_b_irq(&self) -> bool {
        self.prev_cia_b_irq
    }
    fn set_prev_cia_b_irq(&mut self, value: bool) {
        self.prev_cia_b_irq = value;
    }
    fn e_clock_phase(&self) -> u64 {
        self.e_clock_phase
    }
    fn set_e_clock_phase(&mut self, value: u64) {
        self.e_clock_phase = value;
    }
    fn track_pacer(&self) -> u16 {
        self.track_pacer
    }
    fn set_track_pacer(&mut self, value: u16) {
        self.track_pacer = value;
    }
    fn tick_count(&self) -> u64 {
        self.tick_count
    }
    fn set_tick_count(&mut self, value: u64) {
        self.tick_count = value;
    }
    fn push_copper_move_log(&mut self, entry: common_commodore_amiga::driver::CopperMoveLogEntry) {
        self.debug_copper_move_log.push(entry);
    }
    fn record_cpu_boundary(&mut self) {
        if self.cpu_boundaries.len() == AMIGA_CPU_BOUNDARY_QUEUE_CAPACITY {
            self.cpu_boundaries.pop_front();
        }
        self.cpu_boundaries.push_back(CpuBoundary {
            system_tick: self.tick_count,
            instr_start_pc: self.cpu.instr_start_pc,
            sr: self.cpu.regs.sr,
            opcode: self.cpu.ir,
        });
    }

    fn advance_agnus_cck(&mut self) {
        let hpos = self.agnus.hpos;
        self.agnus.tick_cck();
        if self.agnus.hpos < hpos {
            self.paula.end_pot_line();
        }
    }

    fn agnus_bus_plan(&self) -> CckBusPlan {
        self.agnus
            .cck_bus_plan_with_disk_request_mask(self.paula.disk_dma_slot_request_mask())
    }

    fn dispatch_custom_write(&mut self, offset: u16, val: u16) {
        EcsCore::<C>::dispatch_custom_write(self, offset, val);
    }
    fn dispatch_copper_write(&mut self, offset: u16, val: u16) {
        EcsCore::<C>::dispatch_copper_write(self, offset, val);
    }
    fn feed_next_write_word(&mut self) {
        EcsCore::<C>::feed_next_write_word(self);
    }
    fn feed_next_mfm_word(&mut self) -> u16 {
        EcsCore::<C>::feed_next_mfm_word(self)
    }
    fn parallel_port(&self) -> &ParallelPort {
        &self.parallel_port
    }
    fn parallel_port_mut(&mut self) -> &mut ParallelPort {
        &mut self.parallel_port
    }
    fn refresh_cia_a_external_inputs(&mut self) {
        EcsCore::<C>::refresh_cia_a_external_inputs(self);
    }

    fn tick_cpu_with_ipl(&mut self) {
        self.cpu.ipl = self.paula_ipl.output();
        self.cpu.tick();
    }

    fn end_paula_ipl_tick(&mut self) {
        if let Some(gayle) = self.gayle.as_mut() {
            if gayle.has_ide() {
                // The task file completes on a board clock event.
                gayle.service_ide();
            }
            self.pcmcia.service(gayle, &mut self.paula);
        }
        let level = self.paula.compute_ipl();
        self.paula_ipl.end_system_tick(level);
    }

    fn blitter_interrupt_stage_mut(&mut self) -> &mut BlitterInterruptStage {
        &mut self.blitter_interrupt
    }

    fn dispatch_bus(&mut self, tx: &BusTransaction) -> BusResponse {
        self.dispatch_cias(tx)
            .or_else(|| self.dispatch_gayle(tx))
            .or_else(|| self.dispatch_pcmcia(tx))
            .or_else(|| self.dispatch_rtc(tx))
            .or_else(|| self.dispatch_autoconfig(tx))
            .or_else(|| self.dispatch_fast_ram(tx))
            .or_else(|| self.dispatch_custom_register(tx))
            .unwrap_or_else(|| self.dispatch_memory(tx))
    }
}

#[cfg(test)]
mod bus_plan_dispatch_tests {
    use super::*;
    use emu198x_peripheral_commodore_amiga_floppy::DD;
    use emu198x_peripheral_commodore_amiga_floppy::mfm::encode_mfm_track;
    use motorola_68000::CpuModel;
    use motorola_68000::bus::{BusStatus, FunctionCode};
    use motorola_68000::cpu::State;
    use motorola_68000::microcode::MicroOp;

    struct LegacyPal;
    impl Configuration for LegacyPal {
        const REGION: AgnusRegion = AgnusRegion::Pal;
        const HAS_GAYLE: bool = false;
        const MACHINE_ID: &'static str = "test-LegacyPal";
        const DEFAULT_RAM: RamConfig = RamConfig::bare();
    }
    struct LegacyA600Pal;
    impl Configuration for LegacyA600Pal {
        const REGION: AgnusRegion = AgnusRegion::Pal;
        const HAS_GAYLE: bool = true;
        const MACHINE_ID: &'static str = "test-LegacyA600Pal";
        const DEFAULT_RAM: RamConfig = RamConfig::bare();
    }
    struct LegacyA600Ntsc;
    impl Configuration for LegacyA600Ntsc {
        const REGION: AgnusRegion = AgnusRegion::Ntsc;
        const HAS_GAYLE: bool = true;
        const MACHINE_ID: &'static str = "test-LegacyA600Ntsc";
        const DEFAULT_RAM: RamConfig = RamConfig::bare();
    }
    type AmigaEcs = EcsCore<LegacyPal>;

    fn machine() -> AmigaEcs {
        AmigaEcs::new(vec![0; 512 * 1024])
    }

    #[test]
    fn gary_bank6_gap_contends_on_a500_plus() {
        let gary = machine();
        let gayle = a600();
        for addr in [0x00D8_0000, 0x00DD_FFFE] {
            for is_read in [true, false] {
                assert!(gary.cpu_cycle_uses_chip_bus(addr, is_read));
                assert!(!gayle.cpu_cycle_uses_chip_bus(addr, is_read));
            }
        }
    }

    fn a600() -> EcsCore<LegacyA600Pal> {
        EcsCore::<LegacyA600Pal>::with_ram_config(vec![0; 512 * 1024], RamConfig::bare())
    }

    #[test]
    fn copper_and_post_output_color_writes_reach_ecs_without_board_delay() {
        let mut amiga = machine();
        amiga.denise.ocs.set_palette(0, 0x0123);

        amiga.dispatch_copper_write(0x0180, 0x0ABC);
        // Super Denise accepts the early Copper colour at this delivery stage.
        assert_eq!(amiga.denise.color(0), 0x0ABC);
        assert_eq!(
            amiga
                .denise
                .board_pipeline_diagnostic_snapshot()
                .pending_early_writes
                .len(),
            0,
        );
        assert_eq!(
            amiga.debug_palette_log.last().map(|entry| entry.2),
            Some(0x0180)
        );

        amiga.dispatch_custom_write(0x0182, 0x0456);
        assert_eq!(amiga.denise.color(1), 0x0456);
        assert_eq!(
            amiga.debug_palette_log.last().map(|entry| entry.2),
            Some(0x0182)
        );
    }

    #[test]
    fn track_change_preserves_rotational_word_phase() {
        const WORD_PHASE: usize = 173;

        let mut amiga = machine();
        amiga.insert_adf(Adf::from_bytes(vec![0; DD.len()]).expect("valid blank ADF"));
        amiga.feed_next_mfm_word();
        amiga.track_word_cursor = WORD_PHASE;

        // Port B: /DSKSIDE and /DSKSEL0 low, motor off, no step.
        amiga.drives.update_control(0xF3);
        let next_track = amiga.drives.df0().encode_mfm_track().expect("head 1 track");
        let expected_word =
            u16::from_be_bytes([next_track[WORD_PHASE * 2], next_track[WORD_PHASE * 2 + 1]]);

        amiga.feed_next_mfm_word();

        let stream = amiga.track_stream_diagnostic_snapshot();
        assert_eq!(stream.cache_head, Some(1));
        assert_eq!(stream.word_cursor, WORD_PHASE + 1);
        assert_eq!(amiga.paula.dskdatr(), expected_word);
    }

    #[test]
    fn a_select_pulse_reaches_the_status_lines_before_the_next_e_clock() {
        let mut amiga = machine();
        assert!(amiga.fit_drive(1));
        amiga.poke_byte(0x00BF_D300, 0xFF);
        // HRM Appendix E identification: DF1's motor on, then off, then
        // select pulses with /DSKRDY read while selected. Port B is
        // /MTR /SEL3 /SEL2 /SEL1 /SEL0 /SIDE DIR /STEP, all active low
        // but DIR.
        for prb in [0x7F, 0x6F, 0x7F, 0xFF, 0xEF, 0xFF] {
            amiga.poke_byte(0x00BF_D100, prb);
        }
        for _ in 0..32 {
            amiga.poke_byte(0x00BF_D100, 0xEF);
            assert_eq!(
                amiga.cia_a.external_a() & 0x20,
                0,
                "DF1 answers $FFFFFFFF: /DSKRDY low on every selected read"
            );
            amiga.poke_byte(0x00BF_D100, 0xFF);
        }
    }

    #[test]
    fn media_change_invalidates_encoded_track_cache() {
        const WORD_PHASE: usize = 32;

        let mut amiga = machine();
        amiga.insert_adf(Adf::from_bytes(vec![0; DD.len()]).expect("valid blank ADF"));
        amiga.track_word_cursor = WORD_PHASE;
        amiga.feed_next_mfm_word();
        let old_word = amiga.paula.dskdatr();
        assert!(amiga.track_cache.is_some());

        amiga.track_word_cursor = WORD_PHASE;
        amiga.insert_adf(Adf::from_bytes(vec![0xFF; DD.len()]).expect("valid replacement ADF"));
        assert!(amiga.track_cache.is_none());
        assert_eq!(amiga.track_word_cursor, WORD_PHASE);

        let replacement_track = amiga
            .drives
            .df0()
            .encode_mfm_track()
            .expect("replacement track");
        let expected_word = u16::from_be_bytes([
            replacement_track[WORD_PHASE * 2],
            replacement_track[WORD_PHASE * 2 + 1],
        ]);
        assert_ne!(expected_word, old_word);

        amiga.feed_next_mfm_word();
        assert_eq!(amiga.paula.dskdatr(), expected_word);
        assert_eq!(amiga.track_word_cursor, WORD_PHASE + 1);

        amiga.eject_disk();
        assert!(amiga.track_cache.is_none());
        let cursor_after_eject = amiga.track_word_cursor;
        amiga.feed_next_mfm_word();
        assert!(amiga.track_cache.is_none());
        assert_eq!(amiga.track_word_cursor, cursor_after_eject);
        assert_eq!(amiga.paula.dskdatr(), expected_word);
    }

    #[test]
    fn successful_track_write_invalidates_cache_and_preserves_word_phase() {
        let mut amiga = machine();
        amiga.mount_adf(
            Adf::from_bytes(vec![0; DD.len()]).expect("valid blank ADF"),
            false,
            true,
        );
        amiga.feed_next_mfm_word();

        let stale_track = amiga
            .track_cache
            .as_ref()
            .expect("initial read should encode the track")
            .3
            .clone();
        let replacement_data = vec![0xA5; 11 * 512];
        let replacement_track = encode_mfm_track(&replacement_data, 0, 11);
        let word_phase = stale_track
            .as_chunks::<2>()
            .0
            .iter()
            .zip(replacement_track.as_chunks::<2>().0.iter())
            .position(|(old, replacement)| old != replacement)
            .expect("distinct sector data should change the encoded track");
        let stale_word =
            u16::from_be_bytes([stale_track[word_phase * 2], stale_track[word_phase * 2 + 1]]);
        let expected_word = u16::from_be_bytes([
            replacement_track[word_phase * 2],
            replacement_track[word_phase * 2 + 1],
        ]);
        assert_ne!(stale_word, expected_word);
        amiga.track_word_cursor = word_phase;

        let mfm_words: Vec<u16> = replacement_track
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&bytes| u16::from_be_bytes(bytes))
            .collect();
        let dsklen = emu198x_commodore_paula_8364::bits::DSKLEN_DMAEN
            | emu198x_commodore_paula_8364::bits::DSKLEN_WRITE
            | u16::try_from(mfm_words.len()).expect("DD track fits DSKLEN");
        amiga.paula.write_dsklen(dsklen);
        amiga.paula.write_dsklen(dsklen);
        for word in mfm_words {
            assert!(amiga.paula.accept_disk_write_dma_slot(word));
            amiga.feed_next_write_word();
        }

        assert!(amiga.track_cache.is_none());
        assert_eq!(amiga.track_word_cursor, word_phase);
        assert_eq!(
            &amiga.drives.df0().save_adf().expect("disk remains mounted")[..replacement_data.len()],
            replacement_data.as_slice()
        );

        amiga.feed_next_mfm_word();
        assert_eq!(amiga.paula.dskdatr(), expected_word);
        assert_eq!(amiga.track_word_cursor, word_phase + 1);
    }

    #[test]
    fn ecs_blitter_extension_write_does_not_complete_the_active_blit() {
        let mut amiga = machine();
        amiga.poke_word(0x00DF_F058, (2 << 6) | 2);
        assert!(amiga.agnus.blitter_busy);

        amiga.poke_word(0x00DF_F05C, 3);
        assert!(amiga.agnus.blitter_busy);
        assert_eq!(amiga.paula.intreq() & 0x0040, 0);

        amiga.poke_word(0x00DF_F05E, 2);
        assert!(amiga.agnus.blitter_busy);
        assert_eq!(amiga.agnus.blitter_startup_ccks_remaining(), 2);
        assert_eq!(amiga.paula.intreq() & 0x0040, 0);
    }

    #[test]
    fn only_explicit_a600_constructors_install_gayle() {
        let a500_plus = machine();
        let a600_pal = a600();
        let a600_ntsc =
            EcsCore::<LegacyA600Ntsc>::with_ram_config(vec![0; 512 * 1024], RamConfig::bare());

        assert!(a500_plus.gayle_diagnostic_snapshot().is_none());
        assert!(!a500_plus.gary().gayle_present());
        assert!(a600_pal.gayle_diagnostic_snapshot().is_some());
        assert!(a600_pal.gary().gayle_present());
        assert_eq!(a600_pal.region(), AgnusRegion::Pal);
        assert!(a600_ntsc.gayle_diagnostic_snapshot().is_some());
        assert!(a600_ntsc.gary().gayle_present());
        assert_eq!(a600_ntsc.region(), AgnusRegion::Ntsc);
    }

    #[test]
    fn a600_gayle_bus_matches_the_a1200_dispatch_window() {
        let mut a600 = a600();

        let status = a600.dispatch_gayle(&BusTransaction {
            addr: 0x00DA_001C,
            is_read: true,
            is_word: false,
            data: 0,
        });
        assert!(matches!(status, Some(BusResponse::Byte(0x7F))));

        let data = a600.dispatch_gayle(&BusTransaction {
            addr: 0x00DA_0000,
            is_read: true,
            is_word: true,
            data: 0,
        });
        assert!(matches!(data, Some(BusResponse::Word(0xFFFF))));

        let card_status_write = a600.dispatch_gayle(&BusTransaction {
            addr: 0x00DA_8000,
            is_read: false,
            is_word: false,
            data: 0x00A5,
        });
        assert!(matches!(card_status_write, Some(BusResponse::WriteAck)));

        let configuration_write = a600.dispatch_gayle(&BusTransaction {
            addr: 0x00DA_B000,
            is_read: false,
            is_word: true,
            data: 0x123F,
        });
        assert!(matches!(configuration_write, Some(BusResponse::WriteAck)));

        let snapshot = a600
            .gayle_diagnostic_snapshot()
            .expect("the A600 constructor must install Gayle");
        assert_eq!(snapshot.registers.card_status, 0xA5);
        assert_eq!(snapshot.registers.configuration, 0x0F);

        let upper_half_alias = a600.dispatch_gayle(&BusTransaction {
            addr: 0x00DB_0000,
            is_read: true,
            is_word: false,
            data: 0,
        });
        assert!(matches!(upper_half_alias, Some(BusResponse::Byte(0xFF))));

        let outside_window = a600.dispatch_gayle(&BusTransaction {
            addr: 0x00DC_0000,
            is_read: true,
            is_word: false,
            data: 0,
        });
        assert!(outside_window.is_none());

        a600.poke_byte(0x00DA_8000, 0xA5);
        assert_eq!(a600.read_word(0x00DA_8000), 0x00A5);
        assert_eq!(
            a600.gayle_diagnostic_snapshot()
                .expect("A600 should contain Gayle")
                .registers
                .card_status,
            0xA5,
        );
    }

    #[test]
    fn an_a600_drive_answers_interrupts_and_survives_a_rebuild() {
        const READ_SECTOR: u8 = 0x20;
        let sector = IdeGeometry {
            cylinders: 1,
            heads: 1,
            sectors: 1,
        };
        let mut amiga = a600();
        let read = |amiga: &mut EcsCore<LegacyA600Pal>, addr, is_word| {
            amiga.dispatch_gayle(&BusTransaction {
                addr,
                is_read: true,
                is_word,
                data: 0,
            })
        };
        // Gayle identifies itself only once there is a drive.
        assert!(read(&mut amiga, AGA_GAYLE_ID_PORT, false).is_none());
        amiga
            .attach_ide(vec![0x5A; 512], sector, false)
            .expect("an A600 has an IDE bus");
        assert!(read(&mut amiga, AGA_GAYLE_ID_PORT, false).is_some());

        amiga.poke_byte(0x00DA_A000, 0x80);
        amiga.poke_byte(0x00DA_001C, READ_SECTOR);
        amiga.end_paula_ipl_tick();
        assert_eq!(amiga.intreq() & 0x0008, 0x0008);
        assert_eq!(amiga.read_word(0x00DA_0000), 0x5A5A);
        assert!(matches!(
            read(&mut amiga, 0x00DA_0000, true),
            Some(BusResponse::Word(0x5A5A))
        ));

        let mut rebuilt = a600();
        rebuilt.remount_ide_from(&mut amiga);
        assert!(rebuilt.has_ide());
        assert!(!amiga.has_ide());
        assert!(machine().attach_ide(vec![0; 512], sector, false).is_err());
    }

    #[test]
    fn a500_plus_leaves_the_gayle_window_unclaimed() {
        let mut a500_plus = machine();
        let response = a500_plus.dispatch_gayle(&BusTransaction {
            addr: 0x00DA_001C,
            is_read: true,
            is_word: false,
            data: 0,
        });

        assert!(response.is_none());
    }

    #[test]
    fn snapshot_restore_preserves_gayle_presence_and_register_state() {
        let mut source = a600();
        assert!(matches!(
            source.dispatch_gayle(&BusTransaction {
                addr: 0x00DA_8000,
                is_read: false,
                is_word: false,
                data: 0x005A,
            }),
            Some(BusResponse::WriteAck)
        ));
        assert!(matches!(
            source.dispatch_gayle(&BusTransaction {
                addr: 0x00DA_B000,
                is_read: false,
                is_word: false,
                data: 0x000B,
            }),
            Some(BusResponse::WriteAck)
        ));

        let snapshot = source.snapshot_state();
        let mut restored = a600();
        restored
            .restore_snapshot_state(snapshot)
            .expect("matching A600");

        let gayle = restored
            .gayle_diagnostic_snapshot()
            .expect("restoring an A600 snapshot must restore Gayle");
        assert_eq!(gayle.registers.card_status, 0x5A);
        assert_eq!(gayle.registers.configuration, 0x0B);

        let a500_plus_snapshot = machine().snapshot_state();
        assert!(restored.restore_snapshot_state(a500_plus_snapshot).is_err());
        let retained = restored
            .gayle_diagnostic_snapshot()
            .expect("foreign restore cannot remove Gayle");
        assert_eq!(retained.registers, gayle.registers);
    }

    #[test]
    fn cia_b_bus_writes_are_recorded_for_diagnostics() {
        let mut amiga = machine();
        let response = amiga.dispatch_cias(&BusTransaction {
            addr: 0x00BF_D100,
            is_read: false,
            is_word: true,
            data: 0xA500,
        });

        assert!(matches!(response, Some(BusResponse::WriteAck)));
        assert_eq!(amiga.debug_cia_b_cr_log, vec![(0, 0, 1, 0xA5)]);
    }

    #[test]
    fn copper_wait_uses_the_ecs_programmed_horizontal_projection() {
        let mut amiga = machine();
        amiga.agnus.write_htotal(0x00FA);
        amiga.agnus.write_beamcon0(
            emu198x_commodore_agnus_ecs::BEAMCON0_VARBEAMEN
                | emu198x_commodore_agnus_ecs::BEAMCON0_PAL,
        );
        amiga.agnus.hpos = 0x00F8;
        amiga.copper.waiting = true;
        amiga.copper.wait_target = 0x0010;
        amiga.copper.wait_mask = 0x80FE;
        amiga.copper.wait_bfd = true;

        <AmigaEcs as AmigaDriver>::copper_tick_cck(&mut amiga, 0, 0x00F8, false, false);

        assert!(
            amiga.copper.waiting,
            "programmed physical $F8 must wrap to comparator position zero",
        );
    }

    #[test]
    fn programmed_ecs_line_length_drives_denise_wrap_projection() {
        let mut amiga = machine();
        amiga.agnus.write_htotal(229);
        amiga.agnus.write_beamcon0(
            emu198x_commodore_agnus_ecs::BEAMCON0_VARBEAMEN
                | emu198x_commodore_agnus_ecs::BEAMCON0_PAL,
        );
        assert_eq!(amiga.agnus.current_line_ccks(), 230);

        amiga.agnus.vpos = 50;
        amiga.agnus.write_diwstop(0x64FF);
        amiga.agnus.write_diwstrt(0x3200);
        assert!(amiga.agnus.vertical_diw_active());
        amiga.agnus.hpos = 229;
        amiga.agnus.bplcon0 = 0x1000;
        amiga.denise.ocs.set_palette(0, 0x000);
        amiga.denise.ocs.set_palette(1, 0xFFF);
        amiga.denise.ocs.bpl_shift[0] = 0x6000;
        amiga.denise.ocs.shift_count = 3;

        <AmigaEcs as AmigaDriver>::denise_tick(&mut amiga, 1, None);
        amiga.agnus.vpos = 51;
        amiga.agnus.hpos = 0;
        <AmigaEcs as AmigaDriver>::denise_tick(&mut amiga, 0, None);
        <AmigaEcs as AmigaDriver>::denise_tick(&mut amiga, 1, None);

        let prior_y = (50usize - 0x19) * 2;
        for x in 744..748 {
            assert_eq!(
                amiga.denise.framebuffer()[prior_y * FB_WIDTH as usize + x],
                0xFFFF_FFFF,
                "HTOTAL=229 must project physical hpos 0 onto x 744..747",
            );
        }
    }

    #[test]
    fn cpu_reset_output_brings_back_the_rom_overlay_and_stops_dma_and_interrupts() {
        // A program that has taken over the machine: overlay off, DMA and
        // the vertical-blank interrupt on, a timer running (emu198x#2760).
        let mut amiga = AmigaEcs::with_ram_config(vec![0; 512 * 1024], RamConfig::bare());
        amiga.cia_a.write(0x02, 0x03); // DDRA: OVL and LED are outputs
        amiga.cia_a.write(0x00, 0x00); // OVL low
        amiga.memory.set_overlay(amiga.cia_a.ovl());
        amiga.cia_b.write(0x0E, 0x01); // CRA: CIA-B timer A running
        amiga.agnus.write_dmacon(0x8380); // DMAEN, BPLEN, COPEN
        amiga.paula.write_intena(0xC020); // INTEN, VERTB
        amiga.paula.write_intreq(0x8020);
        amiga.paula.write_adkcon(0x9100);
        assert!(!amiga.memory.overlay());

        amiga.cpu.reset_out = true;
        amiga.tick();

        assert!(!amiga.cpu.reset_out, "machine must consume RESET output");
        assert!(
            amiga.memory.overlay(),
            "the vec![0; 512 * 1024] must appear at 0 again"
        );
        assert_eq!(amiga.cia_a.ddr_a(), 0);
        assert_eq!(amiga.cia_b.read(0x0E) & 0x01, 0, "CIA-B timer A stops");
        assert_eq!(amiga.agnus.dmacon, 0);
        assert_eq!(amiga.paula.intena(), 0);
        assert_eq!(amiga.paula.intreq(), 0);
        assert_eq!(amiga.paula.adkcon(), 0);
    }

    #[test]
    fn cpu_reset_output_restarts_autoconfig_without_clearing_fast_ram() {
        let mut amiga = AmigaEcs::with_ram_config(
            vec![0; 512 * 1024],
            RamConfig {
                chip_kb: 512,
                slow_kb: 0,
                fast_kb: 1024,
            },
        );
        let board = amiga
            .autoconfig
            .as_mut()
            .expect("fast RAM must install an Autoconfig board");
        board.write_word(0x4A, 0x0000);
        board.write_word(0x48, 0x2000);
        board.write_ram_byte(0x0020_0042, 0xA5);
        assert_eq!(
            board.state(),
            AutoconfigState::Configured { base: 0x0020_0000 }
        );
        amiga.cpu.reset_out = true;

        amiga.tick();

        assert!(!amiga.cpu.reset_out, "machine must consume RESET output");
        let board = amiga
            .autoconfig()
            .expect("Autoconfig board remains installed");
        assert_eq!(board.state(), AutoconfigState::Unconfigured);
        assert_eq!(board.ram_bytes()[0x42], 0xA5);
    }

    fn observe_ddf_start(amiga: &mut AmigaEcs) {
        let start = amiga.agnus.ddfstrt & 0x00FE;
        assert!(start > 0, "test helper requires a non-zero DDFSTRT");
        amiga.agnus.hpos = start - 1;
        amiga.agnus.tick_cck();
        assert_eq!(amiga.agnus.ddf_start_match(), Some(start));
    }

    #[test]
    fn stock_ecs_clock_emits_one_cpu_edge_per_system_tick() {
        let mut amiga = machine();
        amiga.cpu.state = State::Internal { cycles: 4 };
        let tick_count = amiga.tick_count;

        amiga.tick();

        assert_eq!(amiga.tick_count, tick_count + 1);
        assert!(matches!(amiga.cpu.state, State::Internal { cycles: 3 }));
        assert_eq!(amiga.cpu.model(), CpuModel::M68000);
        assert_eq!(amiga.cpu_clock.numerator(), 1);
        assert_eq!(amiga.cpu_clock.denominator(), 1);
    }

    fn configure_diwhigh_demoted_bitplane_slot(amiga: &mut AmigaEcs) {
        amiga.agnus.vpos = 0x0020;
        amiga.agnus.dmacon = 0x0300; // DMAEN | BPLEN
        amiga.agnus.bplcon0 = 0x1000; // one bitplane
        amiga.agnus.ddfstrt = 0x001C;
        amiga.agnus.ddfstop = 0x001C;
        amiga.agnus.diwstrt = 0x1010;
        amiga.agnus.diwstop = 0xA020;
        amiga.agnus.write_diwhigh(0x0101);
        observe_ddf_start(amiga);
        amiga.agnus.hpos = 0x0023;

        let plan = amiga.agnus.cck_bus_plan();
        assert_eq!(plan.slot_owner, SlotOwner::Cpu);
        assert!(plan.cpu_chip_bus_granted);
    }

    #[test]
    fn concrete_ecs_plan_releases_demoted_bitplane_slot_to_cpu() {
        let mut amiga = machine();
        configure_diwhigh_demoted_bitplane_slot(&mut amiga);

        // A C1-synchronised CPU access in the next CCK uses this cell, so the
        // release is the cell's occupancy (amiga-cpu-bus-cycles-sync-to-c1.md).
        assert!(!<AmigaEcs as AmigaDriver>::chip_bus_cell_held_by_dma(
            &amiga
        ));
    }

    #[test]
    fn memory_watch_records_cpu_blitter_and_disk_dma_sources() {
        let mut amiga = machine();
        amiga.memory.set_overlay(false);
        amiga.debug_watch_addr = Some((0x1000, 0x2002));

        let response = amiga.dispatch_memory(&BusTransaction {
            addr: 0x1000,
            is_read: false,
            is_word: true,
            data: 0x1234,
        });
        assert!(matches!(response, BusResponse::WriteAck));

        amiga.poke_word(0x00DF_F040, 0x01FF);
        amiga.poke_word(0x00DF_F042, 0x0000);
        amiga.poke_word(0x00DF_F054, 0x0000);
        amiga.poke_word(0x00DF_F056, 0x2000);
        amiga.poke_word(0x00DF_F058, 0x0041);
        for _ in 0..16 {
            let _ = amiga.blitter_dma_step(true);
            if !amiga.agnus.blitter_busy {
                break;
            }
        }
        assert!(!amiga.agnus.blitter_busy);

        amiga.poke_word(0x00DF_F020, 0x0000);
        amiga.poke_word(0x00DF_F022, 0x3000);
        amiga.poke_word(0x00DF_F096, 0x8210);
        amiga.poke_word(0x00DF_F024, 0x8001);
        amiga.poke_word(0x00DF_F024, 0x8001);
        amiga.paula.receive_disk_read_word(0xA55A);
        assert!(<AmigaEcs as AmigaDriver>::service_disk_dma_slot(&mut amiga));

        assert_eq!(
            amiga
                .debug_memory_watch_writes
                .iter()
                .map(|record| record.source)
                .collect::<Vec<_>>(),
            vec![
                AmigaMemoryWriteSource::Cpu,
                AmigaMemoryWriteSource::Blitter,
                AmigaMemoryWriteSource::DiskDma,
            ]
        );
        assert_eq!(
            amiga
                .debug_memory_watch_writes
                .iter()
                .map(|record| record.addr)
                .collect::<Vec<_>>(),
            vec![0x1000, 0x2000, 0x3000]
        );
        assert_eq!(amiga.debug_watch_writes.len(), 1);
    }

    fn run_copper_ddf_move(amiga: &mut AmigaEcs, register: u16, replacement: u16) {
        // Both words must cross the real admission/service stages. Fifteen
        // colour MOVEs put the tested write at h=64, as in the connected probe.
        amiga.cpu.state = State::Stopped;
        for instruction in 0..15 {
            amiga.poke_word(0x1000 + instruction * 4, 0x0180);
            amiga.poke_word(0x1002 + instruction * 4, 0);
        }
        amiga.poke_word(0x103C, register);
        amiga.poke_word(0x103E, replacement);
        amiga.poke_word(0x1040, 0xFFFF);
        amiga.poke_word(0x1042, 0xFFFE);
        amiga.copper.cop1lc = 0x1000;
        amiga.copper.jump1();
        tick_until_hpos(amiga, 64);
    }

    fn machine_after_copper_ddfstrt_move(replacement: u16) -> AmigaEcs {
        let mut amiga = machine();
        amiga.agnus.vpos = 0x0020;
        amiga.agnus.dmacon = 0x0380; // DMAEN | BPLEN | COPEN
        amiga.agnus.bplcon0 = 0xC000; // hires, four bitplanes
        amiga.agnus.write_ddfstrt(0x0080);
        amiga.agnus.write_ddfstop(0x00D0);
        amiga.agnus.write_diwstrt(0x2010);
        amiga.agnus.write_diwstop(0xA020);
        amiga.agnus.bpl_pt = [0x2000, 0x3000, 0x4000, 0x5000, 0, 0, 0, 0];

        run_copper_ddf_move(&mut amiga, 0x0092, replacement);

        assert!(matches!(
            amiga.debug_copper_move_log.last(),
            Some(&(_, 0x0020, 0x0040, 0x0092, value)) if value == replacement
        ));
        amiga
    }

    #[test]
    fn copper_ddfstrt_write_cannot_retroactively_start_current_line_dma() {
        for replacement in [0x0038, 0x0040] {
            let mut amiga = machine_after_copper_ddfstrt_move(replacement);
            tick_until_hpos(&mut amiga, 224);
            assert_eq!(
                amiga.agnus.cck_bus_plan().bitplane_dma_fetch_plane,
                None,
                "DDFSTRT={replacement:#06x} missed its current-line comparator"
            );
            assert_eq!(
                amiga.agnus.bpl_pt,
                [0x2000, 0x3000, 0x4000, 0x5000, 0, 0, 0, 0],
                "a missed DDFSTRT comparator cannot fetch a bitplane"
            );
        }
    }

    #[test]
    fn copper_can_reschedule_an_unreached_future_ddfstrt_comparator() {
        let mut amiga = machine_after_copper_ddfstrt_move(0x0048);
        assert_eq!(amiga.agnus.ddf_start_match(), None);
        assert_eq!(amiga.agnus.bpl_pt[3], 0x0000_5000);

        // The reference enables the run at h=73, reserves BPL4 at h=74,
        // addresses it at h=75, then performs the actual memory read at h=76.
        tick_until_hpos(&mut amiga, 74);
        assert_eq!(
            amiga.agnus.dma_pipeline().reservation().map(|r| r.channel),
            Some(emu198x_commodore_agnus_ocs::DisplayDmaChannel::Bitplane(3))
        );
        assert_eq!(amiga.agnus.bpl_pt[3], 0x5000);
        tick_until_hpos(&mut amiga, 76);
        assert_eq!(amiga.agnus.cck_bus_plan().bitplane_dma_fetch_plane, Some(3));
        assert_eq!(amiga.agnus.bpl_pt[3], 0x5002);
    }

    fn machine_after_copper_ddfstop_move(initial_stop: u16, replacement: u16) -> AmigaEcs {
        let mut amiga = machine();
        amiga.agnus.vpos = 0x0020;
        amiga.agnus.dmacon = 0x0380; // DMAEN | BPLEN | COPEN
        amiga.agnus.bplcon0 = 0x1000; // lores, one bitplane
        amiga.agnus.write_ddfstrt(0x0038);
        amiga.agnus.write_ddfstop(initial_stop);
        amiga.agnus.write_diwstrt(0x2010);
        amiga.agnus.write_diwstop(0xA020);
        amiga.agnus.bpl_pt[0] = 0x0000_2000;

        run_copper_ddf_move(&mut amiga, 0x0094, replacement);

        assert!(matches!(
            amiga.debug_copper_move_log.last(),
            Some(&(_, 0x0020, 0x0040, 0x0094, value)) if value == replacement
        ));
        amiga
    }

    fn tick_until_hpos(amiga: &mut AmigaEcs, target: u16) {
        let vpos = amiga.agnus.vpos;
        assert!(amiga.agnus.hpos <= target);
        while amiga.agnus.hpos < target {
            amiga.tick();
        }
        assert_eq!(amiga.agnus.vpos, vpos, "test must not cross a line");
    }

    #[test]
    fn copper_ddfstop_write_cannot_retroactively_stop_current_line_dma() {
        for replacement in [0x003C, 0x0040] {
            let mut amiga = machine_after_copper_ddfstop_move(0x0080, replacement);

            tick_until_hpos(&mut amiga, 83);

            assert_eq!(
                amiga.agnus.cck_bus_plan().bitplane_dma_fetch_plane,
                Some(0),
                "DDFSTOP={replacement:#06x} missed its current-line comparator"
            );
            assert_eq!(
                amiga.agnus.bpl_pt[0], 0x0000_2006,
                "a missed DDFSTOP comparator cannot truncate the active fetch run"
            );
        }
    }

    #[test]
    fn copper_cannot_cancel_a_ddfstop_match_from_the_same_beam_entry() {
        let mut amiga = machine_after_copper_ddfstop_move(0x0040, 0x0080);

        tick_until_hpos(&mut amiga, 75);
        assert_eq!(
            amiga.agnus.cck_bus_plan().bitplane_dma_fetch_plane,
            Some(0),
            "the matched stop still permits its terminal fetch unit"
        );
        assert_eq!(amiga.agnus.bpl_pt[0], 0x0000_2004);

        tick_until_hpos(&mut amiga, 83);
        assert_eq!(
            amiga.agnus.cck_bus_plan().bitplane_dma_fetch_plane,
            None,
            "the Copper rewrite must not cancel the already observed stop"
        );
        assert_eq!(amiga.agnus.bpl_pt[0], 0x0000_2004);
    }

    #[test]
    fn copper_can_reschedule_an_unreached_future_ddfstop_comparator() {
        let mut amiga = machine_after_copper_ddfstop_move(0x0080, 0x0048);

        tick_until_hpos(&mut amiga, 83);
        assert_eq!(
            amiga.agnus.cck_bus_plan().bitplane_dma_fetch_plane,
            Some(0),
            "the future stop retains its terminal fetch unit"
        );
        assert_eq!(amiga.agnus.bpl_pt[0], 0x0000_2006);

        tick_until_hpos(&mut amiga, 91);
        assert_eq!(
            amiga.agnus.cck_bus_plan().bitplane_dma_fetch_plane,
            None,
            "the fetch run must end after the future stop's terminal unit"
        );
        assert_eq!(amiga.agnus.bpl_pt[0], 0x0000_2006);
    }

    #[test]
    fn concrete_ecs_plan_releases_idle_sprite_opportunity_to_cpu() {
        let mut amiga = machine();
        amiga.agnus.vpos = 30;
        amiga.agnus.hpos = 0x15;
        amiga.agnus.dmacon = 0x0220; // DMAEN | SPREN
        amiga.agnus.poke_sprite_ctl(0, 50 << 8);

        let plan = amiga.agnus.cck_bus_plan();
        assert_eq!(plan.slot_owner, SlotOwner::Cpu);
        assert_eq!(plan.sprite_dma_service_channel, None);
        assert!(plan.cpu_chip_bus_granted);

        // A C1-synchronised CPU access in the next CCK uses this cell, so the
        // release is the cell's occupancy (amiga-cpu-bus-cycles-sync-to-c1.md).
        assert!(!<AmigaEcs as AmigaDriver>::chip_bus_cell_held_by_dma(
            &amiga
        ));
    }

    #[test]
    fn guest_programmed_vbstop_drives_ecs_sprite_control_fetch() {
        let mut amiga = machine();
        amiga.poke_word(0x00DF_F1CC, 300); // VBSTRT
        amiga.poke_word(0x00DF_F1CE, 40); // VBSTOP
        amiga.poke_word(0x00DF_F1DC, 0x1020); // VARVBEN | PAL
        amiga.poke_word(0x00DF_F096, 0x8220); // SETCLR | DMAEN | SPREN
        amiga.agnus.vpos = 39;
        amiga.agnus.hpos = amiga.agnus.current_line_ccks() - 1;
        amiga.agnus.tick_cck();
        assert!(amiga.agnus.programmed_vblank_stop_event());
        amiga.agnus.hpos = 0x16; // reserve SPR0 at h23, address h24, service h25
        // Sprites were already on before the beam got here.
        amiga.agnus.restore_sprite_enable_history(None);
        amiga.agnus.spr_pt[0] = 0x0000_2000;
        amiga.poke_word(0x0000_2000, 0x4100);
        amiga.cck_phase = 0;

        for _ in 0..5 {
            amiga.tick();
        }

        assert_eq!(amiga.agnus.hpos, 0x19);
        assert_eq!(amiga.agnus.vbstop(), 40);
        assert_eq!(amiga.agnus.spr_pt[0], 0x0000_2002);
        assert_eq!(amiga.agnus.sprite_vstart(0), 0x41);
    }

    #[test]
    fn sprite_control_fetch_keeps_the_cpu_stalled_for_the_whole_cck() {
        let mut amiga = machine();
        amiga.agnus.vpos = 30;
        amiga.agnus.hpos = 0x18; // SPR0 second reservation h25, address h26, service h27
        amiga.agnus.dmacon = 0x0220; // DMAEN | SPREN
        // Sprites were already on before the beam got here.
        amiga.agnus.restore_sprite_enable_history(None);
        amiga.agnus.poke_sprite_ctl(0, 30 << 8);
        amiga.agnus.spr_pt[0] = 0x0000_2000;
        amiga.poke_word(0x0000_2000, 50 << 8); // fetched SPR0CTL changes VSTOP
        amiga.cck_phase = 0;

        for _ in 0..4 {
            amiga.tick();
        }
        assert_eq!(amiga.agnus.hpos, 26);
        assert_eq!(
            amiga.agnus.spr_pt[0], 0x2000,
            "addressing does not read RAM"
        );

        amiga.cpu.state = State::BusCycle {
            op: MicroOp::WriteWord,
            addr: 0x0000_1000,
            fc: FunctionCode::SupervisorData,
            is_read: false,
            is_word: true,
            data: Some(0x5AA5),
            // Response point in the sprite's cell $1B
            // (amiga-cpu-bus-cycles-sync-to-c1.md).
            cycle_count: 2,
        };
        amiga.cpu.bus_status = BusStatus::Wait;

        amiga.tick();

        assert_eq!(amiga.agnus.hpos, 0x1B);
        assert_eq!(amiga.agnus.spr_pt[0], 0x0000_2002);
        assert_eq!(amiga.agnus.sprite_vstop(0), 50);
        assert_eq!(
            amiga.agnus.cck_bus_plan().slot_owner,
            SlotOwner::Sprite(0),
            "outgoing identity retains ownership after VSTOP changes"
        );
        assert_eq!(amiga.cpu.bus_status, BusStatus::Wait);
        assert_eq!(amiga.memory.read_chip_ram_word(0x1000), 0);

        // The second master/4 phase is still part of the same CCK.
        amiga.tick();
        assert_eq!(amiga.agnus.hpos, 0x1B);
        assert_eq!(amiga.cpu.bus_status, BusStatus::Wait);
        assert_eq!(amiga.memory.read_chip_ram_word(0x1000), 0);
        amiga.tick(); // CCK $1C is free
        assert_eq!(amiga.agnus.hpos, 0x1C);
        assert_eq!(amiga.memory.read_chip_ram_word(0x1000), 0x5AA5);
    }

    #[test]
    fn concrete_plan_stalls_cpu_when_blitter_nasty_takes_free_slot() {
        let mut amiga = machine();
        amiga.agnus.hpos = 0x0035;
        amiga.agnus.dmacon = 0x0640; // DMAEN | BLTEN | BLTPRI
        amiga.agnus.blitter_busy = true;

        let plan = amiga.agnus.cck_bus_plan();
        assert_eq!(plan.slot_owner, SlotOwner::Cpu);
        assert!(plan.blitter_chip_bus_granted);
        assert!(!plan.cpu_chip_bus_granted);

        amiga.cpu.state = State::BusCycle {
            op: MicroOp::WriteWord,
            addr: 0x0000_1000,
            fc: FunctionCode::SupervisorData,
            is_read: false,
            is_word: true,
            data: Some(0xA55A),
            cycle_count: 2,
        };
        amiga.cpu.bus_status = BusStatus::Wait;

        <AmigaEcs as AmigaDriver>::service_cpu_bus(&mut amiga);

        assert_eq!(amiga.cpu.bus_status, BusStatus::Wait);
        assert_eq!(amiga.memory.read_chip_ram_word(0x1000), 0);
    }

    #[test]
    fn concrete_ecs_plan_suppresses_demoted_bitplane_fetch() {
        let mut amiga = machine();
        configure_diwhigh_demoted_bitplane_slot(&mut amiga);
        amiga.agnus.bpl_pt[0] = 0x0002_0000;

        let bitplane_dma_fetch_plane = amiga.agnus.cck_bus_plan().bitplane_dma_fetch_plane;
        <AmigaEcs as AmigaDriver>::denise_tick(&mut amiga, 0, bitplane_dma_fetch_plane);

        assert_eq!(amiga.agnus.bpl_pt[0], 0x0002_0000);
    }

    #[test]
    fn concrete_ecs_plan_fetches_inside_diwhigh_extended_window() {
        let mut amiga = machine();
        amiga.agnus.vpos = 0x0110;
        amiga.agnus.hpos = 0x0023;
        amiga.agnus.dmacon = 0x0300;
        amiga.agnus.bplcon0 = 0x1000;
        amiga.agnus.ddfstrt = 0x001C;
        amiga.agnus.ddfstop = 0x001C;
        amiga.agnus.diwstrt = 0x1010;
        amiga.agnus.diwstop = 0xA020;
        amiga.agnus.write_diwhigh(0x0101);
        amiga.agnus.vpos = 0x0120;
        amiga.agnus.bpl_pt[0] = 0x0002_0000;
        observe_ddf_start(&mut amiga);
        amiga.agnus.hpos = 0x0023;

        let plan = amiga.agnus.cck_bus_plan();
        assert_eq!(plan.bitplane_dma_fetch_plane, Some(0));
        <AmigaEcs as AmigaDriver>::denise_tick(&mut amiga, 0, plan.bitplane_dma_fetch_plane);

        assert_eq!(amiga.agnus.bpl_pt[0], 0x0002_0002);
    }

    #[test]
    fn concrete_ecs_vertical_latch_drives_denise_in_diwhigh_extended_window() {
        let mut amiga = machine();
        amiga.agnus.vpos = 0x0110;
        amiga.dispatch_custom_write(0x08E, 0x1010);
        amiga.dispatch_custom_write(0x090, 0xA020);
        // VSTART=$110, VSTOP=$1A0; retain HSTOP=$120 explicitly.
        amiga.dispatch_custom_write(0x1E4, 0x2101);
        assert!(amiga.agnus.vertical_diw_active());

        amiga.agnus.vpos = 0x0120;
        for hpos in 0..2 {
            amiga.agnus.hpos = hpos;
            for phase in 0..2 {
                <AmigaEcs as AmigaDriver>::denise_tick(&mut amiga, phase, None);
            }
        }
        // This endpoint fixture jumps to a mid-line pixel. First deliver its
        // horizontal start comparison; a vertical gate cannot open that latch.
        amiga.agnus.hpos = 0x0008;
        <AmigaEcs as AmigaDriver>::denise_tick(&mut amiga, 0, None);
        amiga.agnus.hpos = 0x0038;
        amiga.agnus.dmacon = 0x0300;
        amiga.agnus.ddfstrt = 0x0038;
        amiga.agnus.ddfstop = 0x00D0;
        amiga.agnus.bplcon0 = 0x1000;
        amiga.denise.ocs.write_word(0x0180, 0x0000);
        amiga.denise.ocs.write_word(0x0182, 0x0FFF);
        amiga.denise.write_word(0x0110, 0x8000);
        observe_ddf_start(&mut amiga);
        amiga.agnus.hpos = 0x0038;

        <AmigaEcs as AmigaDriver>::denise_tick(&mut amiga, 1, None);

        let y = usize::from(0x0120u16 - 0x0019) * 2;
        let x = (usize::from(0x0038u16 - 0x002C) * 2 + 1) * 2;
        assert_eq!(
            amiga.denise.framebuffer()[y * FB_WIDTH as usize + x],
            0xFFFF_FFFF
        );
    }

    #[test]
    fn concrete_ecs_plan_services_sprite_after_bitplane_demotion() {
        let mut amiga = machine();
        configure_diwhigh_demoted_bitplane_slot(&mut amiga);
        amiga.agnus.dmacon |= 0x0020; // SPREN
        // Sprites were already on before the beam got here.
        amiga.agnus.restore_sprite_enable_history(None);
        amiga.agnus.poke_sprite_ctl(3, 0x2000); // VSTOP=$20
        amiga.agnus.spr_pt[3] = 0x0002_0000;
        amiga.agnus.bpl_pt[0] = 0x0003_0000;
        amiga.poke_word(0x0002_0000, 0x2000);
        amiga.agnus.hpos = 0x0022;
        amiga.cck_phase = 0;

        for _ in 0..5 {
            amiga.tick();
        }

        assert_eq!(amiga.agnus.hpos, 0x0025);
        assert_eq!(amiga.agnus.spr_pt[3], 0x0002_0002);
        assert_eq!(amiga.agnus.bpl_pt[0], 0x0003_0000);
    }

    #[test]
    fn concrete_ecs_plan_allows_blitter_progress_on_demoted_slot() {
        let mut amiga = machine();
        let dst = 0x0003_0000;

        amiga.poke_word(0x00DF_F096, 0x8340); // SETCLR | DMAEN | BPLEN | BLTEN
        amiga.poke_word(0x00DF_F040, 0x01FF); // USED | D := 1
        amiga.poke_word(0x00DF_F042, 0x0000);
        amiga.poke_word(0x00DF_F054, (dst >> 16) as u16);
        amiga.poke_word(0x00DF_F056, dst as u16);
        amiga.poke_word(0x00DF_F058, 0x0041); // one row, one word
        assert!(amiga.agnus.blitter_busy);

        configure_diwhigh_demoted_bitplane_slot(&mut amiga);
        amiga.agnus.dmacon |= 0x0040; // retain BLTEN
        amiga.agnus.hpos = 0x0022;
        amiga.cck_phase = 0;

        amiga.tick();

        assert_eq!(amiga.agnus.hpos, 0x0023);
        assert!(amiga.agnus.blitter_busy);
        assert_eq!(
            amiga.agnus.blitter_startup_ccks_remaining(),
            1,
            "the demoted slot must admit the first shared startup CCK",
        );
        assert_eq!(
            amiga.memory.read_chip_ram_word(dst),
            0,
            "startup progress must not perform the pending D operation",
        );
    }
}
