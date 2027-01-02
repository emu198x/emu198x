//! The unified per-CCK Amiga driver (#34).
//!
//! The OCS / ECS / AGA machine crates each carried a byte-identical
//! per-CCK `tick()` loop and `service_cpu_bus()` body — copy-pasted, so
//! every chipset fix (the blitter #31, the copper sync #33) had to land
//! three times. `AmigaDriver` hoists that shared body here as **provided
//! default methods** so it lives once.
//!
//! ## How the three variants plug in
//!
//! The driver reaches common chip state through accessor methods that
//! return the **base OCS chip types** (`Agnus`, `Denise`,
//! `Paula8364`, …). The ECS and AGA wrappers (`AgnusEcs`,
//! `AgnusAga`, the `Cpu68020`) `Deref` to those bases.
//!
//! Three kinds of method make that work:
//!
//! * **Accessors** (`agnus`, `agnus_mut`, …) — borrow one chip at a
//!   time. The default body uses them for the many sequential
//!   single-chip operations.
//! * **Targeted multi-borrow methods** (`copper_tick_cck`,
//!   `denise_tick`, …) — each encapsulates one place where the body
//!   needs *several* disjoint chip fields borrowed at once (e.g. Denise
//!   reads chip RAM while taking `&mut Agnus`). The split borrow happens
//!   inside the per-impl method, where the concrete struct's fields are
//!   visible; the shared body just calls it.
//! * **Variant helpers** (`advance_agnus_cck`,
//!   `dispatch_custom_write`, `dispatch_bus`, …) — behavior that can
//!   be overridden by a chip wrapper must resolve on the concrete
//!   variant before any base-type coercion. This includes programmable
//!   beam advancement, the custom-register write path, the A1200's
//!   extra Gayle arm, and each variant's own CPU `tick()`.
//!
//! `service_cpu_bus` and the local/motherboard response helpers are likewise
//! default methods; only `dispatch_bus` (the chip-select `or_else` chain)
//! stays per-variant. The CPU's shared bus-protocol fields (`state`,
//! `bus_status`, `ipl`) are read through `cpu_base` / `cpu_base_mut`; concrete
//! processor selection and exact clock conversion remain explicit driver
//! inputs.

use crate::board::{
    BusResponse, BusTransaction, CIA_E_CLOCK_DIVISOR, MotherboardBridgeAction, NTSC_SYSTEM_TICK_HZ,
    PAL_SYSTEM_TICK_HZ, SizedBusResponse, SizedBusTransaction, SynchronizedMotherboardBridge,
    TICKS_PER_CCK,
};
use crate::c1_sync::{C1_ACCESS_CCK_PHASE, C1BusSync};
use crate::chip_bus_spacing::ChipBusSpacing;
use crate::cia::{Cia, CiaDecoder};
use crate::clock::{CpuClock, CpuDomainPhase};
use crate::copper::Copper;
use crate::memory::Memory;
use crate::parallel_port::ParallelPort;
use crate::rtc::Msm6242Rtc;
use emu198x_commodore_agnus_ocs::{
    Agnus, AgnusRegion, BlitterCckOutcome, CckBusPlan, DmaStrobe, DmaTransferTarget, SlotOwner,
    bits,
};
use emu198x_commodore_paula_8364::{IntSource, Paula8364};
use emu198x_peripheral_commodore_amiga_floppy::{AmigaFloppyChain, AmigaFloppyDrive};
use emu198x_peripheral_commodore_amiga_keyboard::AmigaKeyboard;
use motorola_68000::Cpu68000;
use motorola_68000::bus::{BusStatus, FunctionCode, interrupt_acknowledge_level};
use motorola_68000::cpu::State;

/// One entry in the copper-MOVE debug log: `(cck, vpos, hpos, reg, val)`.
pub type CopperMoveLogEntry = (u64, u16, u16, u16, u16);

/// Hardware agent responsible for one watched Amiga memory write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AmigaMemoryWriteSource {
    /// A write issued by the active processor.
    Cpu,
    /// A D-channel write issued by the blitter.
    Blitter,
    /// A Paula disk read-DMA word transferred into chip RAM by Agnus.
    DiskDma,
}

/// One write captured by the Amiga's source-aware memory watch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AmigaMemoryWriteRecord {
    /// Colour-clock timestamp at which the write reached memory.
    pub cck: u64,
    /// Active processor PC at the time of observation. For DMA writes this is
    /// concurrent CPU context, not the writer's instruction address.
    pub pc: u32,
    /// Effective memory address written.
    pub addr: u32,
    /// Byte or word value written.
    pub value: u16,
    /// Whether this is a word (`true`) or byte (`false`) write.
    pub is_word: bool,
    /// Hardware agent that issued the write.
    pub source: AmigaMemoryWriteSource,
}

/// Maximum number of undrained CPU instruction boundaries retained by one
/// Amiga machine.
pub const AMIGA_CPU_BOUNDARY_QUEUE_CAPACITY: usize = 4096;

/// Where a CIA access completes, in system ticks after the CIAs count
/// (E-clock phase 0, when the driver ticks them). vAmiga
/// (`Agnus::syncWithEClock`) and WinUAE (`cia_wait_pre`/`cia_wait_post`)
/// both end the access six clocks after the count it coincides with.
const CIA_ACCESS_END_PHASE: u64 = 6;

/// Consecutive refused memory cycles after which a non-nasty blitter
/// releases the next one to the processor. "If the 68000 is unsatisfied
/// for three consecutive memory cycles, the blitter will release the bus
/// for one cycle" (*Amiga Hardware Reference Manual*, 3rd edition,
/// chapter 6, "Blitter Hardware"). WinUAE
/// (`BLIT_NASTY_CPU_STEAL_CYCLE_COUNT`) and Minimig (`BLS_CNT_MAX`) count
/// the same three.
const BLITTER_SLOWDOWN_REFUSED_CCKS: u64 = 3;

/// The autovector response to an interrupt acknowledge cycle at `addr`.
///
/// The shared compatibility path collapses the board's VPA/AVEC response and
/// the CPU's internal vector generation into `Ready(24 + level)`. The address
/// carries the accepted level on A3-A1; live IPL may have changed since.
fn interrupt_acknowledge_status(addr: u32) -> BusStatus {
    let level = interrupt_acknowledge_level(addr);
    assert_ne!(
        level, 0,
        "interrupt acknowledge cannot encode request level 0"
    );
    BusStatus::Ready(24 + u16::from(level))
}

/// One instruction boundary crossed during a machine tick.
///
/// Faster processors can cross more than one boundary between two runtime
/// observations. Machines retain these records until the runtime drains them,
/// so tracing does not collapse a 14 MHz or 40 MHz processor to one entry per
/// 7 MHz Amiga system tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuBoundary {
    /// Amiga system tick on which the boundary was crossed.
    pub system_tick: u64,
    /// Address of the instruction that has just started.
    pub instr_start_pc: u32,
    /// Status register at the boundary.
    pub sr: u16,
    /// Instruction word observed at `instr_start_pc`.
    pub opcode: u16,
}

/// Side-effect-free view of one machine's board scheduler and CPU-domain
/// progress.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AmigaSchedulerDiagnosticSnapshot {
    /// Completed Amiga system ticks.
    pub tick_count: u64,
    /// Completed colour clocks.
    pub cck_count: u64,
    /// Current half-CCK phase.
    pub cck_phase: u8,
    /// Current CIA E-clock divider phase.
    pub e_clock_phase: u64,
    /// Previously sampled vertical-blank request level.
    pub prev_vertb_level: bool,
    /// Previously sampled CIA-A interrupt level.
    pub prev_cia_a_irq: bool,
    /// Previously sampled CIA-B interrupt level.
    pub prev_cia_b_irq: bool,
    /// Previously sampled CIA-A serial-port direction.
    pub prev_cia_a_spmode: bool,
    /// Active processor clock numerator per Amiga system tick.
    pub cpu_clock_numerator: u64,
    /// Active processor clock denominator per Amiga system tick.
    pub cpu_clock_denominator: u64,
    /// Retained rational clock phase.
    pub cpu_clock_phase: u64,
    /// Maximum processor edges one Amiga system tick can emit.
    pub cpu_clock_maximum_edges_per_tick: u64,
    /// Whether no partially consumed system tick remains.
    pub cpu_domain_idle: bool,
    /// Processor edges still due in the current system tick.
    pub cpu_domain_edges_remaining: u64,
    /// Whether the current tick's motherboard admission slot remains.
    pub cpu_domain_motherboard_slot_pending: bool,
    /// Whether the clock and partially consumed CPU domain agree.
    pub cpu_domain_coherent: bool,
    /// Undrained instruction boundaries, oldest first.
    pub pending_cpu_boundaries: Vec<CpuBoundary>,
    /// Maximum number of undrained boundaries retained.
    pub pending_cpu_boundary_capacity: usize,
}

/// Side-effect-free view of the board-level encoded-track stream that feeds
/// Paula's disk controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AmigaTrackStreamDiagnosticSnapshot {
    /// Whether an encoded-track cache is installed.
    pub cache_present: bool,
    /// Cylinder represented by the cache.
    pub cache_cylinder: Option<u32>,
    /// Head side represented by the cache.
    pub cache_head: Option<u32>,
    /// Encoded bytes held by the cache.
    pub cache_bytes: usize,
    /// Encoded words held by the cache.
    pub word_count: usize,
    /// Index of the next word delivered to Paula.
    pub word_cursor: usize,
    /// CCKs accumulated toward the next delivery.
    pub pacer_ccks: u16,
    /// Required CCK interval between delivered words.
    pub word_interval_ccks: u16,
}

/// Side-effect-free view of the board-level controller-port input state.
///
/// This records both the raw counter bytes presented through JOY0DAT /
/// JOY1DAT and the host-control latches that feed those counters. Paula-owned
/// proportional-input and auxiliary-button state remains in Paula's own
/// diagnostic snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AmigaInputDiagnosticSnapshot {
    /// Port 0 horizontal counter byte.
    pub joy0_x: u8,
    /// Port 0 vertical counter byte.
    pub joy0_y: u8,
    /// Complete JOY0DAT readback.
    pub joy0dat: u16,
    /// Port 1 horizontal counter byte.
    pub joy1_x: u8,
    /// Port 1 vertical counter byte.
    pub joy1_y: u8,
    /// Complete JOY1DAT readback.
    pub joy1dat: u16,
    /// Whether port 0's active-low primary fire / left mouse button is held.
    pub port0_primary_button_pressed: bool,
    /// Whether port 1's active-low primary fire button is held.
    pub port1_primary_button_pressed: bool,
    /// Host-level port 1 joystick up latch.
    pub joystick1_up: bool,
    /// Host-level port 1 joystick down latch.
    pub joystick1_down: bool,
    /// Host-level port 1 joystick left latch.
    pub joystick1_left: bool,
    /// Host-level port 1 joystick right latch.
    pub joystick1_right: bool,
    /// Host-level port 1 primary fire latch.
    pub joystick1_fire: bool,
    /// Host-level port 1 second-button latch.
    pub joystick1_button2: bool,
    /// Host-level port 1 third-button latch.
    pub joystick1_button3: bool,
}

/// The shared per-CCK driver for every Amiga chipset variant.
///
/// Implemented by each machine struct **in its own crate** (so the
/// accessor / helper bodies reach private fields directly), then the
/// `tick` / `service_cpu_bus` defaults drive all three. See the module
/// docs for how the three method kinds compose.
pub trait AmigaDriver {
    // ---------- single-chip accessors (base OCS types via Deref) ----------

    fn agnus(&self) -> &Agnus;
    fn agnus_mut(&mut self) -> &mut Agnus;
    fn copper(&self) -> &Copper;
    fn copper_mut(&mut self) -> &mut Copper;
    fn paula(&self) -> &Paula8364;
    fn paula_mut(&mut self) -> &mut Paula8364;
    /// The glue chip that decodes CIA space on this board.
    fn cia_decoder(&self) -> CiaDecoder;
    fn cia_a(&self) -> &Cia;
    fn cia_a_mut(&mut self) -> &mut Cia;
    fn cia_b(&self) -> &Cia;
    fn cia_b_mut(&mut self) -> &mut Cia;
    /// Every drive position, DF0 to DF3.
    fn drives(&self) -> &AmigaFloppyChain;
    fn drives_mut(&mut self) -> &mut AmigaFloppyChain;
    /// The internal drive, DF0.
    fn drive(&self) -> &AmigaFloppyDrive {
        self.drives().df0()
    }
    fn drive_mut(&mut self) -> &mut AmigaFloppyDrive {
        self.drives_mut().df0_mut()
    }
    fn keyboard_mut(&mut self) -> &mut AmigaKeyboard;
    fn memory(&self) -> &Memory;
    fn memory_mut(&mut self) -> &mut Memory;
    fn rtc_mut(&mut self) -> &mut Msm6242Rtc;
    /// CPU bus-protocol view — the Deref base shared by every 680x0.
    /// Used only for `state` / `bus_status` / `ipl`; the variant's own
    /// `tick()` runs through [`AmigaDriver::tick_cpu_with_ipl`].
    fn cpu_base(&self) -> &Cpu68000;
    fn cpu_base_mut(&mut self) -> &mut Cpu68000;
    /// Exact conversion from one Amiga system tick to active-CPU edges.
    fn cpu_clock_mut(&mut self) -> &mut CpuClock;
    /// Unconsumed processor edges when instruction stepping stops part-way
    /// through one Amiga system tick.
    fn cpu_domain_phase(&self) -> &CpuDomainPhase;
    fn cpu_domain_phase_mut(&mut self) -> &mut CpuDomainPhase;
    /// C1 bus-cycle state carried between system ticks.
    fn c1_bus_sync(&self) -> &C1BusSync;
    fn c1_bus_sync_mut(&mut self) -> &mut C1BusSync;

    // ---------- targeted multi-borrow operations ----------

    /// The line Agnus's vertical counter holds. It steps two CCKs after the
    /// horizontal counter wraps.
    fn vertical_count(&self) -> u16;
    /// Whether this CCK is a free cell the Copper can claim but not use.
    fn copper_wrap_cell_available(&self) -> bool;
    /// Run the copper for one CCK, feeding it chip RAM. Returns the
    /// `(reg, val)` of any MOVE it produced this cycle. Encapsulates the
    /// `&mut copper` + `&memory` split borrow. `copper_slot_granted` is
    /// Agnus's per-CCK grant (`current_slot` == Copper).
    fn copper_tick_cck(
        &mut self,
        vpos: u16,
        hpos: u16,
        copper_slot_granted: bool,
        blitter_busy: bool,
    ) -> Option<(u16, u16)>;

    /// Advance the blitter completion pipeline by one CCK.
    ///
    /// Startup, channel operations and final D consume
    /// `progress_granted`; the already-admitted internal result stage does
    /// not. Encapsulates the `&mut agnus` + `&mut memory` (`ChipRamBus`)
    /// split borrow.
    fn blitter_dma_step(&mut self, progress_granted: bool) -> BlitterCckOutcome;

    /// Retire a captured blitter transfer through the machine's watched RAM.
    fn service_blitter_dma(
        &mut self,
        transfer: emu198x_commodore_agnus_ocs::DmaTransfer,
    ) -> BlitterCckOutcome;

    /// Generate display reservations through the concrete installed Agnus.
    fn generate_display_dma(&mut self);

    /// Retire a sprite descriptor through the concrete installed Agnus/Denise.
    fn service_addressed_sprite_dma(&mut self, transfer: emu198x_commodore_agnus_ocs::DmaTransfer);

    /// Record a disk read-DMA word after Agnus has transferred it into chip
    /// RAM. The concrete machine owns the optional watch range and log.
    fn record_disk_dma_memory_write(&mut self, addr: u32, value: u16);

    /// Step Paula's audio engine for one CCK, reading sample data from
    /// chip RAM. Encapsulates the `&mut paula` + `&memory` split borrow.
    fn audio_tick_cck(&mut self, dmacon: u16, slot: Option<u8>);

    /// Service one Agnus-granted disk-DMA cell.
    ///
    /// Read DMA dequeues one word from Paula's rotational FIFO into chip RAM.
    /// Write DMA moves one word from chip RAM into that FIFO when it has room.
    /// The independent track pacer fills or drains the FIFO; it never performs
    /// the memory transfer itself.
    fn service_disk_dma_slot(&mut self) -> bool {
        if self.paula().disk_write_dma_slot_requested() {
            let addr = self.agnus().dsk_pt & 0x001F_FFFE;
            let word = self.memory().read_word(addr);
            if self.paula_mut().accept_disk_write_dma_slot(word) {
                let next = self.agnus().dsk_pt.wrapping_add(2);
                self.agnus_mut().dsk_pt = next;
            }
            return true;
        }

        if let Some(word) = self.paula_mut().service_disk_read_dma_slot() {
            let addr = self.agnus().dsk_pt & 0x001F_FFFE;
            self.memory_mut().write_word(addr, word);
            self.record_disk_dma_memory_write(addr, word);
            let next = self.agnus().dsk_pt.wrapping_add(2);
            self.agnus_mut().dsk_pt = next;
            return true;
        }

        false
    }

    /// Service one sprite-DMA slot for `channel`: fetch the control/data
    /// word from chip RAM at the sprite pointer and route it into Denise
    /// (SPRxPOS/CTL via the register dispatch, SPRxDATA/DATB into the
    /// serial shifter). Encapsulates the `&mut agnus` + `&memory` fetch
    /// split borrow *and* the `&mut denise` write, so the variant-typed
    /// `Denise<C>` never appears in the shared trait surface.
    fn service_sprite_dma(&mut self, channel: u8, second_word: bool);

    /// Show Paula the strobe Agnus put on the register bus for this line.
    ///
    /// Paula has no vertical-blank input. The register summary in the *Amiga
    /// Hardware Reference Manual* (Addison-Wesley, revised 1989) lists STRHOR
    /// for Denise and Paula, but STREQU and STRVBL, which replace it during
    /// vertical blank, for Denise alone. So Paula raises VERTB on the first
    /// line whose strobe is not STRHOR, in that strobe's own cell.
    fn service_paula_timing_strobe(&mut self, strobe: DmaStrobe) {
        let blank = strobe != DmaStrobe::Horizontal;
        if blank && !self.prev_vertb_level() {
            self.paula_mut().raise(IntSource::Vertb);
        }
        self.set_prev_vertb_level(blank);
    }

    /// Deliver an Agnus-serviced timing register over the existing RGA path.
    fn service_denise_timing_strobe(&mut self, strobe: DmaStrobe);

    /// Tick Denise for this sub-CCK phase. Encapsulates the simultaneous
    /// `&mut denise`, `&mut agnus`, and `&memory` split borrow. The
    /// bitplane grant comes from the post-Copper concrete Agnus plan so
    /// Denise cannot silently recompute it through the OCS base view.
    fn denise_tick(&mut self, phase: u8, bitplane_dma_fetch_plane: Option<u8>) {
        self.denise_tick_with_dma(phase, bitplane_dma_fetch_plane, None);
    }

    fn denise_tick_with_dma(
        &mut self,
        phase: u8,
        bitplane_dma_fetch_plane: Option<u8>,
        serviced_bitplane: Option<emu198x_commodore_agnus_ocs::DmaTransfer>,
    );

    // ---------- per-tick scalar bookkeeping ----------

    fn cck_phase(&self) -> u8;
    fn set_cck_phase(&mut self, value: u8);
    fn prev_vertb_level(&self) -> bool;
    fn set_prev_vertb_level(&mut self, value: bool);
    fn prev_cia_a_spmode(&self) -> bool;
    fn set_prev_cia_a_spmode(&mut self, value: bool);
    fn prev_cia_a_irq(&self) -> bool;
    fn set_prev_cia_a_irq(&mut self, value: bool);
    fn prev_cia_b_irq(&self) -> bool;
    fn set_prev_cia_b_irq(&mut self, value: bool);
    fn e_clock_phase(&self) -> u64;
    fn set_e_clock_phase(&mut self, value: u64);
    fn track_pacer(&self) -> u16;
    fn set_track_pacer(&mut self, value: u16);
    fn tick_count(&self) -> u64;
    fn set_tick_count(&mut self, value: u64);
    fn push_copper_move_log(&mut self, entry: CopperMoveLogEntry);
    /// Retain the instruction boundary now visible on the active CPU.
    fn record_cpu_boundary(&mut self);

    // ---------- per-variant helpers ----------

    /// Advance the concrete Agnus/Alice variant by one CCK. This must
    /// resolve before coercion to the OCS base so ECS programmable beam
    /// timing remains active.
    fn advance_agnus_cck(&mut self);
    /// Compute the concrete Agnus/Alice bus plan for the current CCK.
    /// ECS vertical display-window gating and future variant arbitration
    /// must resolve before coercion to the OCS base.
    fn agnus_bus_plan(&self) -> CckBusPlan;
    /// Route a custom-register write (`$DFFxxx`) to the owning chip. The
    /// ECS / AGA variants extend this with their extra registers, so it
    /// is per-variant.
    fn dispatch_custom_write(&mut self, offset: u16, val: u16);
    /// Route a Copper MOVE that arrives before Denise's output work for the
    /// current half-CCK. Variants override this only where a display register
    /// distinguishes that phase from the CPU bus path.
    fn dispatch_copper_write(&mut self, offset: u16, val: u16) {
        self.dispatch_custom_write(offset, val);
    }
    fn feed_next_write_word(&mut self);
    /// Move the disk on under the head: a word of a track encoded from sectors,
    /// or a cell of a raw one. Returns the CCKs until the next.
    fn feed_next_mfm_word(&mut self) -> u16;
    /// The CIA E clock, which also times the floppy drives.
    fn e_clock_hz(&self) -> u64 {
        match self.agnus().region {
            AgnusRegion::Pal => PAL_SYSTEM_TICK_HZ / CIA_E_CLOCK_DIVISOR,
            AgnusRegion::Ntsc => NTSC_SYSTEM_TICK_HZ / CIA_E_CLOCK_DIVISOR,
        }
    }
    /// CCKs between rotational MFM words at the selected region and ADKCON
    /// rate.
    ///
    /// A 12,668-byte DD track at 300 RPM advances one byte about every 56 PAL
    /// CCKs, hence 112 CCKs per word. NTSC's faster colour clock makes that
    /// 113 CCKs. This is ADKCON.FAST's normal 2 µs MFM rate. Clearing FAST
    /// selects the 4 µs GCR-compatible clock and doubles the interval.
    fn disk_word_cck_interval(&self) -> u16 {
        const ADKCON_FAST: u16 = 0x0100;
        let mfm_fast = match self.agnus().region {
            AgnusRegion::Pal => 112,
            AgnusRegion::Ntsc => 113,
        };
        if self.paula().adkcon() & ADKCON_FAST != 0 {
            mfm_fast
        } else {
            mfm_fast * 2
        }
    }
    fn refresh_cia_a_external_inputs(&mut self);
    /// The parallel port, and whatever is plugged into it.
    fn parallel_port(&self) -> &ParallelPort;
    /// The same, for the E clock and its device to change.
    fn parallel_port_mut(&mut self) -> &mut ParallelPort;
    /// One E-clock count at the parallel port. The device sees the levels on
    /// CIA-A port B; its `ACK*` is CIA-A's `FLAG*`, and its BUSY, POUT and SEL
    /// are on CIA-B port A.
    fn clock_parallel_port(&mut self) {
        let data = self.cia_a().port_b_output();
        let e_clock_hz = self.e_clock_hz();
        let lines = self.parallel_port().control_lines();
        if self.parallel_port_mut().clock(data, e_clock_hz) {
            self.cia_a_mut().flag_falling_edge();
        }
        let after = self.parallel_port().control_lines();
        if after != lines {
            self.cia_b_mut().set_external_a(after);
        }
    }
    /// Tick the variant's *own* CPU after loading IPL — `Cpu68000` for
    /// OCS / ECS, `Cpu68020` for AGA. Kept per-variant so it is not
    /// routed through the Deref base (which would silently impose 68000
    /// timing on the 68020).
    fn tick_cpu_with_ipl(&mut self);
    /// Record the level Paula encodes as a system tick ends, in the output
    /// stage that delays it on its way to the CPU's IPL pins.
    fn end_paula_ipl_tick(&mut self);
    /// Blitter interrupts between Agnus and Paula's INTREQ.
    fn blitter_interrupt_stage_mut(&mut self) -> &mut crate::BlitterInterruptStage;
    /// The CPU bus-cycle chip-select chain. Per-variant: the A1200 adds a
    /// Gayle arm. Returns the response the addressed chip drove.
    fn dispatch_bus(&mut self, tx: &BusTransaction) -> BusResponse;
    /// Optional MC68020/MC68030 dynamic-sized responder.
    ///
    /// Returning `None` retains the legacy byte/word compatibility dispatch
    /// for this phase. Variants opt in only where both port width and lane
    /// behaviour are evidence-backed.
    fn dispatch_sized_bus(&mut self, tx: &SizedBusTransaction) -> Option<SizedBusResponse> {
        let _ = tx;
        None
    }
    /// Optional accelerator-local dynamic-sized responder.
    ///
    /// This runs before motherboard arbitration and before 32-bit CPU
    /// addresses are projected onto the Amiga's 24-bit bus.
    fn dispatch_local_sized_bus(&mut self, tx: &SizedBusTransaction) -> Option<SizedBusResponse> {
        let _ = tx;
        None
    }
    /// Optional accelerator-local compatibility responder.
    ///
    /// Instruction fetches currently use the shared word-shaped bus surface
    /// even on MC68020/MC68030 processors.
    fn dispatch_local_bus(&mut self, tx: &BusTransaction) -> Option<BusResponse> {
        let _ = tx;
        None
    }
    /// Optional timing state for non-local cycles crossing an asynchronous
    /// accelerator's synchronized motherboard bridge.
    fn motherboard_bridge_mut(&mut self) -> Option<&mut SynchronizedMotherboardBridge> {
        None
    }
    /// Apply the external-device reset asserted by the CPU's RESET
    /// instruction.
    ///
    /// The shared driver consumes the processor output after every active-CPU
    /// edge. Variants reset evidence-backed board and peripheral state here;
    /// processor and RAM state remain intact.
    fn reset_external_devices_from_cpu(&mut self) {}
    /// Project a processor address onto the motherboard bus.
    ///
    /// Stock MC68000 machines expose 24 address bits and therefore mask the
    /// shared core's `u32` address. Full-address accelerators override this to
    /// reject addresses that their bridge does not forward.
    fn motherboard_address(&self, address: u32) -> Option<u32> {
        Some(address & 0x00FF_FFFF)
    }
    /// The custom-register offset a CPU cycle at `addr24` selects, if any.
    ///
    /// Per-variant because each board decides which apertures mirror the
    /// `$DFFxxx` register window.
    fn cpu_custom_register_offset(&self, addr24: u32) -> Option<u16>;

    /// Whether board glue makes this address contend regardless of which
    /// device, if any, answers it.
    fn cpu_board_uses_chip_bus(&self, _addr24: u32) -> bool {
        false
    }

    /// The gap this board keeps between the processor's chip-bus cycles.
    ///
    /// `None` on a board where only DMA makes the processor wait. Only the
    /// A1200's stock 68EC020 has one
    /// (`decisions/amiga-chip-bus-register-wait.md`).
    fn chip_bus_spacing_mut(&mut self) -> Option<&mut ChipBusSpacing> {
        None
    }

    /// Whether a motherboard CPU cycle at `addr24` runs on the chip bus,
    /// and so can only use a cell that DMA leaves free.
    ///
    /// Agnus asserts DBR* for each DMA cycle. That stops processor chip-RAM
    /// cycles and, through the same multiplexer, custom-register cycles:
    /// "During a device DMA cycle, the multiplexer prevents the processor
    /// from doing a register access by asserting the DBR* line"
    /// (*A500/A2000 Technical Reference Manual*, 1987). Slow ("ranger")
    /// RAM is "arbitrated by the same gate that controls Chip memory, [so]
    /// the custom chips can block processor access to slow memory"
    /// (*Amiga Hardware Reference Manual*, 3rd edition, chapter 1). The
    /// A2000 board PAL in the Technical Reference Manual shows the same
    /// gating: `/RGAE` for `$C00000-$D7FFFF` and `$DC0000-$DFFFFF` waits
    /// for DBR negated just as `/RE` does for chip RAM.
    ///
    /// Reads with OVL set land in ROM, which is off the chip bus; writes
    /// always reach chip RAM.
    fn cpu_cycle_uses_chip_bus(&self, addr24: u32, is_read: bool) -> bool {
        const CHIP_RAM_TOP: u32 = 0x20_0000;
        const SLOW_RAM_BASE: u32 = 0xC0_0000;
        let chip_ram = addr24 < CHIP_RAM_TOP && (!is_read || !self.memory().overlay());
        let slow_ram = addr24
            .checked_sub(SLOW_RAM_BASE)
            .is_some_and(|offset| (offset as usize) < self.memory().slow_ram_size());
        chip_ram
            || slow_ram
            || self.cpu_board_uses_chip_bus(addr24)
            || self.cpu_custom_register_offset(addr24).is_some()
    }

    // ---------- the shared body (provided) ----------

    /// One machine tick (master / 4 = half-CCK). The unified per-CCK
    /// loop: beam events → copper → blitter / audio / sprite DMA → disk
    /// → Denise pixel → CIA E-clock → CIA /IRQ inputs → CPU bus + tick.
    fn tick(&mut self) {
        let crossed_boundary = self.advance_cpu_domain(false);
        debug_assert!(!crossed_boundary);
    }

    /// Advance until one instruction boundary is crossed or the current
    /// system tick completes.
    ///
    /// Returning at a boundary may leave processor edges pending in the
    /// current system tick. A subsequent call to this method or [`Self::tick`]
    /// consumes those edges before advancing the chipset again.
    #[must_use]
    fn advance_to_cpu_boundary(&mut self) -> bool {
        self.advance_cpu_domain(true)
    }

    /// Shared implementation behind normal machine ticks and exact
    /// instruction stepping.
    fn advance_cpu_domain(&mut self, stop_at_cpu_boundary: bool) -> bool {
        if self.cpu_domain_phase().is_idle() {
            let phase = self.cck_phase();
            let bitplane_dma_fetch_plane = None;
            let mut serviced_bitplane = None;

            // ── CCK-granular events (phase 0 only) ───────────────────
            if phase == 0 {
                // Deliver only requests from the preceding CCK, before DMA
                // retirement can schedule another audio interrupt.
                self.paula_mut().begin_audio_cck();
                if self.blitter_interrupt_stage_mut().begin_cck() {
                    self.paula_mut().raise(IntSource::Blit);
                }
                // Per-CCK bus-use observations remain valid across both
                // master/4 phases. Clear them only as a new CCK begins.
                self.agnus_mut().reset_disk_bus_usage();
                self.agnus_mut().reset_sprite_bus_usage();
                self.agnus_mut().reset_blitter_cck_bus_state();

                self.copper_mut().bus_used_this_cck = false;
                // Advance the beam.
                self.advance_agnus_cck();

                // Retire retained RGA timing traffic before output. The
                // outgoing descriptor remains visible to the single Agnus
                // slot authority for both CPU phases, even after claiming it.
                // Other transfer adapters join this same boundary as they
                // are connected; no unsupported request may disappear.
                // Registered do_cck samples PT/MOD before handle_rga_out.
                // An overlapping address must see the register input, not
                // a pointer result produced by this CCK's outgoing service.
                if let Some(reservation) = self.agnus_mut().begin_dma_cck() {
                    self.agnus_mut().sample_bitplane_dma_address(reservation);
                }
                if let Some(transfer) = self.agnus_mut().claim_dma_service() {
                    match transfer.target {
                        DmaTransferTarget::Strobe(strobe) => {
                            self.agnus_mut().service_refresh_dma();
                            self.service_paula_timing_strobe(strobe);
                            self.service_denise_timing_strobe(strobe)
                        }
                        DmaTransferTarget::DisplayRefresh {
                            reservation,
                            fixed_register,
                            ..
                        } => {
                            self.agnus_mut().service_combined_refresh_dma(transfer);
                            let register = reservation.rga_register() & fixed_register;
                            match reservation.channel {
                                emu198x_commodore_agnus_ocs::DisplayDmaChannel::Bitplane(_)
                                    if (0x110..0x120).contains(&register) =>
                                {
                                    serviced_bitplane = Some(transfer)
                                }
                                emu198x_commodore_agnus_ocs::DisplayDmaChannel::Sprite {
                                    ..
                                } if (0x140..0x180).contains(&register) => {
                                    self.service_addressed_sprite_dma(transfer)
                                }
                                _ => self.agnus_mut().service_displaced_display_dma(transfer),
                            }
                        }
                        DmaTransferTarget::Display {
                            reservation:
                                emu198x_commodore_agnus_ocs::DisplayDmaReservation {
                                    channel:
                                        emu198x_commodore_agnus_ocs::DisplayDmaChannel::Bitplane(_),
                                    ..
                                },
                            ..
                        } => serviced_bitplane = Some(transfer),
                        DmaTransferTarget::Display {
                            reservation:
                                emu198x_commodore_agnus_ocs::DisplayDmaReservation {
                                    channel:
                                        emu198x_commodore_agnus_ocs::DisplayDmaChannel::HeldSprite {
                                            ..
                                        },
                                    ..
                                },
                            ..
                        } => self.agnus_mut().service_held_sprite_dma(),
                        DmaTransferTarget::Display { .. } => {
                            self.service_addressed_sprite_dma(transfer)
                        }
                        DmaTransferTarget::Copper { instruction_word } => {
                            let word = self.memory().read_chip_ram_word(transfer.address);
                            if let Some((reg, val)) = self.copper_mut().service_dma_fetch(
                                instruction_word,
                                transfer.address,
                                word,
                            ) {
                                self.push_copper_move_log((
                                    self.tick_count() / TICKS_PER_CCK,
                                    self.agnus().vpos,
                                    self.agnus().hpos,
                                    reg,
                                    val,
                                ));
                                self.dispatch_copper_write(reg, val);
                            }
                        }
                        DmaTransferTarget::Blitter { .. }
                        | DmaTransferTarget::BlitterInternal { .. }
                        | DmaTransferTarget::BlitterFinalWrite { .. } => {
                            let outcome = self.service_blitter_dma(transfer);
                            self.agnus_mut()
                                .record_blitter_cck_bus_state(false, outcome.bus_used);
                            if outcome.interrupt {
                                // Service follows admission by one CCK.
                                self.blitter_interrupt_stage_mut().finish(1);
                            }
                        }
                        DmaTransferTarget::Audio { channel, reload } => {
                            let word = self.memory().read_chip_ram_word(transfer.address);
                            self.paula_mut().service_audio_dma_word(
                                channel,
                                transfer.address,
                                reload,
                                word,
                            );
                        }
                        DmaTransferTarget::Disk { write, .. } => {
                            // Agnus admitted Paula's request one CCK ago. A
                            // processor that is not synchronised to C1, such
                            // as the A1200's 68EC020, can write DSKLEN in
                            // between. Re-arming empties Paula's FIFO and may
                            // change direction or end the transfer, so Paula
                            // may have no word to give or take. The cell
                            // stays Agnus's, but no word moves: no chip-RAM
                            // write, no length count, and DSKPT advances only
                            // after an accepted transfer
                            // (decisions/amiga-disk-dma-fifo-arbitration.md).
                            let moved = if write {
                                let word = self.memory().read_chip_ram_word(transfer.address);
                                self.paula_mut().accept_disk_write_dma_slot(word)
                            } else if let Some(word) = self.paula_mut().service_disk_read_dma_slot()
                            {
                                self.memory_mut().write_word(transfer.address, word);
                                self.record_disk_dma_memory_write(transfer.address, word);
                                true
                            } else {
                                false
                            };
                            if moved {
                                self.agnus_mut().dsk_pt = transfer.address.wrapping_add(2);
                            }
                            self.agnus_mut().record_disk_bus_usage(true);
                        }
                        DmaTransferTarget::Refresh => self.agnus_mut().service_refresh_dma(),
                    }
                }

                self.agnus_mut().admit_timing_strobe();

                // CIA-B TICK is wired to /HSYNC. Agnus exposes the current
                // fixed-sync, counter-visible approximation after the raw
                // sync edge and CIA input delay.
                if self.agnus().fixed_sync_cia_b_tod_event() {
                    self.cia_b_mut().tod_pulse();
                }

                // CIA-A TICK is wired to /VSYNC rather than VERTB. Until
                // the sync waveform and 8520 input delay are modelled
                // independently, Agnus exposes the fixed-sync,
                // counter-visible event.
                if self.agnus().fixed_sync_cia_a_tod_event() {
                    self.cia_a_mut().tod_pulse();
                }

                // The automatic COP1LC strobe is a separate Agnus event.
                // It comes when the beam enters line zero, before that
                // line's timing strobe tells Paula to raise VERTB. A
                // separate predicate keeps later VSYNC/TOD timing work from
                // moving the Copper restart with the CIA event.
                let copper_dma = self.agnus().dma_enabled(bits::DMACON_COPEN);
                if self.agnus().fixed_sync_copper_restart_event() {
                    self.copper_mut().vertical_blank_restart(copper_dma);
                } else {
                    self.copper_mut().complete_pending_jump(copper_dma);
                }

                // Freeze Agnus's physical ownership plan before the Copper
                // runs. A MOVE may change DMACON, BPLCON0 or another DMA
                // register immediately, but it cannot retroactively reassign
                // the cell that carried the MOVE to another DMA channel.
                let bus_plan = self.agnus_bus_plan();
                self.agnus_mut().record_dma_service_plan(bus_plan);

                // A stock 68000's access shares this cell with whatever DMA
                // left free, and takes effect with it: before the next
                // requests are formed and before Denise draws the cell.
                self.service_c1_access();

                // Admission uses the retained future address cell, independently
                // of the outgoing service owner held for both CPU phases.
                self.generate_display_dma();
                if let Some(target) = self
                    .agnus()
                    .fixed_dma_admission(self.paula().disk_dma_slot_request_mask())
                {
                    let request = match target {
                        DmaTransferTarget::Audio { channel, .. } => self
                            .paula()
                            .audio_dma_request(channel)
                            .map(
                                |(address, reload)| emu198x_commodore_agnus_ocs::DmaTransfer {
                                    target: DmaTransferTarget::Audio { channel, reload },
                                    address,
                                },
                            ),
                        DmaTransferTarget::Disk { slot, .. } => {
                            Some(emu198x_commodore_agnus_ocs::DmaTransfer {
                                target: DmaTransferTarget::Disk {
                                    slot,
                                    write: self.paula().disk_write_dma_slot_requested(),
                                },
                                address: self.agnus().dsk_pt & 0x001F_FFFE,
                            })
                        }
                        DmaTransferTarget::Refresh => {
                            Some(emu198x_commodore_agnus_ocs::DmaTransfer {
                                target,
                                address: self.agnus().refresh_dma_pointer(),
                            })
                        }
                        _ => unreachable!("non-fixed request in DMAL"),
                    };
                    if let Some(request) = request {
                        let admitted = if matches!(request.target, DmaTransferTarget::Refresh) {
                            self.agnus_mut().admit_refresh_dma(request)
                        } else {
                            self.agnus_mut().admit_dma_transfer(request)
                        };
                        assert!(admitted, "fixed DMA collided with a display address");
                    }
                }
                let vpos = self.vertical_count();
                let hpos = self.agnus().hpos;
                let copper_free = self.agnus().copper_dma_admission_available();
                let busy = self.agnus().blitter_busy_copper();
                if self.agnus().dma_enabled(bits::DMACON_COPEN)
                    && let Some(request) =
                        self.copper_mut()
                            .request_dma_cck(vpos, hpos, copper_free, busy)
                {
                    assert!(self.agnus_mut().admit_dma_transfer(request));
                }
                if self.copper_wrap_cell_available()
                    && let Some(request) = self.copper().request_wrap_cell()
                {
                    assert!(self.agnus_mut().admit_dma_transfer(request));
                }
                let blitter_free = self.agnus().dma_pipeline().address().is_none()
                    && self.agnus().dma_enabled(bits::DMACON_BLTEN);
                // A waiting processor holds the blitter off unless the blitter
                // has priority or needs no bus cell. An idle one asks for nothing.
                let blitter_proceeds = blitter_free
                    && self.agnus().blitter_busy
                    && (!self.cpu_blitter_slowdown_asserted()
                        || self.agnus().blitter_nasty_active()
                        || !self.agnus().next_blitter_progress_uses_bus());
                let outcome = self.agnus_mut().admit_blitter_dma_cck(blitter_proceeds);
                if outcome.interrupt {
                    self.blitter_interrupt_stage_mut().finish(0);
                }
                let dmacon = self.agnus().dmacon;
                self.audio_tick_cck(dmacon, None);

                self.paula_mut().tick_serial_cck();

                // ── Paula disk engine — DSKBYTR byte-latch + WORDEQUAL
                // delay. Ticked once per CCK. Paula owns the DMA arm
                // flip-flop, FIFO, word countdown, WORDSYNC gate and DSKBLK
                // interrupt; the machine layer supplies memory and media
                // movement at the two independently clocked boundaries.
                self.paula_mut().tick_disk_cck();

                // ── Rotational stream ↔ Paula FIFO ──────────────────
                // The encoded track moves independently of disk DMA cells.
                // In read mode, a paced word enters Paula's three-word FIFO.
                // In write mode, a paced word leaves it for the drive. Agnus
                // alone moves words between that FIFO and chip RAM above.
                let write_stream_active = self.paula().disk_write_stream_active();
                if write_stream_active || self.drives().read_data_available() {
                    if self.track_pacer() <= 1 {
                        let interval = if write_stream_active {
                            self.feed_next_write_word();
                            self.disk_word_cck_interval()
                        } else {
                            self.feed_next_mfm_word()
                        };
                        self.set_track_pacer(interval);
                    } else {
                        self.set_track_pacer(self.track_pacer() - 1);
                    }
                } else {
                    self.set_track_pacer(0);
                }
            }

            // ── Per-tick: Denise pixel + fetch/reload at phase 0 ────
            self.denise_tick_with_dma(phase, bitplane_dma_fetch_plane, serviced_bitplane);

            // ── CIA E-clock: every 10 master/4 ticks = master/40 ────
            self.set_e_clock_phase(self.e_clock_phase() + 1);
            if self.e_clock_phase() >= CIA_E_CLOCK_DIVISOR {
                self.set_e_clock_phase(0);
                self.cia_a_mut().phi2_pulse();
                self.cia_b_mut().phi2_pulse();
                if self.parallel_port().needs_clock() {
                    self.clock_parallel_port();
                }

                // Floppy drives run at E-clock rate (same rate as CIA
                // internal ticks). CIA-B PRB updates the control pins on
                // writes; the E-clock phase advances every fitted drive's
                // mechanical state and feeds status back onto CIA-A PRA.
                // CIA-B FLAG pin is wired to the floppy /INDEX pulse on the
                // Amiga; a selected drive emits one index pulse per revolution.
                let e_clock_hz = self.e_clock_hz();
                if self.drives_mut().tick(e_clock_hz) {
                    self.cia_b_mut().flag_falling_edge();
                }
                self.refresh_cia_a_external_inputs();

                // Keyboard controller — detect CIA-A CRA bit 6 (SPMODE)
                // rising edge as the host handshake, then tick the state
                // machine and inject the next serial byte (if any).
                const CRA_SPMODE: u8 = 0x40;
                let spmode = self.cia_a().cra() & CRA_SPMODE != 0;
                if spmode && !self.prev_cia_a_spmode() {
                    self.keyboard_mut().handshake();
                }
                self.set_prev_cia_a_spmode(spmode);
                if let Some(byte) = self.keyboard_mut().tick() {
                    self.cia_a_mut().receive_serial_byte(byte);
                }
            }

            // ── Paula's level-sensitive CIA interrupt inputs ─────────
            // The CIA and expansion interrupt outputs share the active-
            // low INT2* and INT6* inputs. While either CIA holds its line
            // active, Paula must keep or make the corresponding request
            // visible. Clearing INTREQ alone therefore only has a bounded
            // effect; reading the CIA ICR releases the CIA contribution.
            // Exact Paula sampling phase is not yet modelled.
            let cia_a_irq = self.cia_a().irq_active();
            if cia_a_irq {
                self.paula_mut().raise(IntSource::Ports);
            }
            self.set_prev_cia_a_irq(cia_a_irq);

            let cia_b_irq = self.cia_b().irq_active();
            if cia_b_irq {
                self.paula_mut().raise(IntSource::Exter);
            }
            self.set_prev_cia_b_irq(cia_b_irq);

            // ── CPU clock domain ─────────────────────────────────────
            // The chipset remains on the master/4 system clock. Stock 68000
            // machines emit one edge here, an A1200 emits two, and an
            // asynchronous accelerator emits the exact rational number
            // retained by CpuClock.
            let cpu_edges = self.cpu_clock_mut().edges_for_tick();
            self.cpu_domain_phase_mut().begin_tick(cpu_edges);

            // A stopped or sub-system-clock processor can emit no edge in a
            // particular tick. There is no partial CPU phase to retain.
            if cpu_edges == 0 {
                self.finish_system_tick();
                return false;
            }
        }

        // Bus inputs are serviced before every CPU edge. The retained domain
        // phase supplies a motherboard admission slot only to the first edge,
        // including when execution resumes after an instruction-step stop.
        while let Some(motherboard_slot) = self.cpu_domain_phase_mut().take_edge() {
            let instruction_starts = self.cpu_base().instruction_starts;
            self.service_cpu_bus_with_motherboard_slot(motherboard_slot);
            self.tick_cpu_with_ipl();
            if self.cpu_base().reset_out {
                self.cpu_base_mut().reset_out = false;
                self.reset_external_devices_from_cpu();
            }
            if self.cpu_base().instruction_starts != instruction_starts {
                self.record_cpu_boundary();
                if stop_at_cpu_boundary {
                    if self.cpu_domain_phase().is_idle() {
                        self.finish_system_tick();
                    }
                    return true;
                }
            }
        }

        self.finish_system_tick();
        false
    }

    /// Complete the chipset bookkeeping for a system tick whose CPU edges
    /// have all been consumed.
    fn finish_system_tick(&mut self) {
        debug_assert!(self.cpu_domain_phase().is_idle());
        let ticks_per_second = match self.agnus().region {
            AgnusRegion::Pal => PAL_SYSTEM_TICK_HZ,
            AgnusRegion::Ntsc => NTSC_SYSTEM_TICK_HZ,
        };
        self.rtc_mut().advance_system_ticks(1, ticks_per_second);
        self.end_paula_ipl_tick();
        self.set_tick_count(self.tick_count() + 1);
        self.set_cck_phase(self.cck_phase() ^ 1);
    }

    /// Complete one CPU bus cycle: DTACK timing, chip-RAM arbitration,
    /// autovector, then the per-variant chip-select dispatch. Shared
    /// across variants — the only per-variant part is [`dispatch_bus`].
    ///
    /// [`dispatch_bus`]: AmigaDriver::dispatch_bus
    fn service_cpu_bus(&mut self) {
        self.service_cpu_bus_with_motherboard_slot(true);
    }

    /// The cycle count of the active processor's chip-bus cycle, if it has
    /// reached its response point and is waiting for the bus.
    fn cpu_mature_chip_bus_request_cycles(&self) -> Option<u8> {
        let cpu = self.cpu_base();
        let State::BusCycle {
            addr,
            fc,
            is_read,
            cycle_count,
            ..
        } = &cpu.state
        else {
            return None;
        };
        if *cycle_count < 2
            || *fc == FunctionCode::InterruptAck
            || !matches!(cpu.bus_status, BusStatus::Wait)
            || self.c1_bus_sync().answer_pending()
        {
            return None;
        }

        let addr24 = self.motherboard_address(*addr)?;
        self.cpu_cycle_uses_chip_bus(addr24, *is_read)
            .then_some(*cycle_count)
    }

    /// Whether Agnus sees blitter slowdown (/BLS) from a waiting processor
    /// when it admits the next CCK's blitter cycle.
    ///
    /// With BLTPRI clear, "the DMA manager will monitor the 68000 cycle
    /// requests. If the 68000 is unsatisfied for three consecutive memory
    /// cycles, the blitter will release the bus for one cycle" (*Amiga
    /// Hardware Reference Manual*, 3rd edition, chapter 6). DMACON's BLTPRI
    /// "disables /BLS pin, preventing micro from stealing any bus cycles"
    /// (appendix A). Every refused cycle counts, whichever DMA took it.
    ///
    /// Admission at this CCK decides the next one. The blitter releases it
    /// only to a processor that DMA also refuses in this CCK: one that gets
    /// this cell no longer needs the next. A refused memory cycle is a CCK
    /// that the processor was already waiting for when it began; a request
    /// that matures mid-CCK arrives after that cycle was given out. The
    /// refusals are then the earlier CCKs whose start found the processor
    /// waiting, plus this one.
    ///
    /// A pending bus cycle is one uninterrupted request, so its waiting time
    /// is the consecutive-refusal count: no separate counter is kept.
    ///
    /// A stock 68000 cycle synchronised to C1 competes for the cell of each
    /// CCK that begins once it has reached cycle 2
    /// (`decisions/amiga-cpu-bus-cycles-sync-to-c1.md`). Counted in ticks from
    /// cycle 2, that is `(cycle_count - 2) / 2 + 1` cells, this one included.
    ///
    /// Any other processor polls once per CPU edge from its response point
    /// and competes for the current cell; behind an accelerator bridge the
    /// bridge counts refused motherboard slots instead. Of the refused ticks
    /// counted back from here, every second one began a CCK.
    fn cpu_blitter_slowdown_asserted(&mut self) -> bool {
        let Some(cycle_count) = self.cpu_mature_chip_bus_request_cycles() else {
            return false;
        };
        if !self.chip_bus_cell_held_by_dma() {
            return false;
        }
        let refused_cells = if self.cpu_is_stock_c1_processor() {
            u64::from(cycle_count - 2) / 2 + 1
        } else if let Some(bridge) = self.motherboard_bridge_mut() {
            u64::from(bridge.refused_access_slots()) / 2 + 1
        } else {
            let clock = *self.cpu_clock_mut();
            let edges_per_tick = (clock.numerator() / clock.denominator()).max(1);
            u64::from(cycle_count - 2).div_ceil(edges_per_tick) / 2 + 1
        };
        // A CCK the processor let pass to keep its own spacing was not refused
        // by DMA.
        let cck = self.tick_count() / TICKS_PER_CCK;
        let open_cells = self
            .chip_bus_spacing_mut()
            .map_or(u64::MAX, |spacing| spacing.ccks_open(cck));
        refused_cells.min(open_cells) >= BLITTER_SLOWDOWN_REFUSED_CCKS
    }

    /// Whether DMA holds this CCK's chip-bus cell, so that a processor
    /// chip-bus cycle must wait.
    ///
    /// Agnus owns the chip bus during DMA slots. The plan's explicit CPU
    /// grant includes blitter-nasty ownership, which raw
    /// `slot_owner == Cpu` does not. The copper is special: Agnus grants it
    /// every even free cell, but a parked (WAIT) or throttled copper does not
    /// actually drive the bus, so those cells fall through to the CPU
    /// (matching real Agnus / vAmiga's busOwner). A copper-granted cell is
    /// therefore held only when the copper truly fetched it this CCK
    /// (`bus_used_this_cck`).
    fn chip_bus_cell_held_by_dma(&self) -> bool {
        let bus_plan = self
            .agnus()
            .dma_service_plan()
            .unwrap_or_else(|| self.agnus_bus_plan());
        // A sprite control fetch can latch a new VSTOP and make a fresh
        // plan no longer show the request that consumed this CCK. Keep
        // actual sprite use authoritative until the next CCK rather than
        // retroactively granting the same bus cell to the CPU.
        let blitter_holds_bus = if self.agnus().blitter_cck_bus_state_recorded() {
            self.agnus().blitter_bus_used_this_cck() || self.agnus().blitter_nasty_owned_this_cck()
        } else {
            // Test/backdoor and other direct service callers may not have
            // run the phase-0 DMA body. Preserve the general live-plan
            // invariant in that case.
            matches!(bus_plan.slot_owner, SlotOwner::Cpu) && !bus_plan.cpu_chip_bus_granted
        };
        self.agnus().disk_bus_used_this_cck()
            || self.agnus().sprite_bus_used_this_cck()
            || blitter_holds_bus
            || self.copper().bus_used_this_cck
            || match bus_plan.slot_owner {
                // Blitter ownership for the current CPU/free cell is
                // represented by the two pre-service/actual-use latches
                // above. Re-reading the live blitter request here could see
                // the next line operation and retroactively consume a
                // bus-free ONEDOT would-be-write cell.
                SlotOwner::Cpu | SlotOwner::Copper => false,
                _ => true,
            }
    }

    /// Whether the board synchronises this motherboard cycle to C1.
    ///
    /// On a stock 68000 every on-board DTACK source (chip RAM, slow RAM,
    /// custom registers, ROM and $E00000-$FFFFFF, which includes the
    /// interrupt acknowledge) is gated by C1 and C3. CIA cycles are VPA
    /// cycles on the E clock instead. Accelerated and 68020 processors keep
    /// their own answer point. See
    /// `decisions/amiga-cpu-bus-cycles-sync-to-c1.md`.
    fn cpu_cycle_synchronises_to_c1(
        &mut self,
        addr24: u32,
        is_read: bool,
        fc: FunctionCode,
    ) -> bool {
        if !self.cpu_is_stock_c1_processor() {
            return false;
        }
        fc == FunctionCode::InterruptAck
            || addr24 >= 0x00E0_0000
            || self.cpu_cycle_uses_chip_bus(addr24, is_read)
    }

    /// Whether the processor is a stock 68000 on the motherboard clock, with
    /// no accelerator bridge: the only one whose cycles synchronise to C1.
    fn cpu_is_stock_c1_processor(&mut self) -> bool {
        let bridged = self.motherboard_bridge_mut().is_some();
        let clock = *self.cpu_clock_mut();
        crate::c1_sync::stock_c1_processor(self.cpu_base(), bridged, clock)
    }

    /// Make a stock 68000's C1-synchronised access, if one is waiting and DMA
    /// left this CCK's cell free. Runs once per CCK, before Denise's output.
    fn service_c1_access(&mut self) {
        debug_assert_eq!(self.cck_phase(), C1_ACCESS_CCK_PHASE);
        if !self.cpu_is_stock_c1_processor() {
            return;
        }
        let State::BusCycle {
            addr,
            fc,
            is_read,
            is_word,
            data,
            cycle_count: 2..,
            ..
        } = self.cpu_base().state
        else {
            return;
        };
        if !matches!(self.cpu_base().bus_status, BusStatus::Wait)
            || self.c1_bus_sync().answer_pending()
        {
            return;
        }
        if fc == FunctionCode::InterruptAck {
            self.c1_bus_sync_mut()
                .defer_answer(interrupt_acknowledge_status(addr));
            return;
        }
        let Some(addr24) = self.motherboard_address(addr) else {
            return;
        };
        if !self.cpu_cycle_synchronises_to_c1(addr24, is_read, fc)
            || (self.cpu_cycle_uses_chip_bus(addr24, is_read) && self.chip_bus_cell_held_by_dma())
        {
            return;
        }
        let tx = BusTransaction {
            addr: addr24,
            is_read,
            is_word,
            data: data.unwrap_or(0),
        };
        let response = self.dispatch_bus(&tx);
        let status = self.motherboard_bus_response_status(&tx, response);
        self.c1_bus_sync_mut().defer_answer(status);
    }

    /// Service one active-CPU edge.
    ///
    /// `motherboard_slot` is true once per Amiga system tick. Stock machines
    /// ignore it; asynchronous accelerator bridges use it to admit at most one
    /// non-local completion on the slower motherboard clock.
    fn service_cpu_bus_with_motherboard_slot(&mut self, motherboard_slot: bool) {
        // Most edges find no cycle, or one that is not due an answer. Settle
        // those before copying anything out of the CPU.
        let cpu = self.cpu_base_mut();
        let State::BusCycle { cycle_count, .. } = cpu.state else {
            return;
        };
        // The shared compatibility cycle reaches its response point at
        // cycle 2. Complete on the first eligible poll at or after that
        // point and hold the result steady.
        if cycle_count < 2 {
            cpu.bus_status = BusStatus::Wait;
            return;
        }
        if matches!(
            cpu.bus_status,
            BusStatus::Ready(_) | BusStatus::ReadySized { .. } | BusStatus::Error
        ) {
            return;
        }

        // Snapshot the bus-cycle parameters out of the CPU state so we
        // can mutate self.memory and other chips without borrowing the
        // CPU mutably across helper boundaries.
        let bus_info = {
            let cpu = self.cpu_base();
            match &cpu.state {
                State::BusCycle {
                    addr,
                    fc,
                    is_read,
                    is_word,
                    data,
                    cycle_count,
                    ..
                } => Some((
                    *addr,
                    *fc,
                    *is_read,
                    *is_word,
                    *data,
                    *cycle_count,
                    cpu.active_bus_transfer
                        .map(|_| (cpu.bus_transfer_size, cpu.bus_data_out)),
                )),
                _ => None,
            }
        };
        let Some((addr, fc, is_read, is_word, data, cycle_count, sized_phase)) = bus_info else {
            return;
        };

        if self.c1_bus_sync().answer_pending() {
            // The access was made at the start of this CCK. Its answer comes
            // one tick later, so the cycle ends two clocks after the access
            // whether or not it waited.
            if self.cck_phase() != C1_ACCESS_CCK_PHASE
                && let Some(status) = self.c1_bus_sync_mut().take_answer()
            {
                self.cpu_base_mut().bus_status = status;
            } else {
                self.cpu_base_mut().bus_status = BusStatus::Wait;
            }
            return;
        }

        // Accelerator-local responders see the full processor address and
        // complete before motherboard synchronization or chip-bus
        // arbitration. CPU-space cycles such as interrupt acknowledge never
        // reach ordinary memory decoders. MC68020/MC68030 data operands
        // retain their SIZ value; instruction fetches use the compatibility
        // hook below.
        if fc != FunctionCode::InterruptAck {
            if let Some((remaining, sized_data)) = sized_phase {
                let tx = SizedBusTransaction {
                    addr,
                    is_read,
                    remaining,
                    data: sized_data,
                };
                if let Some(response) = self.dispatch_local_sized_bus(&tx) {
                    self.cpu_base_mut().bus_status = BusStatus::ReadySized {
                        data: response.data,
                        port: response.port,
                    };
                    return;
                }
            }

            let local_tx = BusTransaction {
                addr,
                is_read,
                is_word,
                data: data.unwrap_or(0),
            };
            if let Some(response) = self.dispatch_local_bus(&local_tx) {
                self.apply_local_bus_response(&local_tx, response);
                return;
            }
        }

        if let Some(bridge) = self.motherboard_bridge_mut() {
            match bridge.poll(motherboard_slot) {
                MotherboardBridgeAction::Wait => {
                    self.cpu_base_mut().bus_status = BusStatus::Wait;
                    return;
                }
                MotherboardBridgeAction::Complete(status) => {
                    self.cpu_base_mut().bus_status = status;
                    return;
                }
                MotherboardBridgeAction::Access => {}
            }
        }

        // Autovectored interrupts: the current shared compatibility path
        // collapses the board's VPA/AVEC response and the CPU's internal
        // vector generation into Ready(24 + level). Ready does not describe
        // literal DTACK and bus data for this cycle. The MC68000-shaped
        // address carries the accepted level on A3-A1; live IPL may have
        // changed by the time this bus cycle is serviced.
        if fc == FunctionCode::InterruptAck {
            if self.cpu_is_stock_c1_processor() {
                self.cpu_base_mut().bus_status = BusStatus::Wait;
                return;
            }
            let status = interrupt_acknowledge_status(addr);
            self.complete_motherboard_response(status);
            return;
        }

        // Chip-bus arbitration: CPU chip-bus accesses stall to the next
        // cell the concrete chipset plan leaves to the CPU (see
        // `chip_bus_cell_held_by_dma`). The board can require arbitration
        // even where no device answers (see `cpu_cycle_uses_chip_bus`).
        let Some(addr24) = self.motherboard_address(addr) else {
            self.complete_motherboard_response(BusStatus::Error);
            return;
        };
        let is_chip_bus_access = self.cpu_cycle_uses_chip_bus(addr24, is_read);
        if self.cpu_cycle_synchronises_to_c1(addr24, is_read, fc)
            || (is_chip_bus_access && self.chip_bus_cell_held_by_dma())
        {
            self.cpu_base_mut().bus_status = BusStatus::Wait;
            return;
        }
        if is_chip_bus_access {
            let cck = self.tick_count() / TICKS_PER_CCK;
            if let Some(spacing) = self.chip_bus_spacing_mut() {
                if spacing.blocks(cck) {
                    self.cpu_base_mut().bus_status = BusStatus::Wait;
                    return;
                }
                spacing.record(cck);
            }
        }

        if let Some((remaining, sized_data)) = sized_phase {
            let tx = SizedBusTransaction {
                addr: addr24,
                is_read,
                remaining,
                data: sized_data,
            };
            if let Some(response) = self.dispatch_sized_bus(&tx) {
                self.complete_motherboard_response(BusStatus::ReadySized {
                    data: response.data,
                    port: response.port,
                });
                return;
            }
        }

        if self.cia_access_waits_for_e_clock(addr24, cycle_count) {
            self.cpu_base_mut().bus_status = BusStatus::Wait;
            return;
        }

        let tx = BusTransaction {
            addr: addr24,
            is_read,
            is_word,
            data: data.unwrap_or(0),
        };

        let response = self.dispatch_bus(&tx);
        let status = self.motherboard_bus_response_status(&tx, response);
        self.complete_motherboard_response(status);
    }

    /// Whether a CIA access must wait longer for the E clock.
    ///
    /// Every access in the board's CIA space (`cia_decoder`) is a VPA
    /// cycle, including one that selects neither CIA.
    ///
    /// Gary asserts VPA for the CIAs, so the 68000 runs a 6800-style cycle
    /// synchronised to the E clock (a tenth of the system clock), always
    /// ending at the same point in the E period. The MC68000 data sheet
    /// (1983, section 6.1) recognises VPA at the falling edge of S4; the
    /// best case is three clocks before E rises, the worst two (one E period
    /// later), and the data latches as E falls four clocks after it rose.
    /// The cycle is therefore 10 to 19 clocks. The answer ends the cycle one
    /// clock later, so it comes after at least nine clocks of the cycle.
    ///
    /// Where in the E period it ends is fitted: WinUAE (`cia_wait_pre` and
    /// `cia_wait_post`) and vAmiga (`Agnus::syncWithEClock`) place it six
    /// clocks after the CIAs count, and the access sees the count it
    /// coincides with, so the response waits for [`CIA_ACCESS_END_PHASE`].
    ///
    /// The cycle is timed in motherboard clocks. Behind an accelerator
    /// bridge (the GVP A530) the motherboard access is still a VPA cycle on
    /// the 68000 bus, so it waits the same way, counted in the bridge's
    /// motherboard slots; otherwise the processor's own cycle count is
    /// scaled to system ticks.
    ///
    /// The interrupt acknowledge is not such a cycle: Gary decodes it as a
    /// ROM read, and the Kickstart's last bytes hold the vector numbers.
    fn cia_access_waits_for_e_clock(&mut self, addr24: u32, cycle_count: u8) -> bool {
        if crate::cia::decode_cia_select(addr24, self.cia_decoder()).is_none() {
            return false;
        }
        let elapsed_ticks = if let Some(bridge) = self.motherboard_bridge_mut() {
            u64::from(bridge.admitted_slots())
        } else {
            let clock = *self.cpu_clock_mut();
            if !clock.numerator().is_multiple_of(clock.denominator()) {
                return false;
            }
            let edges_per_tick = (clock.numerator() / clock.denominator()).max(1);
            u64::from(cycle_count) / edges_per_tick
        };
        !(elapsed_ticks >= CIA_E_CLOCK_DIVISOR - 1 && self.e_clock_phase() == CIA_ACCESS_END_PHASE)
    }

    /// Apply one accelerator-local compatibility response without changing
    /// motherboard floating-bus residue.
    fn apply_local_bus_response(&mut self, tx: &BusTransaction, response: BusResponse) {
        let status = Self::bus_response_status(tx, response);
        self.cpu_base_mut().bus_status = status;
    }

    /// Convert one motherboard chip-select response into CPU input, and keep
    /// the word it left on the chip bus.
    ///
    /// ROM, the CIAs and Fast RAM answer on the processor's own data bus.
    /// The A500 service manual (1987) names the two `D[15:0]`, "Processor
    /// Data (68000)", and `DRD[15:0]`, "DRAM Data (DRAM, chips)".
    fn motherboard_bus_response_status(
        &mut self,
        tx: &BusTransaction,
        response: BusResponse,
    ) -> BusStatus {
        if !self.cpu_cycle_uses_chip_bus(tx.addr, tx.is_read) {
            // The chip bus keeps the word it had.
        } else if !tx.is_read {
            self.memory_mut().set_last_bus_value(tx.data);
        } else {
            match response {
                BusResponse::Word(word) => self.memory_mut().set_last_bus_value(word),
                BusResponse::Byte(byte) => self.memory_mut().set_last_bus_value(u16::from(byte)),
                BusResponse::WriteAck => {}
            }
        }
        Self::bus_response_status(tx, response)
    }

    /// Apply the canonical compatibility byte-lane rule exactly once.
    fn bus_response_status(tx: &BusTransaction, response: BusResponse) -> BusStatus {
        if !tx.is_read {
            return BusStatus::Ready(0);
        }
        let value = match response {
            BusResponse::Byte(b) => u16::from(b),
            BusResponse::Word(w) => {
                if tx.is_word {
                    w
                } else if tx.addr & 1 == 0 {
                    (w >> 8) & 0xFF
                } else {
                    w & 0xFF
                }
            }
            BusResponse::WriteAck => 0, // unreachable on reads
        };
        BusStatus::Ready(value)
    }

    /// Deliver a motherboard response directly on stock machines or retain
    /// it in an accelerator bridge until the return synchronization slot.
    fn complete_motherboard_response(&mut self, status: BusStatus) {
        if let Some(bridge) = self.motherboard_bridge_mut() {
            bridge.latch_response(status);
            self.cpu_base_mut().bus_status = BusStatus::Wait;
        } else {
            self.cpu_base_mut().bus_status = status;
        }
    }
}
