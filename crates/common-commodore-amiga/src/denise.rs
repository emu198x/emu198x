//! Denise — board-level wrapper, generic over the Denise chip variant.
//!
//! Register + pixel-pipeline state lives in the concrete chip
//! (`emu198x_commodore_denise_ocs::DeniseOcs` for OCS, `emu198x_commodore_denise_ecs::DeniseEcs`
//! for ECS, future variants for AGA Lisa / CD32). This module is the
//! narrow wiring layer that the machine uses to:
//!
//!   - dispatch custom-register writes into the chip's `write_word`
//!     (BPLCON0/1/2, CLXCON, BPL*DAT, SPR*, COLOR00..COLOR31),
//!   - drive the per-CCK bitplane DMA fetch + shift-load cycle that
//!     the chip leaves to the caller,
//!   - copy the chip's per-pixel output into the board's own ARGB
//!     framebuffer for display.
//!
//! DDF / legacy OCS DIW decoding helpers (`ddf_window`,
//! `diw_vertical_window`) live here; Agnus owns the DMA and vertical-window
//! decisions, while Denise retains its own horizontal window registers.
//! The live vertical gate is supplied by the concrete
//! Agnus/Alice variant so ECS/AGA `DIWHIGH` and comparator-latch state
//! cannot be lost through an OCS base view. The per-CCK DMA slot schedule
//! itself lives in Agnus's `current_slot` / `cck_bus_plan` (#30).
//!
//! HIRES / HAM / EHB / DPF / sprites / collisions all flow through
//! the chip's `output_pixel_with_beam_and_playfield_gate` unchanged.

use crate::denise_chip::DeniseChip;
#[cfg(test)]
use crate::denise_chip::HorizontalDiwComparatorPhase;
use crate::denise_counter::{DeniseHorizontalCounter, DeniseStrobe};
use crate::denise_run::DeferredRun;
use crate::denise_thread::{BlankingRule, Drawing};
use crate::denise_window::DeniseWindow;
use crate::memory::Memory;

/// Display dimensions for PAL Standard (line-doubled, lores → 4:3).
///
/// 576 lines is the 288 a PAL set shows, doubled because this framebuffer
/// holds both interlaced fields — which is why `MachineCore::display` states
/// `lines_per_tv_height` as 576 and not 288.
///
/// 768 is **deliberately a little wider than a set's window**: the hires clock
/// of 14.18758 MHz over 52.0 µs is 738 pixels, so this holds about fifteen
/// each side that a television hides. 768 is the standard PAL-hires overscan
/// figure the Amiga world uses, and the tooling around this core — including
/// the catalogue's committed frame hashes — is built on it. The #1054 audit
/// reads it as 104%; see
/// `decisions/the-framebuffer-is-the-sets-window.md`.
pub const FB_WIDTH: u32 = 768;
/// Same retained raster window at Lisa's 35 ns sample clock.
pub const SUPERHIRES_FB_WIDTH: u32 = FB_WIDTH * 2;
pub const FB_HEIGHT: u32 = 576;

/// One Agnus-granted bitplane transfer for the current CCK.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BitplaneDmaFetch {
    pub plane: u8,
    pub width_words: u8,
}

/// Memory input for the existing output tick. The granted path remains until
/// automatic reservations are connected; serviced input never resamples PT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitplaneDmaInput {
    Granted(BitplaneDmaFetch),
    Serviced(emu198x_commodore_agnus_ocs::DmaTransfer),
}

/// One bitplane transfer crossing the normal (one-CCK) Denise RGA stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PendingBitplaneDma {
    pub plane: u8,
    pub width_words: u8,
    pub words: [u16; 4],
}

/// External horizontal-blank levels for one lores output tick; the OCS
/// Denise crate owns the type, re-exported here.
pub use emu198x_commodore_denise_ocs::HorizontalBlanking;

/// Display signals composed by the concrete machine around the shared Denise
/// renderer for one output tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeniseOutputSignals {
    vertical_diw_active: bool,
    horizontal_blanking: HorizontalBlanking,
}

impl DeniseOutputSignals {
    /// Compose enhanced display signals at the machine boundary.
    #[must_use]
    pub const fn new(vertical_diw_active: bool, horizontal_blanking: HorizontalBlanking) -> Self {
        Self {
            vertical_diw_active,
            horizontal_blanking,
        }
    }

    /// Compose the OCS-compatible output path with no programmable horizontal
    /// blanking.
    #[must_use]
    pub const fn unblanked(vertical_diw_active: bool) -> Self {
        Self::new(vertical_diw_active, HorizontalBlanking::disabled())
    }
}

/// Display context retained while the horizontal counter has wrapped but
/// Denise is still completing the preceding raster row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct PriorLineRasterContext {
    vpos: u16,
    line_ccks: u16,
    /// Linear scan position at physical wrap, retained through counter reset.
    horizontal_origin: u16,
    /// Raw Agnus field count while this physical line was current.
    vbl_count: u64,
    ddf_start: Option<u16>,
    pipeline_y: u32,
    vertical_diw_active: bool,
    /// `None` writes both line-doubled rows. Interlaced fields retain the
    /// selected row offset (`0` for LOF, `1` for the alternate field).
    interlace_row: Option<u8>,
}

/// Side-effect-free view of the preceding physical line retained while Denise
/// completes its post-wrap raster tail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DenisePriorLineRasterDiagnosticSnapshot {
    pub vpos: u16,
    pub line_ccks: u16,
    pub vbl_count: u64,
    pub ddf_start: Option<u16>,
    pub pipeline_y: u32,
    pub vertical_diw_active: bool,
    pub interlace_row: Option<u8>,
}

/// Complete bounded view of mutable line state owned by the board-level
/// Denise wrapper.
///
/// The concrete chip pipeline is exposed by its own diagnostic snapshot. The
/// framebuffer remains available through [`Denise::framebuffer`] and is not
/// copied into this snapshot.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DeniseBoardPipelineDiagnosticSnapshot {
    pub horizontal_counter: DeniseHorizontalCounter,
    pub horizontal_diw_active: bool,
    pub horizontal_window: DeniseWindow,
    pub bytes_this_line: u32,
    pub last_begin_line: Option<u16>,
    pub prior_line_raster: Option<DenisePriorLineRasterDiagnosticSnapshot>,
    /// Early-stage COLOR writes waiting for the current output tick to retire.
    pub pending_early_writes: Vec<DenisePendingRegisterWrite>,
    pub pending_bitplane_dma: Option<PendingBitplaneDma>,
}

/// One Denise/Lisa register write retained until the early output stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DenisePendingRegisterWrite {
    /// Custom-register offset in the `$DFFxxx` window.
    pub register: u16,
    /// Word presented to the display chip.
    pub value: u16,
}

/// Decode a DIWSTRT/DIWSTOP register pair into the effective vertical
/// display window `[vstart, vstop)` in absolute line numbers.
///
/// Per HRM 3rd ed., Table 3-9 and the surrounding "Setting the
/// Display Window" prose:
///
/// - VSTART is the low 8 bits of DIWSTRT's high byte; bit 8 is
///   implicitly 0 (VSTART is in the upper half of the frame).
/// - VSTOP is the low 8 bits of DIWSTOP's high byte; bit 8 is
///   **the complement of bit 7** ("forcing the MSB of the stop
///   position to be the complement of the next MSB"). So a byte
///   value >=$80 means VSTOP is in the upper half (bit 8 = 0),
///   and <$80 means VSTOP is in the lower half (bit 8 = 1,
///   i.e. add $100).
#[must_use]
pub fn diw_vertical_window(diwstrt: u16, diwstop: u16) -> (u16, u16) {
    let vstart = (diwstrt >> 8) & 0xFF;
    let vstop_byte = (diwstop >> 8) & 0xFF;
    let vstop = if vstop_byte & 0x80 != 0 {
        vstop_byte
    } else {
        vstop_byte | 0x100
    };
    (vstart, vstop)
}

/// Decode a DDFSTRT/DDFSTOP register pair into a CCK-aligned fetch
/// window `[ddf_start, ddf_stop)`. The low 2 bits of each register
/// are forced to zero per HRM — fetch block boundaries must align to
/// 4 CCKs for lores. This helper only decodes register values; runtime
/// comparator history and fixed hardware limits belong to Agnus.
#[must_use]
pub fn ddf_window(ddfstrt: u16, ddfstop: u16) -> (u16, u16) {
    (ddfstrt & 0x00FC, ddfstop & 0x00FC)
}

/// Board-level Denise wrapper, generic over the concrete chip
/// variant via [`DeniseChip`]. Each per-chipset machine crate
/// instantiates this with its specific Denise type
/// (`Denise<DeniseOcs>`, `Denise<DeniseEcs>`, future `Denise<DeniseAga>`).
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(bound(serialize = "C: serde::Serialize"))]
#[serde(bound(deserialize = "C: serde::de::DeserializeOwned"))]
pub struct Denise<C: DeniseChip> {
    /// The concrete Denise chip — owns BPLCON1/2, COLOR palette,
    /// sprite registers, shift registers, HAM prev-RGB, collision
    /// state.
    pub ocs: C,
    /// ARGB8888 framebuffer at the chip's fixed retained sample clock.
    /// Lisa keeps four samples per lores period; OCS/ECS keep two. The
    /// non-interlaced output duplicates composed samples onto two rows.
    /// Physical aspect ratio is supplied by the runtime's sample clock.
    pub framebuffer: Vec<u32>,
    /// Bytes fetched on the current line (used to decide when to
    /// apply the end-of-line modulo).
    bytes_this_line: u32,
    /// vpos of the most recent `begin_beam_line()` call — guards
    /// against multiple resets per line.
    pub(crate) last_begin_line: Option<u16>,
    /// Previous physical line retained through the post-wrap interval before
    /// Denise reaches fixed HBLANK start and begins the new display line.
    pub(crate) prior_line_raster: Option<PriorLineRasterContext>,
    /// COLOR writes cross Denise's early RGA stage after the current output
    /// tick. Lisa then applies its own one-hires-sample palette-output delay.
    pub(crate) pending_early_writes: Vec<DenisePendingRegisterWrite>,
    pub(crate) pending_bitplane_dma: Option<PendingBitplaneDma>,
    pub(crate) horizontal_counter: DeniseHorizontalCounter,
    /// Set/reset by horizontal DIW equality, independent of counter strobes.
    pub(crate) horizontal_diw_active: bool,
    pub(crate) horizontal_window: DeniseWindow,
    /// Output ticks still to be drawn. Empty outside a run window.
    #[serde(skip)]
    pub(crate) deferred: DeferredRun,
    /// How a board works out blanking when its chip can't from the registers
    /// alone. Set by the board before each run window.
    #[serde(skip)]
    pub(crate) blanking_rule: Option<BlankingRule<C>>,
    /// Where the chip is drawn from a queue, if not here.
    #[serde(skip)]
    pub(crate) drawing: Drawing<C>,
}

/// What Denise's output takes from Agnus, all of which usually holds for a
/// whole line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LineInputs {
    pub(crate) vpos: u16,
    pub(crate) line_ccks: u16,
    pub(crate) vertical_diw_active: bool,
    pub(crate) dma_stages_started: bool,
    pub(crate) bplcon0: u16,
    pub(crate) fmode: u16,
    pub(crate) dmacon: u16,
    pub(crate) vstart: u16,
    pub(crate) ddf_start: Option<u16>,
    pub(crate) lof: bool,
    pub(crate) vbl_count: u64,
}

impl LineInputs {
    /// Whether all inputs are equal, without a branch for each: this runs on
    /// every output tick.
    #[inline]
    pub(crate) fn same_as(&self, other: &Self) -> bool {
        let differs = (self.vpos ^ other.vpos)
            | (self.line_ccks ^ other.line_ccks)
            | (self.bplcon0 ^ other.bplcon0)
            | (self.fmode ^ other.fmode)
            | (self.dmacon ^ other.dmacon)
            | (self.vstart ^ other.vstart)
            | (self.ddf_start.unwrap_or(u16::MAX) ^ other.ddf_start.unwrap_or(u16::MAX))
            | u16::from(self.vertical_diw_active ^ other.vertical_diw_active)
            | u16::from(self.dma_stages_started ^ other.dma_stages_started)
            | u16::from(self.lof ^ other.lof);
        differs == 0 && self.vbl_count == other.vbl_count
    }

    pub(crate) fn new(
        agnus: &emu198x_commodore_agnus_ocs::Agnus,
        vertical_diw_active: bool,
        line_ccks: u16,
    ) -> Self {
        Self {
            vpos: agnus.vpos,
            line_ccks,
            vertical_diw_active,
            dma_stages_started: agnus.dma_pipeline().stages_started(),
            bplcon0: agnus.bplcon0,
            fmode: agnus.fmode,
            dmacon: agnus.dmacon,
            vstart: diw_vertical_window(agnus.diwstrt, agnus.diwstop).0,
            ddf_start: agnus.ddf_start_match(),
            lof: agnus.lof,
            vbl_count: agnus.vbl_count,
        }
    }
}

impl<C: DeniseChip> Default for Denise<C> {
    fn default() -> Self {
        Self::new()
    }
}

impl<C: DeniseChip> Denise<C> {
    /// Width at this chip's native retained output sample clock.
    pub const FRAMEBUFFER_WIDTH: u32 = FB_WIDTH * C::OUTPUT_SAMPLES_PER_LORES / 2;

    #[must_use]
    pub fn new() -> Self {
        Self {
            framebuffer: vec![0xFF00_0000; (Self::FRAMEBUFFER_WIDTH * FB_HEIGHT) as usize],
            ..Self::without_framebuffer()
        }
    }

    /// A chip that will never be drawn with.
    pub(crate) fn without_framebuffer() -> Self {
        Self {
            ocs: C::new(),
            framebuffer: Vec::new(),
            bytes_this_line: 0,
            last_begin_line: None,
            prior_line_raster: None,
            pending_early_writes: Vec::new(),
            pending_bitplane_dma: None,
            horizontal_counter: DeniseHorizontalCounter::default(),
            horizontal_diw_active: false,
            horizontal_window: DeniseWindow::default(),
            deferred: DeferredRun::default(),
            blanking_rule: None,
            drawing: Drawing::default(),
        }
    }

    /// Whether no line-wrap modulo is owed for words fetched without Agnus's
    /// staged transfers.
    pub(crate) fn has_no_line_modulo(&self) -> bool {
        self.bytes_this_line == 0
    }

    /// CPU or debugger write to a Denise-owned custom register after the
    /// current output tick. Window writes enter the normal RGA stage;
    /// other registers retain their concrete-chip propagation rules, including
    /// Lisa's one-hires-sample COLOR delay.
    pub fn write_word(&mut self, offset: u16, val: u16) {
        if self.queue_write(offset, val) {
            return;
        }
        self.catch_up();
        if !self.horizontal_window.queue_write(
            offset,
            val,
            false,
            C::SUPPORTS_DIWHIGH,
            C::OUTPUT_SAMPLES_PER_LORES == 4,
        ) {
            self.ocs.write_word(offset, val);
        }
    }

    /// Copper write to a Denise-owned custom register before the current
    /// output tick. OCS colour is visible on that tick; ECS and Lisa retain
    /// their separately measured display-side stages. Other registers keep
    /// their existing concrete-chip propagation rules.
    pub fn write_word_before_output_tick(&mut self, offset: u16, val: u16) {
        if self.queue_write_before_output(offset, val) {
            return;
        }
        self.catch_up();
        if self.horizontal_window.queue_write(
            offset,
            val,
            true,
            C::SUPPORTS_DIWHIGH,
            C::OUTPUT_SAMPLES_PER_LORES == 4,
        ) {
            return;
        }
        if (0x0180..=0x01BE).contains(&offset) && offset.is_multiple_of(2) {
            if !self.ocs.write_color_before_output_tick(offset, val) {
                self.pending_early_writes.push(DenisePendingRegisterWrite {
                    register: offset,
                    value: val,
                });
            }
        } else {
            self.ocs.write_word(offset, val);
        }
    }

    /// DENISEID register read ($DFF07C). Each chip variant returns
    /// its own marker — KS uses the value to discriminate OCS / ECS
    /// / AGA at boot.
    #[must_use]
    pub fn deniseid(&self) -> u16 {
        self.ocs.deniseid()
    }

    /// CLXDAT register read ($DFF00E) — latched sprite/playfield
    /// collision bits, cleared on read, with the fixed high bit set.
    /// The concrete chip keeps only the underlying collision latch.
    pub fn read_clxdat(&mut self) -> u16 {
        self.settled_chip().read_clxdat() | 0x8000
    }

    /// Non-destructive CLXDAT read for the debug / inspection bus
    /// (`&self`); does not clear the latch.
    #[must_use]
    pub fn peek_clxdat(&self) -> u16 {
        self.ocs.peek_clxdat() | 0x8000
    }

    /// Framebuffer dimensions (width, height).
    #[must_use]
    pub fn framebuffer_size(&self) -> (u32, u32) {
        (Self::FRAMEBUFFER_WIDTH, FB_HEIGHT)
    }

    /// Read-only framebuffer access.
    #[must_use]
    pub fn framebuffer(&self) -> &[u32] {
        &self.framebuffer
    }

    /// Inspect board-owned line and raster-tail state without advancing the
    /// renderer or copying framebuffer pixels.
    #[must_use]
    pub fn board_pipeline_diagnostic_snapshot(&self) -> DeniseBoardPipelineDiagnosticSnapshot {
        DeniseBoardPipelineDiagnosticSnapshot {
            horizontal_counter: self.horizontal_counter,
            horizontal_diw_active: self.horizontal_diw_active,
            horizontal_window: self.horizontal_window.clone(),
            bytes_this_line: self.bytes_this_line,
            last_begin_line: self.last_begin_line,
            prior_line_raster: self.prior_line_raster.map(|prior| {
                DenisePriorLineRasterDiagnosticSnapshot {
                    vpos: prior.vpos,
                    line_ccks: prior.line_ccks,
                    vbl_count: prior.vbl_count,
                    ddf_start: prior.ddf_start,
                    pipeline_y: prior.pipeline_y,
                    vertical_diw_active: prior.vertical_diw_active,
                    interlace_row: prior.interlace_row,
                }
            }),
            pending_early_writes: self.pending_early_writes.clone(),
            pending_bitplane_dma: self.pending_bitplane_dma,
        }
    }

    /// Validate saved DMA, horizontal-counter and window-delivery stages.
    pub fn validate_pending_bitplane_dma(&self) -> Result<(), String> {
        self.horizontal_counter.validate()?;
        self.horizontal_window
            .validate(C::SUPPORTS_DIWHIGH, C::OUTPUT_SAMPLES_PER_LORES == 4)?;
        if let Some(pending) = self.pending_bitplane_dma
            && (pending.plane >= 8 || !matches!(pending.width_words, 1 | 2 | 4))
        {
            return Err("invalid pending Denise bitplane DMA transfer".into());
        }
        Ok(())
    }

    /// Capture the timing strobe actually delivered by the shared RGA service.
    pub fn service_timing_strobe(&mut self, strobe: DeniseStrobe) {
        if self.queue_strobe(strobe) {
            return;
        }
        self.catch_up();
        self.horizontal_counter.service_strobe(strobe);
    }

    /// Deliver the normal-stage strobe before composing chip blanking levels.
    /// Called once per output tick by boards with a strobe-driven blank latch;
    /// `begin_counter_output_tick` then consumes this same retained descriptor.
    pub fn prepare_output_timing_strobe(&mut self) {
        if let Some(strobe) = self.horizontal_counter.output_strobe() {
            self.ocs
                .retire_timing_strobe(crate::denise_counter::timing_strobe(strobe));
        }
    }

    /// Comparison position for the output tick about to run. Blanking
    /// selectors consume this same counter, independently of host storage.
    #[must_use]
    pub const fn output_comparator_position(&self) -> u16 {
        self.horizontal_counter.position()
    }

    /// Standalone endpoint calls provide a beam coordinate directly; a
    /// connected machine always obtains comparisons from the strobe counter.
    #[must_use]
    pub fn output_comparator_position_for(
        &self,
        agnus: &emu198x_commodore_agnus_ocs::Agnus,
        phase: u8,
    ) -> u16 {
        if agnus.dma_pipeline().stages_started() {
            self.output_comparator_position()
        } else {
            agnus.hpos * 2 + u16::from(phase)
        }
    }

    /// Next comparison value, including the pending live counter reset.
    /// Standalone endpoints retain their directly supplied beam coordinates.
    #[must_use]
    pub fn next_output_comparator_position_for(
        &self,
        agnus: &emu198x_commodore_agnus_ocs::Agnus,
        phase: u8,
    ) -> u16 {
        if agnus.dma_pipeline().stages_started() {
            self.horizontal_counter.next_comparison_position()
        } else {
            (self.output_comparator_position_for(agnus, phase) + 1) & 511
        }
    }

    /// Start an existing lores output tick in Denise's counter domain.
    pub fn begin_counter_output_tick(&mut self) -> u16 {
        self.horizontal_counter
            .begin_output_tick(C::RESETS_COUNTER_ON_EQUALISATION)
    }

    /// Commit this tick's counter state on the existing output clock.
    pub fn end_counter_output_tick(&mut self) {
        self.horizontal_counter.end_output_tick();
    }

    /// Number of fields whose final displayed raster row is complete.
    ///
    /// Agnus increments `vbl_count` when its raw counters enter line zero,
    /// before Denise has consumed the post-wrap CCKs that still belong to the
    /// preceding displayed row. Hold that increment back while the retained
    /// context came from an older raw field. Ordinary carries between lines
    /// have the same count as Agnus and therefore do not affect this value.
    #[must_use]
    pub fn completed_display_field_count(&self, vbl_count: u64) -> u64 {
        let previous_field_pending = self
            .prior_line_raster
            .is_some_and(|prior| prior.vbl_count.checked_add(1) == Some(vbl_count));
        vbl_count.saturating_sub(u64::from(previous_field_pending))
    }

    /// Read one COLOR palette entry from the chip.
    #[must_use]
    pub fn color(&self, idx: usize) -> u16 {
        if idx < 32 { self.ocs.palette()[idx] } else { 0 }
    }

    /// Tick one master/4 period (= 1 lores pixel, = half a CCK).
    /// `phase` selects which half of the CCK this tick belongs to:
    ///   - `0`: first lores pixel of the CCK. CCK-boundary events
    ///     (fetch, end-of-line modulo, HBLANK-start reset) fire here.
    ///   - `1`: second lores pixel of the CCK.
    ///
    /// `line_ccks` is the actual length of the current physical line from the
    /// outermost Agnus or Alice variant. Denise needs it to project physical
    /// positions after counter wrap onto the preceding displayed row.
    ///
    /// Every tick advances the chip's shift register by the mode-
    /// appropriate number of source pixels and writes one lores pixel
    /// (pixel-doubled) to the framebuffer when the beam is inside the
    /// display window.
    pub fn tick(
        &mut self,
        phase: u8,
        bitplane_dma_fetch: Option<BitplaneDmaFetch>,
        vertical_diw_active: bool,
        agnus: &mut emu198x_commodore_agnus_ocs::Agnus,
        memory: &Memory,
        line_ccks: u16,
    ) {
        self.tick_with_output_signals(
            phase,
            bitplane_dma_fetch,
            DeniseOutputSignals::unblanked(vertical_diw_active),
            agnus,
            memory,
            line_ccks,
        );
    }

    /// Tick one master/4 period while applying a machine-composed external
    /// programmable-horizontal-blank signal to final video output.
    ///
    /// Pixel, HAM, sprite, and collision state still advances while blanking
    /// is active. Blanking replaces only the final external sample with
    /// opaque black.
    pub fn tick_with_output_signals(
        &mut self,
        phase: u8,
        bitplane_dma_fetch: Option<BitplaneDmaFetch>,
        output_signals: DeniseOutputSignals,
        agnus: &mut emu198x_commodore_agnus_ocs::Agnus,
        memory: &Memory,
        line_ccks: u16,
    ) {
        self.tick_with_dma_output_signals(
            phase,
            bitplane_dma_fetch.map(BitplaneDmaInput::Granted),
            output_signals,
            agnus,
            memory,
            line_ccks,
        );
    }

    /// Retire an addressed transfer on the ordinary output tick, then preserve
    /// its fetched words through the existing one-CCK normal RGA stage.
    pub fn tick_with_dma_output_signals(
        &mut self,
        phase: u8,
        bitplane_dma_fetch: Option<BitplaneDmaInput>,
        output_signals: DeniseOutputSignals,
        agnus: &mut emu198x_commodore_agnus_ocs::Agnus,
        memory: &Memory,
        line_ccks: u16,
    ) {
        assert!(
            phase == 0 || !matches!(bitplane_dma_fetch, Some(BitplaneDmaInput::Serviced(_))),
            "bitplane DMA serviced twice in a CCK"
        );
        let hpos = agnus.hpos;
        let mut fetched = None;
        if phase == 0 {
            // Bitplane fetch — the concrete Agnus/Alice grant already
            // incorporates DMA enable, DDF cadence, and its variant's
            // vertical display-window decode.
            fetched =
                bitplane_dma_fetch.map(|fetch| self.fetch_bitplane_words(fetch, agnus, memory));

            // End-of-line modulo — applied the moment hpos wraps to
            // zero (i.e. at the start of the next line).
            if hpos == 0 && self.bytes_this_line > 0 && agnus.dmacon & 0x0300 == 0x0300 {
                for p in 0..agnus.num_bitplanes() as usize {
                    let modulo = if p & 1 == 0 {
                        i32::from(agnus.bpl1mod)
                    } else {
                        i32::from(agnus.bpl2mod)
                    };
                    agnus.bpl_pt[p] = agnus.bpl_pt[p].wrapping_add(modulo as u32);
                }
                self.bytes_this_line = 0;
            }
        }
        let line = LineInputs::new(agnus, output_signals.vertical_diw_active, line_ccks);
        self.output_tick(
            phase,
            hpos,
            line,
            fetched,
            output_signals.horizontal_blanking,
        );
    }

    /// Whether this line keeps showing lores data past the vertical window.
    pub(crate) fn retains_lores_tail(line: &LineInputs) -> bool {
        C::RETAIN_LORES_PLAYFIELD_TAIL
            && line.dmacon & 0x0300 == 0x0300
            && line.fmode & 3 == 0
            && line.bplcon0 & 0x8040 == 0
    }

    /// Output one lores pixel and advance every Denise stage by one tick.
    pub(crate) fn output_tick(
        &mut self,
        phase: u8,
        hpos: u16,
        line: LineInputs,
        fetched: Option<PendingBitplaneDma>,
        horizontal_blanking: HorizontalBlanking,
    ) {
        let LineInputs {
            vpos,
            line_ccks,
            vertical_diw_active,
            dma_stages_started,
            bplcon0,
            vstart,
            ddf_start,
            lof,
            vbl_count,
            ..
        } = line;
        let denise_position = if dma_stages_started {
            self.output_comparator_position()
        } else {
            hpos * 2 + u16::from(phase)
        };
        self.begin_counter_output_tick();
        self.horizontal_window.begin_output_tick();

        let in_visible_line = vertical_diw_active;
        let retain_lores_tail = Self::retains_lores_tail(&line);
        const HBLANK_START_CCK: u16 = 0x12;
        // An ordinary DDFSTOP completes the active fetch unit containing
        // it and one additional unit; Agnus derives that unit from the
        // installed fetch mode. Agnus also owns fixed-limit termination
        // and passes only actual grants here.
        // Present the raw board mirror; Lisa retains a normal-stage copy
        // for serial output independently of Alice's DMA copy.
        self.ocs.sync_bplcon0_input(bplcon0);
        // Mirror interlace state: Agnus toggles `lof` each frame when
        // BPLCON0 LACE (bit 2) is set; Denise consumes both for
        // per-field row interleaving.
        let lace = (bplcon0 & 0x0004) != 0;
        self.ocs.set_interlace_active(lace);
        self.ocs.set_lof(lof);

        let retired_bitplane_dma = if phase == 0 {
            self.pending_bitplane_dma.take()
        } else {
            None
        };

        // ── CCK-boundary events (phase 0 only) ──────────────────
        if phase == 0 {
            // Host scan rows follow the physical signal, even if a collided
            // STRHOR leaves Denise's comparator counter free-running.
            if dma_stages_started && hpos >= HBLANK_START_CCK + 4 {
                self.prior_line_raster = None;
            }
            // Denise's display line begins at fixed HBLANK start, not when
            // Agnus's horizontal counter wraps. Until $12, physical pixels
            // still complete the preceding displayed row. Perform the
            // one-time line reset before servicing this CCK's fetch so an
            // enhanced-chipset DDF comparator coincident with the boundary
            // contributes to the new line rather than being cleared as
            // previous-line state.
            if hpos >= HBLANK_START_CCK && denise_position >= HBLANK_START_CCK * 2 {
                if !dma_stages_started {
                    self.prior_line_raster = None;
                }
                if in_visible_line && self.last_begin_line != Some(vpos) {
                    self.ocs.begin_beam_line();
                    self.last_begin_line = Some(vpos);
                } else if !in_visible_line
                    && !(retain_lores_tail
                        && self.last_begin_line == Some(vpos)
                        && ddf_start.is_some())
                {
                    // Lisa can still serialize the tail of a line it began
                    // before the vertical DMA stop.
                    self.last_begin_line = None;
                }
            }

            // Bitplane data that Agnus has just fetched for Denise.
            if let Some(fetched) = fetched {
                // WinUAE separates early BPL1DAT sprite enable from the copy;
                // the parallel-copy enable follows via normal RGA in idx1.
                if fetched.plane == 0 {
                    self.ocs.enable_sprites_from_bpl1dat();
                }
                self.pending_bitplane_dma = Some(fetched);
            }

            // Sprite DMA is serviced per colour-clock slot by the machine
            // (Agnus owns the control/data state machine + the SPRxPT
            // pointers; see `Agnus::service_sprite_dma_cyc`). The earlier
            // per-line implementation here advanced the pointer every line
            // — including idle and vblank lines — which desynced VSTART/
            // VSTOP from the data stream after the first control fetch, so
            // DMA-driven sprites never displayed (gap #162). The control/
            // data words land in this chip via the same `write_sprite_*`
            // helpers, so the render path is unchanged.
        }

        // ── Per-tick: output one lores pixel ────────────────────
        const VIEWPORT_H_START_CCK: u16 = 0x2C;
        const VIEWPORT_V_START_LINE: u16 = 0x19;
        const VIEWPORT_H_END_CCK: u16 = 0xEC;
        const VIEWPORT_V_END_LINE: u16 = 0x139;
        // A field shorter than the viewport never reaches its last lines: a
        // short field is 312 PAL or 262 NTSC lines, numbered from 0 (Amiga
        // Hardware Reference Manual, 1985, field table), and a VPOSW write can
        // make a short field follow long ones (#2497). The beam produces no
        // signal for those lines, so blank their rows instead of leaving what
        // an earlier, longer field drew there. The retained last-line context
        // still names the field that just ended.
        if phase == 0
            && hpos == 0
            && vpos == 0
            && let Some(prior) = self.prior_line_raster
        {
            let first_missing = prior.vpos.saturating_add(1).max(VIEWPORT_V_START_LINE);
            let row_offsets: &[u32] = match prior.interlace_row {
                Some(0) => &[0],
                Some(_) => &[1],
                None => &[0, 1],
            };
            for line in first_missing..VIEWPORT_V_END_LINE {
                let local_y = u32::from(line - VIEWPORT_V_START_LINE) * 2;
                for &row_offset in row_offsets {
                    let start = ((local_y + row_offset) * Self::FRAMEBUFFER_WIDTH) as usize;
                    let end = start + Self::FRAMEBUFFER_WIDTH as usize;
                    if let Some(row) = self.framebuffer.get_mut(start..end) {
                        row.fill(0xFF00_0000);
                    }
                }
            }
        }

        let pipeline_y = u32::from(vpos.saturating_sub(vstart)) * 2;
        let interlace_row = if lace {
            Some(if lof { 0 } else { 1 })
        } else {
            None
        };

        // Drawing's linear scan continues through a timing-strobe counter
        // reset. Retain the actual position at physical wrap until horizontal
        // blank starts the new row; comparisons still use Denise's counter.
        let projection = if let Some(prior) = self.prior_line_raster {
            Some((
                prior.vpos,
                prior.horizontal_origin.saturating_add(hpos * 2) / 2,
                prior.ddf_start,
                prior.pipeline_y,
                prior.vertical_diw_active,
                prior.interlace_row,
            ))
        } else {
            Some((
                vpos,
                if dma_stages_started {
                    hpos.saturating_sub(4)
                } else {
                    denise_position / 2
                },
                ddf_start,
                pipeline_y,
                in_visible_line,
                interlace_row,
            ))
        };

        let mut output_samples_advanced = false;
        if let Some((
            raster_vpos,
            raster_hpos,
            raster_ddf_start,
            raster_pipeline_y,
            raster_vertical_diw_active,
            raster_interlace_row,
        )) = projection
        {
            let in_viewport_h = (VIEWPORT_H_START_CCK..VIEWPORT_H_END_CCK).contains(&raster_hpos);
            let in_viewport_v = (VIEWPORT_V_START_LINE..VIEWPORT_V_END_LINE).contains(&raster_vpos);
            let pipeline_x = match raster_ddf_start {
                Some(start) if raster_hpos >= start => {
                    u32::from(raster_hpos - start) * 2 + u32::from(phase)
                }
                _ => 0,
            };

            // Horizontal visibility uses the extended Denise coordinate,
            // not the wrapped physical counter. This lets genuine bitplane
            // and sprite tails reach the right edge.
            let beam_x_lores = u32::from(denise_position);
            let horizontal_gates = self.horizontal_window.output_gates(
                &mut self.horizontal_diw_active,
                denise_position,
                C::OUTPUT_SAMPLES_PER_LORES == 4,
                self.ocs.horizontal_diw_comparator_phase(),
            );
            let border_gates = horizontal_gates.map(|gate| raster_vertical_diw_active && gate);

            // The Denise pipeline runs across the complete projected raster,
            // including positions outside the host framebuffer. Early DDF
            // windows can load and shift bitplane data before retained output
            // begins; pausing here would let a later fetch overwrite that
            // pending word. Only framebuffer storage is viewport-clipped.
            // The bitplane pipeline uses DDF-relative coordinates, while the
            // sprite comparator consumes the extended absolute beam position.
            //
            // Denise copies a BPL1DAT word into its shifters when its own
            // horizontal counter matches BPLCON1, so the copy keeps to a
            // 16-pixel grid fixed to that counter, not to DDFSTRT. The A500
            // photos of vAmigaTS Agnus/DDF/DDF ddf1, ddf3 and ddf5 show a lores
            // picture fetched from $3C starting where one fetched from $40
            // does (#2489). In hwstop1 and single1 DDFSTRT matches while a
            // fetch is already running, and the picture carries on unbroken
            // (#2490).
            let shift_load_x = beam_x_lores;
            let output = if !raster_vertical_diw_active
                && retain_lores_tail
                && self.last_begin_line == Some(raster_vpos)
                && raster_ddf_start.is_some()
            {
                C::output_pixel_with_retained_playfield
            } else {
                C::output_pixel_with_window_levels
            };
            let dbg = output(
                &mut self.ocs,
                pipeline_x,
                raster_pipeline_y,
                shift_load_x,
                raster_pipeline_y,
                beam_x_lores,
                u32::from(raster_vpos),
                horizontal_gates,
                raster_vertical_diw_active,
            );
            // Resolve all retained samples, including the odd 35 ns samples
            // that the hires transport used to discard. A slower source is
            // held for the corresponding number of output samples.
            // Super Denise draws super-hires with twice the samples its
            // frame keeps, and chooses their colours in pairs. Resolve them
            // all, then show each frame pixel as the mean of its two samples.
            // The frame cannot hold both, and keeping one would lose the other
            // pixel's colour. The mean is a choice about the frame, not a
            // fact about the chip.
            let kept = C::OUTPUT_SAMPLES_PER_LORES as usize;
            let samples = kept.max(usize::from(dbg.output_samples_per_fb_pixel));
            let mut playfield = [0; 4];
            let mut color = [0; 4];
            let mut sprite = [false; 4];
            if dbg.called && dbg.output_samples_per_fb_pixel != 0 {
                for sample in 0..samples {
                    let source = sample * usize::from(dbg.output_samples_per_fb_pixel) / samples;
                    playfield[sample] = dbg.quad_playfield_color_idx[source];
                    color[sample] = dbg.quad_color_idx[source];
                    sprite[sample] = dbg.quad_is_sprite[source];
                }
            }
            let mut composed_pixels = self
                .ocs
                .resolve_output_samples_argb(playfield, color, sprite, samples);
            if samples == kept * 2 {
                for pixel in 0..kept {
                    composed_pixels[pixel] =
                        mean_argb(composed_pixels[pixel * 2], composed_pixels[pixel * 2 + 1]);
                }
            }
            let samples = kept;
            output_samples_advanced = true;
            let border_blanking =
                border_gates.map(|gate| self.ocs.border_blanking_for_output(gate));

            if in_viewport_h && in_viewport_v {
                let local_y = u32::from(raster_vpos - VIEWPORT_V_START_LINE) * 2;
                let local_x = u32::from(raster_hpos - VIEWPORT_H_START_CCK) * 2 + u32::from(phase);
                let row_offsets: &[u32] = match raster_interlace_row {
                    Some(0) => &[0],
                    Some(_) => &[1],
                    None => &[0, 1],
                };

                for (dx, pixel) in composed_pixels.iter_mut().enumerate().take(samples) {
                    if border_blanking[dx * 4 / samples]
                        || horizontal_blanking
                            .contains_output_sample(dx as u8, C::OUTPUT_SAMPLES_PER_LORES)
                    {
                        *pixel = 0xFF00_0000;
                    }
                }
                // Non-interlaced rendering duplicates the already-composed
                // samples onto two host rows without advancing them twice.
                for &row_offset in row_offsets {
                    let dy = local_y + row_offset;
                    let start = (dy * Self::FRAMEBUFFER_WIDTH
                        + local_x * C::OUTPUT_SAMPLES_PER_LORES)
                        as usize;
                    if let Some(row) = self.framebuffer.get_mut(start..start + samples) {
                        row.copy_from_slice(&composed_pixels[..samples]);
                    }
                }
            }
        }

        // At startup there is no previous-line raster context for physical
        // positions before HBLANK start, so there is no bitplane or sprite
        // output to consume. Still advance the standalone colour-output
        // delay so a register write cannot remain pending indefinitely.
        if !output_samples_advanced {
            self.ocs
                .advance_color_output_samples(C::OUTPUT_SAMPLES_PER_LORES as u8);
        }

        // DMA owns the current Agnus slot, but its data reaches Denise's
        // normal RGA stage one CCK later. WinUAE drawing.cpp:
        // do_denise_cck consumes expand_drga at idx1 (current slot - 1),
        // and expand_drga handles BPLxDAT / bpldat_docopy. Making the
        // BPL1DAT copy eligible in the fetch slot lets scroll 13..15
        // select the preceding word, producing a 16-pixel wrap jump.
        // Retire after this tick's pixel: WinUAE tests the copy comparator
        // after output, while our chip checks before the following pixel.
        if let Some(pending) = retired_bitplane_dma {
            self.latch_bitplane_words(pending);
        }
        // COLOR writes become chip-visible only after this output tick. This
        // is Denise's early RGA stage; AGA Lisa's existing colour-output
        // delay remains inside `DeniseAga::handle_color_write`.
        for pending in self.pending_early_writes.drain(..) {
            self.ocs.write_word(pending.register, pending.value);
        }
        self.ocs.advance_early_color_output_pipeline();

        // Enhanced-chipset selector/comparator copies use the normal display
        // path and therefore advance independently of the early COLOR stage.
        self.ocs.advance_register_output_pipeline();

        // Capture after the terminal pixel has been composed. The following
        // physical line's pre-$12 interval will finish this displayed row.
        if phase == 1 && line_ccks != 0 && hpos.saturating_add(1) == line_ccks {
            self.prior_line_raster = Some(PriorLineRasterContext {
                vpos,
                line_ccks,
                horizontal_origin: if dma_stages_started {
                    line_ccks.saturating_sub(4) * 2
                } else {
                    denise_position + 1
                },
                vbl_count,
                ddf_start,
                pipeline_y,
                vertical_diw_active: in_visible_line,
                interlace_row,
            });
        }
        self.end_counter_output_tick();
    }

    /// Put fetched words in Denise's holding registers.
    pub(crate) fn latch_bitplane_words(&mut self, pending: PendingBitplaneDma) {
        let plane = usize::from(pending.plane);
        self.ocs.load_bitplane(plane, pending.words[0]);
        for &word in &pending.words[1..usize::from(pending.width_words)] {
            self.ocs.push_bpl_fifo(plane, word);
        }
        if plane == 0 {
            self.ocs.queue_shift_load_from_bpl1dat();
        }
    }

    /// Read the words a granted bitplane slot fetches, and step its pointer.
    pub(crate) fn fetch_bitplane_words(
        &mut self,
        fetch: BitplaneDmaInput,
        agnus: &mut emu198x_commodore_agnus_ocs::Agnus,
        memory: &Memory,
    ) -> PendingBitplaneDma {
        let (plane, width_words, addr, fmode, pointer_increment, legacy) = match fetch {
            BitplaneDmaInput::Granted(fetch) => (
                usize::from(fetch.plane),
                fetch.width_words,
                agnus.bpl_pt[usize::from(fetch.plane)],
                agnus.fmode,
                2 * i32::from(fetch.width_words),
                true,
            ),
            BitplaneDmaInput::Serviced(transfer) => {
                let (reservation, increment) = match transfer.target {
                    emu198x_commodore_agnus_ocs::DmaTransferTarget::Display {
                        reservation,
                        pointer_modulo,
                    } => (
                        reservation,
                        2 * i32::from(agnus.bpl_fetch_width()) + pointer_modulo,
                    ),
                    emu198x_commodore_agnus_ocs::DmaTransferTarget::DisplayRefresh {
                        reservation,
                        ..
                    } => (reservation, 0),
                    _ => panic!("non-display transfer passed to Denise bitplane service"),
                };
                let emu198x_commodore_agnus_ocs::DisplayDmaChannel::Bitplane(plane) =
                    reservation.channel
                else {
                    panic!("non-bitplane transfer passed to Denise bitplane service");
                };
                (
                    usize::from(plane),
                    agnus.bpl_fetch_width(),
                    transfer.address,
                    agnus.fmode,
                    increment,
                    false,
                )
            }
        };
        assert!(
            plane < 8 && matches!(width_words, 1 | 2 | 4),
            "invalid bitplane service"
        );
        let width = u32::from(width_words);
        let mut words = [0; 4];
        for (index, word) in words.iter_mut().take(width as usize).enumerate() {
            // Alice selects lanes within aligned bus transfers;
            // a word-aligned wide fetch need not read consecutive
            // words. FMODE=2 also repeats a 16-bit lane in page mode.
            // See the primary video-output observations and reference
            // custom.cpp::fetch32_bpl/fetch64.
            let index = index as u32;
            let word_addr = match width {
                2 => {
                    let lane = if addr & 2 != 0 {
                        2
                    } else if fmode & 2 != 0 {
                        0
                    } else {
                        index * 2
                    };
                    (addr & !3).wrapping_add(lane)
                }
                4 => {
                    let pair = if addr & 4 != 0 { 4 } else { (index / 2) * 4 };
                    let lane = if addr & 2 != 0 { 2 } else { (index % 2) * 2 };
                    (addr & !7).wrapping_add(pair + lane)
                }
                _ => addr.wrapping_add(index * 2),
            };
            *word = memory.read_chip_ram_word(word_addr);
        }
        agnus.bpl_pt[plane] = addr.wrapping_add(pointer_increment as u32);
        // Staged transfers include their captured terminal MOD. Only
        // the legacy path still needs the line-wrap fallback below.
        if legacy {
            self.bytes_this_line += 2 * width;
        }
        PendingBitplaneDma {
            plane: plane as u8,
            width_words,
            words,
        }
    }
}

/// The mean of two opaque colours, channel by channel.
const fn mean_argb(a: u32, b: u32) -> u32 {
    (a & b) + (((a ^ b) & 0xFEFE_FEFE) >> 1)
}

#[cfg(test)]
fn rgb12_to_argb(c12: u16) -> u32 {
    let r = ((c12 >> 8) & 0xF) as u32;
    let g = ((c12 >> 4) & 0xF) as u32;
    let b = (c12 & 0xF) as u32;
    let r8 = (r << 4) | r;
    let g8 = (g << 4) | g;
    let b8 = (b << 4) | b;
    0xFF00_0000 | (r8 << 16) | (g8 << 8) | b8
}

#[cfg(test)]
mod tests {
    #[test]
    fn lost_strobe_does_not_move_the_physical_host_scan() {
        use super::{Denise, DeniseOutputSignals, FB_WIDTH};
        use crate::memory::Memory;
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ocs::DeniseOcs;

        for counter_ticks in [0, 140, 510] {
            let mut agnus = Agnus::new();
            agnus.hpos = 60;
            agnus.vpos = 50;
            assert!(agnus.begin_dma_cck().is_none());
            let mut denise = Denise::<DeniseOcs>::new();
            for _ in 0..counter_ticks {
                denise.begin_counter_output_tick();
                denise.end_counter_output_tick();
            }
            denise.ocs.set_palette(0, 0xABC);
            for _ in 0..4 {
                denise.ocs.advance_register_output_pipeline();
            }
            let memory = Memory::new(vec![0; 256 * 1024]);
            denise.tick_with_dma_output_signals(
                0,
                None,
                DeniseOutputSignals::unblanked(false),
                &mut agnus,
                &memory,
                227,
            );
            // The retained PAL scan origin is h4; counters affect chip
            // comparisons, while the physical output sample has a fixed x.
            let x = (60 - 4 - 0x2C) * 4;
            let y = (50 - 0x19) * 2;
            assert_eq!(
                denise.framebuffer[(y * FB_WIDTH + x) as usize],
                0xFFAA_BBCC,
                "host sample moved with the chip counter at {counter_ticks}"
            );

            // A lost reset must also leave the preceding physical row's
            // post-wrap tail in place. Check both PAL line lengths with a
            // visible border sample so two clipped black results cannot pass.
            for line_ccks in [227, 228] {
                agnus.hpos = line_ccks - 1;
                agnus.vpos = 50;
                denise.tick_with_dma_output_signals(
                    1,
                    None,
                    DeniseOutputSignals::unblanked(false),
                    &mut agnus,
                    &memory,
                    line_ccks,
                );
                agnus.hpos = 0;
                agnus.vpos = 51;
                denise.tick_with_dma_output_signals(
                    0,
                    None,
                    DeniseOutputSignals::unblanked(false),
                    &mut agnus,
                    &memory,
                    line_ccks,
                );
                let tail_x = u32::from(line_ccks - 4 - 0x2C) * 4;
                assert_eq!(
                    denise.framebuffer[(y * FB_WIDTH + tail_x) as usize],
                    0xFFAA_BBCC,
                    "post-wrap host sample moved with counter {counter_ticks}, line {line_ccks}"
                );
            }
        }
    }
    use super::*;

    fn settle_window<C: DeniseChip>(denise: &mut Denise<C>, start: u16, stop: u16) {
        denise.write_word(0x08E, start);
        denise.write_word(0x090, stop);
        for _ in 0..2 {
            denise.horizontal_window.begin_output_tick();
        }
    }

    fn capture_prior_line_tail(
        denise: &mut Denise<emu198x_commodore_denise_ocs::DeniseOcs>,
        agnus: &mut emu198x_commodore_agnus_ocs::Agnus,
        memory: &Memory,
        vpos: u16,
        line_ccks: u16,
        shift_bits: u16,
        interlace_lof: Option<bool>,
    ) {
        agnus.vpos = vpos;
        agnus.hpos = line_ccks - 1;
        agnus.diwstrt = 0x0000;
        agnus.diwstop = 0x00FF;
        agnus.bplcon0 = 0x1000 | if interlace_lof.is_some() { 0x0004 } else { 0 };
        agnus.lof = interlace_lof.unwrap_or(false);

        denise.ocs.set_palette(0, 0x000);
        denise.ocs.set_palette(1, 0xFFF);
        denise.ocs.bpl_shift[0] = shift_bits;
        denise.ocs.shift_count = 3;
        denise.tick(1, None, true, agnus, memory, line_ccks);

        assert_eq!(
            denise.prior_line_raster.map(|context| context.line_ccks),
            Some(line_ccks),
            "the terminal phase must capture the actual physical line length",
        );
    }

    fn render_wrapped_hpos_zero(
        denise: &mut Denise<emu198x_commodore_denise_ocs::DeniseOcs>,
        agnus: &mut emu198x_commodore_agnus_ocs::Agnus,
        memory: &Memory,
        vpos: u16,
        line_ccks: u16,
    ) {
        agnus.vpos = vpos;
        agnus.hpos = 0;
        denise.tick(0, None, true, agnus, memory, line_ccks);
        denise.tick(1, None, true, agnus, memory, line_ccks);
    }

    fn observe_ddf_start(agnus: &mut emu198x_commodore_agnus_ocs::Agnus) {
        if agnus.agnus_id < 0x2000 && !agnus.vertical_diw_active() {
            let diwstrt = agnus.diwstrt;
            let diwstop = agnus.diwstop;
            assert!(agnus.vpos <= 0x00FF);
            agnus.write_diwstop(diwstop);
            agnus.write_diwstrt((agnus.vpos << 8) | (diwstrt & 0x00FF));
            agnus.write_diwstrt(diwstrt);
            for _ in 0..8 {
                agnus.tick_cck();
            }
        }
        let mask = if agnus.agnus_id >= 0x2000 {
            0x00FE
        } else {
            0x00FC
        };
        let start = agnus.ddfstrt & mask;
        assert!(start > 0, "test helper requires a non-zero DDFSTRT");
        agnus.hpos = start - 1;
        agnus.tick_cck();
        assert_eq!(agnus.ddf_start_match(), Some(start));
    }

    #[test]
    fn rgb12_conversion() {
        assert_eq!(rgb12_to_argb(0x0FFF), 0xFFFF_FFFF);
        assert_eq!(rgb12_to_argb(0x0000), 0xFF00_0000);
        assert_eq!(rgb12_to_argb(0x0F00), 0xFFFF_0000);
        assert_eq!(rgb12_to_argb(0x0444), 0xFF44_4444);
    }

    #[test]
    fn diw_vertical_window_pal_nominal() {
        let (vstart, vstop) = diw_vertical_window(0x2C81, 0x2CC1);
        assert_eq!(vstart, 0x2C);
        assert_eq!(vstop, 0x12C);
    }

    #[test]
    fn diw_vertical_window_ntsc_nominal() {
        let (vstart, vstop) = diw_vertical_window(0x2C81, 0xF4C1);
        assert_eq!(vstart, 0x2C);
        assert_eq!(vstop, 0xF4);
    }

    #[test]
    fn ddf_window_masks_to_fetch_alignment() {
        assert_eq!(ddf_window(0x0038, 0x00D0), (0x38, 0xD0));
        assert_eq!(ddf_window(0x003B, 0x00D2), (0x38, 0xD0));
        assert_eq!(ddf_window(0x003C, 0x00D3), (0x3C, 0xD0));
    }

    #[test]
    fn horizontal_diw_gate_obeys_the_variant_comparator_phase() {
        for (phase, positions, expected) in [
            (
                HorizontalDiwComparatorPhase::BeforeOutput,
                [0x80, 0x81, 0x1C0, 0x1C1],
                [false, true, true, false],
            ),
            (
                HorizontalDiwComparatorPhase::AfterOutput,
                [0x81, 0x82, 0x1C1, 0x1C2],
                [false, true, true, false],
            ),
        ] {
            let mut window = DeniseWindow::default();
            window.queue_write(0x08E, 0x2C81, false, true, true);
            window.queue_write(0x090, 0x2CC1, false, true, true);
            window.begin_output_tick();
            window.begin_output_tick();
            let mut active = false;
            for (position, expected) in positions.into_iter().zip(expected) {
                assert_eq!(
                    window.output_gates(&mut active, position, true, phase),
                    [expected; 4]
                );
            }
        }
    }

    #[test]
    fn horizontal_diw_retains_only_matches_across_counter_reset_and_register_rewrites() {
        for phase in [
            HorizontalDiwComparatorPhase::BeforeOutput,
            HorizontalDiwComparatorPhase::AfterOutput,
        ] {
            for stop in [0xC1, 0xD1] {
                let mut window = DeniseWindow::default();
                window.queue_write(0x08E, 0x51, false, true, true);
                window.queue_write(0x090, stop, false, true, true);
                window.begin_output_tick();
                window.begin_output_tick();
                let mut active = false;
                for position in 0..456 {
                    window.output_gates(&mut active, position, true, phase);
                }
                assert_eq!(active, stop == 0xD1);
                for position in 2..36 {
                    assert_eq!(
                        window.output_gates(&mut active, position, true, phase),
                        [stop == 0xD1; 4],
                        "counter reset is not a stop event"
                    );
                }
                window.queue_write(0x08E, 0x81, false, true, true);
                window.begin_output_tick();
                window.begin_output_tick();
                window.output_gates(&mut active, 0x81, true, phase);
                assert!(active);
                window.queue_write(0x090, 0xB0, false, true, true);
                window.begin_output_tick();
                window.begin_output_tick();
                window.output_gates(&mut active, 0x1D0, true, phase);
                assert!(active, "a stop rewritten behind the beam cannot match");
                window.queue_write(0x090, 0xD1, false, true, true);
                window.begin_output_tick();
                window.begin_output_tick();
                window.output_gates(&mut active, 0x1D1, true, phase);
                assert!(!active, "a future stop must match");
            }
        }
    }

    #[test]
    fn horizontal_blanking_carries_composed_output_levels_only() {
        let disabled = HorizontalBlanking::disabled();
        assert!(!disabled.contains_output_sample(0, 2));
        assert!(!disabled.contains_output_sample(1, 2));

        let enabled = HorizontalBlanking::from_level(true);
        assert!(enabled.contains_output_sample(0, 2));
        assert!(enabled.contains_output_sample(1, 2));

        let split = HorizontalBlanking::from_output_samples([true, false]);
        assert!(split.contains_output_sample(0, 2));
        assert!(!split.contains_output_sample(1, 2));
    }

    #[test]
    fn aga_fine_hblank_can_split_one_output_pair() {
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ocs::DeniseOcs;

        let memory = Memory::new(vec![0; 2]);
        let mut agnus = Agnus::new();
        agnus.vpos = 50;
        agnus.hpos = 0x00A0;
        agnus.diwstrt = 0x0000;
        agnus.diwstop = 0x00FF;

        let mut denise = Denise::<DeniseOcs>::new();
        denise.ocs.set_palette(0, 0x0F0);
        let line_ccks = agnus.current_line_ccks();
        denise.tick_with_output_signals(
            1,
            None,
            DeniseOutputSignals::new(true, HorizontalBlanking::from_output_samples([true, false])),
            &mut agnus,
            &memory,
            line_ccks,
        );

        let y = u32::from(agnus.vpos - 0x19) * 2;
        let x = u32::from(agnus.hpos - 0x2C) * 4 + 2;
        assert_eq!(denise.framebuffer[(y * FB_WIDTH + x) as usize], 0xFF00_0000);
        assert_eq!(
            denise.framebuffer[(y * FB_WIDTH + x + 1) as usize],
            0xFF00_FF00,
        );
    }

    #[test]
    fn external_hblank_masks_output_without_stalling_the_pixel_pipeline() {
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ocs::DeniseOcs;

        let memory = Memory::new(vec![0; 2]);
        let mut reference_agnus = Agnus::new();
        reference_agnus.vpos = 50;
        reference_agnus.hpos = 0x0080;
        reference_agnus.diwstrt = 0x0000;
        reference_agnus.diwstop = 0x00FF;
        reference_agnus.bplcon0 = 0x1000;

        let mut blanked_agnus = reference_agnus.clone();
        let mut reference = Denise::<DeniseOcs>::new();
        reference.ocs.set_palette(0, 0x0F0);
        reference.ocs.set_palette(1, 0xFFF);
        reference.ocs.bpl_shift[0] = 0xFFFF;
        reference.ocs.shift_count = 16;
        let mut blanked = reference.clone();

        let line_ccks = reference_agnus.current_line_ccks();
        reference.tick(0, None, true, &mut reference_agnus, &memory, line_ccks);
        blanked.tick_with_output_signals(
            0,
            None,
            DeniseOutputSignals::new(true, HorizontalBlanking::from_level(true)),
            &mut blanked_agnus,
            &memory,
            line_ccks,
        );

        assert_eq!(blanked.ocs.bpl_shift, reference.ocs.bpl_shift);
        assert_eq!(blanked.ocs.shift_count, reference.ocs.shift_count);
        let y = u32::from(reference_agnus.vpos - 0x19) * 2;
        let x = u32::from(reference_agnus.hpos - 0x2C) * 4;
        assert_ne!(
            reference.framebuffer[(y * FB_WIDTH + x) as usize],
            0xFF00_0000,
            "the unblanked fixture must compose a visible pixel",
        );
        for dx in 0..2 {
            assert_eq!(
                blanked.framebuffer[(y * FB_WIDTH + x + dx) as usize],
                0xFF00_0000,
            );
        }
    }

    #[test]
    fn noninterlaced_host_row_duplication_does_not_advance_ham_twice() {
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ocs::DeniseOcs;

        let memory = Memory::new(vec![0; 2]);
        let mut agnus = Agnus::new();
        agnus.vpos = 50;
        agnus.hpos = 0x0080;
        agnus.diwstrt = 0x0000;
        agnus.diwstop = 0x00FF;
        agnus.bplcon0 = 0xE800; // HIRES, six planes, HAM

        let mut denise = Denise::<DeniseOcs>::new();
        // This isolated pixel fixture starts after the horizontal start match.
        settle_window(&mut denise, agnus.diwstrt, agnus.diwstop);
        denise.horizontal_diw_active = true;
        denise.ocs.set_palette(0, 0x000);
        // Emit HAM indices $2F (modify red) then $3F (modify green).
        // Re-resolving the pair for the doubled host row would retain the
        // first pass's green component in that row's first sample.
        for (plane, shift) in denise.ocs.bpl_shift[..6].iter_mut().enumerate() {
            let first = u16::from((0x2Fu8 >> plane) & 1) << 15;
            let second = u16::from((0x3Fu8 >> plane) & 1) << 14;
            *shift = first | second;
        }
        denise.ocs.shift_count = 16;

        let line_ccks = agnus.current_line_ccks();
        denise.tick(0, None, true, &mut agnus, &memory, line_ccks);

        let y = u32::from(agnus.vpos - 0x19) * 2;
        let x = u32::from(agnus.hpos - 0x2C) * 4;
        let framebuffer = denise.framebuffer();
        let top = &framebuffer[(y * FB_WIDTH + x) as usize..(y * FB_WIDTH + x + 2) as usize];
        let bottom =
            &framebuffer[((y + 1) * FB_WIDTH + x) as usize..((y + 1) * FB_WIDTH + x + 2) as usize];
        assert_eq!(top, &[0xFFFF_0000, 0xFFFF_FF00]);
        assert_eq!(
            bottom, top,
            "host row doubling must copy composed HAM pixels"
        );
    }

    #[test]
    fn wrapped_hpos_zero_uses_the_previous_lines_actual_length() {
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ocs::DeniseOcs;

        let memory = Memory::new(vec![0; 2]);
        let prior_vpos = 50;
        let target_y = u32::from(prior_vpos - 0x19) * 2;

        let mut short_agnus = Agnus::new();
        let mut short = Denise::<DeniseOcs>::new();
        capture_prior_line_tail(
            &mut short,
            &mut short_agnus,
            &memory,
            prior_vpos,
            227,
            0x6000,
            None,
        );
        render_wrapped_hpos_zero(&mut short, &mut short_agnus, &memory, prior_vpos + 1, 228);

        for x in 732..736 {
            assert_eq!(
                short.framebuffer[(target_y * FB_WIDTH + x) as usize],
                0xFFFF_FFFF,
                "a 227-CCK line must project physical hpos 0 onto x 732..735",
            );
        }
        assert_eq!(
            short.framebuffer[(target_y * FB_WIDTH + 736) as usize],
            0xFF00_0000,
        );

        let mut long_agnus = Agnus::new();
        let mut long = Denise::<DeniseOcs>::new();
        capture_prior_line_tail(
            &mut long,
            &mut long_agnus,
            &memory,
            prior_vpos,
            228,
            0x6000,
            None,
        );
        render_wrapped_hpos_zero(&mut long, &mut long_agnus, &memory, prior_vpos + 1, 227);

        assert_eq!(
            long.framebuffer[(target_y * FB_WIDTH + 735) as usize],
            0xFF00_0000,
            "a 228-CCK line already owns x 732..735 before counter wrap",
        );
        for x in 736..740 {
            assert_eq!(
                long.framebuffer[(target_y * FB_WIDTH + x) as usize],
                0xFFFF_FFFF,
                "a 228-CCK line must project physical hpos 0 onto x 736..739",
            );
        }
    }

    #[test]
    fn line_local_denise_state_resets_at_hblank_start_not_counter_wrap() {
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ocs::DeniseOcs;

        let memory = Memory::new(vec![0; 2]);
        let mut agnus = Agnus::new();
        let mut denise = Denise::<DeniseOcs>::new();
        denise.ocs.queue_shift_load_from_bpl1dat();
        capture_prior_line_tail(&mut denise, &mut agnus, &memory, 50, 227, 0x0000, None);

        agnus.vpos = 51;
        agnus.hpos = 0;
        denise.tick(0, None, true, &mut agnus, &memory, 227);
        assert!(
            denise.ocs.sprite_bpl1dat_enabled(),
            "counter wrap must retain the prior line's BPL1DAT visibility state",
        );

        agnus.hpos = 0x11;
        denise.tick(0, None, true, &mut agnus, &memory, 227);
        assert!(denise.ocs.sprite_bpl1dat_enabled());

        agnus.hpos = 0x12;
        denise.tick(0, None, true, &mut agnus, &memory, 227);
        assert!(
            !denise.ocs.sprite_bpl1dat_enabled(),
            "fixed HBLANK start must begin the new Denise display line",
        );
        assert!(denise.prior_line_raster.is_none());
    }

    #[test]
    fn board_pipeline_snapshot_tracks_fetch_and_prior_line_context() {
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ocs::DeniseOcs;

        let memory = Memory::new(vec![0; 2]);
        let mut agnus = Agnus::new();
        let mut denise = Denise::<DeniseOcs>::new();
        assert_eq!(
            denise.board_pipeline_diagnostic_snapshot(),
            DeniseBoardPipelineDiagnosticSnapshot {
                horizontal_counter: DeniseHorizontalCounter::default(),
                horizontal_diw_active: false,
                horizontal_window: DeniseWindow::default(),
                bytes_this_line: 0,
                last_begin_line: None,
                prior_line_raster: None,
                pending_early_writes: Vec::new(),
                pending_bitplane_dma: None,
            },
        );

        agnus.vpos = 0x002C;
        agnus.hpos = 0x0040;
        agnus.vbl_count = 7;
        agnus.diwstrt = 0x2C81;
        agnus.diwstop = 0x2CC1;
        let line_ccks = agnus.current_line_ccks();
        denise.tick(
            0,
            Some(BitplaneDmaFetch {
                plane: 0,
                width_words: 1,
            }),
            true,
            &mut agnus,
            &memory,
            line_ccks,
        );
        let mut expected_counter = DeniseHorizontalCounter::default();
        expected_counter.begin_output_tick(false);
        expected_counter.end_output_tick();
        assert_eq!(
            denise.board_pipeline_diagnostic_snapshot(),
            DeniseBoardPipelineDiagnosticSnapshot {
                horizontal_counter: expected_counter,
                horizontal_diw_active: false,
                horizontal_window: DeniseWindow::default(),
                bytes_this_line: 2,
                last_begin_line: Some(0x002C),
                prior_line_raster: None,
                pending_early_writes: Vec::new(),
                pending_bitplane_dma: Some(PendingBitplaneDma {
                    plane: 0,
                    width_words: 1,
                    words: [0; 4]
                }),
            },
        );

        agnus.hpos = line_ccks - 1;
        denise.tick(1, None, true, &mut agnus, &memory, line_ccks);
        expected_counter.begin_output_tick(false);
        expected_counter.end_output_tick();
        assert_eq!(
            denise.board_pipeline_diagnostic_snapshot(),
            DeniseBoardPipelineDiagnosticSnapshot {
                horizontal_counter: expected_counter,
                horizontal_diw_active: false,
                horizontal_window: DeniseWindow::default(),
                bytes_this_line: 2,
                last_begin_line: Some(0x002C),
                prior_line_raster: Some(DenisePriorLineRasterDiagnosticSnapshot {
                    vpos: 0x002C,
                    line_ccks,
                    vbl_count: 7,
                    ddf_start: None,
                    pipeline_y: 0,
                    vertical_diw_active: true,
                    interlace_row: None,
                }),
                pending_early_writes: Vec::new(),
                pending_bitplane_dma: Some(PendingBitplaneDma {
                    plane: 0,
                    width_words: 1,
                    words: [0; 4]
                }),
            },
        );

        agnus.vpos += 1;
        agnus.hpos = 0x0012;
        denise.tick(0, None, true, &mut agnus, &memory, line_ccks);
        let retired = denise.board_pipeline_diagnostic_snapshot();
        assert_eq!(retired.last_begin_line, Some(0x002D));
        assert_eq!(retired.prior_line_raster, None);
    }

    #[test]
    fn clxdat_register_reads_include_fixed_high_bit_without_storing_it() {
        use emu198x_commodore_denise_ocs::DeniseOcs;
        let mut denise = Denise::<DeniseOcs>::new();
        for latch in [0, 1, 0x0267, 0x7FFF] {
            denise.ocs.clxdat = latch;
            assert_eq!(denise.peek_clxdat(), latch | 0x8000);
            assert_eq!(
                denise.ocs.peek_clxdat(),
                latch,
                "inspection must not clear raw latch bits"
            );
            assert_eq!(denise.read_clxdat(), latch | 0x8000);
            assert_eq!(denise.ocs.peek_clxdat(), 0);
            assert_eq!(denise.peek_clxdat(), 0x8000);
            assert_eq!(denise.read_clxdat(), 0x8000);
        }
    }

    #[test]
    fn ocs_copper_color_is_visible_on_the_dispatch_output_tick() {
        use emu198x_commodore_denise_ocs::DeniseOcs;
        let mut denise = Denise::<DeniseOcs>::new();
        denise.write_word(0x180, 0x123);
        denise.write_word_before_output_tick(0x180, 0xABC);
        // Observe the chip's output before the board can retire queued writes.
        assert_eq!(denise.ocs.output_pixel_color(0, 0), rgb12_to_argb(0xABC));
        assert!(
            denise
                .board_pipeline_diagnostic_snapshot()
                .pending_early_writes
                .is_empty()
        );
    }

    #[test]
    fn lisa_output_stage_preserves_16_32_and_64_pixel_payloads() {
        use emu198x_commodore_denise_ocs::DeniseOcs;
        for width in [16, 32, 64] {
            let mut denise = DeniseOcs::new();
            denise.max_bitplanes = 8;
            denise.spr_width = width;
            denise.begin_beam_line();
            denise.write_sprite_pos(0, 0);
            denise.write_sprite_ctl(0, 1); // odd HSTART=1
            denise.write_sprite_datb_wide(0, 0);
            denise.write_sprite_data_wide(0, u64::MAX >> (64 - width));
            denise.queue_shift_load_from_bpl1dat();
            for x in 0..u32::from(width) + 5 {
                let output = denise.output_pixel_with_beam(x, 0, x, 0);
                assert_eq!(
                    output.quad_is_sprite[0],
                    (2..2 + u32::from(width)).contains(&x),
                    "width={width}, x={x}"
                );
            }
        }
    }

    #[test]
    fn lisa_pending_sprite_code_survives_restore_and_collides_at_visible_output() {
        use emu198x_commodore_denise_ocs::DeniseOcs;
        let mut original = DeniseOcs::new();
        original.max_bitplanes = 8;
        original.clxcon = 0xFFFF;
        original.begin_beam_line();
        for sprite in [0, 2] {
            original.write_sprite_pos(sprite, 0);
            original.write_sprite_ctl(sprite, 0);
            original.write_sprite_datb(sprite, 0);
            original.write_sprite_data(sprite, 0x8000);
        }
        original.queue_shift_load_from_bpl1dat();
        let _ = original.output_pixel_with_beam(0, 0, 0, 0);
        assert_eq!(original.diagnostic_snapshot().sprites[0].shift_count, 16);
        // Save after the match, before the first serial code. AGA shares
        // the one-lores load period; no additional output queue intervenes.
        assert_eq!(original.read_clxdat() & (1 << 9), 0);
        let encoded = postcard::to_allocvec(&original).expect("serialize pending Lisa sprite");
        let mut restored: DeniseOcs =
            postcard::from_bytes(&encoded).expect("restore pending Lisa sprite");
        for x in 1..20 {
            let expected = original.output_pixel_with_beam(x, 0, x, 0);
            let actual = restored.output_pixel_with_beam(x, 0, x, 0);
            assert_eq!(actual, expected);
            assert_eq!(actual.quad_is_sprite[0], x == 1);
            let collision = original.read_clxdat() & (1 << 9);
            assert_eq!(collision != 0, x == 1);
            assert_eq!(restored.read_clxdat() & (1 << 9), collision);
        }
        original.begin_beam_line();
        assert_eq!(
            original.diagnostic_snapshot().sprites[0].pending_output_code,
            0
        );
    }

    #[test]
    fn ecs_copper_color_reaches_the_dispatch_output_tick() {
        use emu198x_commodore_denise_ecs::DeniseEcs;
        let mut denise = Denise::<DeniseEcs>::new();
        denise.ocs.set_palette(0, 0x0123);
        // Counter-traced ECS control: four successive MOVEs appear at
        // 292, 300, 308 and 316, without a further lores output tick.
        for value in [0x0F00, 0x00F0, 0x000F, 0x0FF0] {
            denise.write_word_before_output_tick(0x0180, value);
            assert_eq!(denise.ocs.output_pixel_color(0, 0), rgb12_to_argb(value));
            assert!(
                denise
                    .board_pipeline_diagnostic_snapshot()
                    .pending_early_writes
                    .is_empty()
            );
        }
    }

    #[test]
    fn color_write_after_output_is_ready_for_the_next_tick() {
        use emu198x_commodore_denise_ocs::DeniseOcs;

        let mut denise = Denise::<DeniseOcs>::new();
        denise.ocs.set_palette(0, 0x0123);

        denise.write_word(0x0180, 0x0ABC);

        assert_eq!(denise.color(0), 0x0ABC);
        assert!(
            denise
                .board_pipeline_diagnostic_snapshot()
                .pending_early_writes
                .is_empty(),
        );
    }

    #[test]
    fn ecs_dispatched_copper_color_survives_serialization() {
        use emu198x_commodore_denise_ecs::DeniseEcs;

        let mut denise = Denise::<DeniseEcs>::new();
        denise.write_word_before_output_tick(0x0180, 0x0ABC);

        let encoded = postcard::to_allocvec(&denise).expect("serialize Denise pipeline");
        let restored: Denise<DeniseEcs> =
            postcard::from_bytes(&encoded).expect("deserialize Denise pipeline");

        assert_eq!(
            restored.board_pipeline_diagnostic_snapshot(),
            denise.board_pipeline_diagnostic_snapshot(),
        );
        assert_eq!(restored.color(0), 0x0ABC);
    }

    #[test]
    fn completed_display_field_waits_for_wrapped_raster_carry() {
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ocs::DeniseOcs;

        let memory = Memory::new(vec![0; 2]);
        let mut agnus = Agnus::new();
        let mut denise = Denise::<DeniseOcs>::new();
        agnus.vbl_count = 7;
        capture_prior_line_tail(&mut denise, &mut agnus, &memory, 311, 227, 0x0000, None);

        assert_eq!(
            denise.completed_display_field_count(agnus.vbl_count),
            7,
            "an ordinary captured line must not change the completed field count",
        );

        agnus.vbl_count = 8;
        agnus.vpos = 0;
        agnus.hpos = 0;
        denise.tick(0, None, false, &mut agnus, &memory, 227);
        denise.tick(1, None, false, &mut agnus, &memory, 227);
        assert_eq!(
            denise.completed_display_field_count(agnus.vbl_count),
            7,
            "raw field wrap must remain unpublished while prior output is pending",
        );
        assert_eq!(
            denise.completed_display_field_count(agnus.vbl_count + 1),
            9,
            "a context older than one raw transition must not suppress a later field",
        );

        agnus.hpos = 0x11;
        denise.tick(0, None, false, &mut agnus, &memory, 227);
        denise.tick(1, None, false, &mut agnus, &memory, 227);
        assert_eq!(denise.completed_display_field_count(agnus.vbl_count), 7);

        agnus.hpos = 0x12;
        denise.tick(0, None, false, &mut agnus, &memory, 227);
        assert_eq!(
            denise.completed_display_field_count(agnus.vbl_count),
            8,
            "HBLANK-start retirement makes the wrapped field publishable",
        );
    }

    #[test]
    fn wrapped_pixels_keep_the_previous_fields_interlace_row() {
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ocs::DeniseOcs;

        let memory = Memory::new(vec![0; 2]);
        let mut agnus = Agnus::new();
        let mut denise = Denise::<DeniseOcs>::new();
        let prior_vpos = 50;
        let top_y = u32::from(prior_vpos - 0x19) * 2;
        capture_prior_line_tail(
            &mut denise,
            &mut agnus,
            &memory,
            prior_vpos,
            227,
            0x6000,
            Some(true),
        );

        agnus.lof = false;
        render_wrapped_hpos_zero(&mut denise, &mut agnus, &memory, prior_vpos + 1, 227);

        assert_eq!(
            denise.framebuffer[(top_y * FB_WIDTH + 732) as usize],
            0xFFFF_FFFF,
            "carry must retain the prior field's selected row",
        );
        assert_eq!(
            denise.framebuffer[((top_y + 1) * FB_WIDTH + 732) as usize],
            0xFF00_0000,
            "the current field selection must not move a prior-line carry",
        );
    }

    #[test]
    fn a_short_field_blanks_the_rows_it_never_reaches() {
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ocs::DeniseOcs;

        // A long PAL field drew line 312; a VPOSW write then made the next
        // field short, ending at line 311 (#2497).
        let memory = Memory::new(vec![0; 2]);
        let mut agnus = Agnus::new();
        let mut denise = Denise::<DeniseOcs>::new();
        let row = |line: u16| u32::from(line - 0x19) * 2;
        for line in [300, 312] {
            for y in [row(line), row(line) + 1] {
                let start = (y * FB_WIDTH) as usize;
                denise.framebuffer[start..start + FB_WIDTH as usize].fill(0xFFFF_FFFF);
            }
        }

        capture_prior_line_tail(&mut denise, &mut agnus, &memory, 311, 227, 0, None);
        render_wrapped_hpos_zero(&mut denise, &mut agnus, &memory, 0, 227);

        for y in [row(312), row(312) + 1] {
            assert_eq!(
                denise.framebuffer[(y * FB_WIDTH + 400) as usize],
                0xFF00_0000,
                "the beam never reached line 312 in this field",
            );
        }
        assert_eq!(
            denise.framebuffer[(row(300) * FB_WIDTH + 400) as usize],
            0xFFFF_FFFF,
            "lines the field did reach keep what it drew",
        );
    }

    #[test]
    fn startup_hpos_zero_without_prior_context_does_not_consume_video_state() {
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ocs::DeniseOcs;

        let memory = Memory::new(vec![0; 2]);
        let mut agnus = Agnus::new();
        agnus.vpos = 51;
        agnus.hpos = 0;
        agnus.diwstrt = 0x0000;
        agnus.diwstop = 0x00FF;
        agnus.bplcon0 = 0x1000;

        let mut denise = Denise::<DeniseOcs>::new();
        denise.ocs.bpl_shift[0] = 0xFFFF;
        denise.ocs.shift_count = 16;
        denise.tick(0, None, true, &mut agnus, &memory, 227);
        denise.tick(1, None, true, &mut agnus, &memory, 227);

        assert_eq!(
            denise.ocs.shift_count, 16,
            "no previous-line context means there is no carried pixel to consume",
        );
        assert!(denise.framebuffer.iter().all(|pixel| *pixel == 0xFF00_0000));
    }

    #[test]
    fn sprite_first_pixel_follows_hstart_load_in_board_framebuffer() {
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ocs::DeniseOcs;

        let mut agnus = Agnus::new();
        agnus.vpos = 50;
        agnus.hpos = 100;
        agnus.diwstrt = 0x2C00;
        agnus.diwstop = 0xF4FF;

        let mut denise = Denise::<DeniseOcs>::new();
        // This isolated pixel fixture starts after the horizontal start match.
        settle_window(&mut denise, agnus.diwstrt, agnus.diwstop);
        denise.horizontal_diw_active = true;
        denise.ocs.set_palette(0, 0x000);
        denise.ocs.set_palette(17, 0xF00);
        denise.ocs.write_sprite_pos(0, 0x3264); // HSTART=200
        denise.ocs.write_sprite_ctl(0, 0x3C00);
        denise.ocs.write_sprite_datb(0, 0x0000);
        denise.ocs.write_sprite_data(0, 0x8000);

        let memory = Memory::new(vec![0; 2]);
        let line_ccks = agnus.current_line_ccks();
        denise.tick(0, None, true, &mut agnus, &memory, line_ccks);
        // BPL1DAT enables sprite contribution for the remainder of the line.
        // Inject it after the phase-0 line reset so this focused board test
        // can exercise the following sprite output step without constructing
        // a complete bitplane-DMA fixture.
        denise.ocs.queue_shift_load_from_bpl1dat();
        denise.tick(1, None, true, &mut agnus, &memory, line_ccks);

        let y = u32::from(agnus.vpos - 0x19) * 2;
        let hstart_x = u32::from(agnus.hpos - 0x2C) * 4;
        let first_sprite_x = hstart_x + 2;
        let framebuffer = denise.framebuffer();
        for x in hstart_x..first_sprite_x {
            assert_eq!(
                framebuffer[(y * FB_WIDTH + x) as usize],
                0xFF00_0000,
                "the HSTART comparison/load step remains background",
            );
        }
        for x in first_sprite_x..first_sprite_x + 2 {
            assert_eq!(
                framebuffer[(y * FB_WIDTH + x) as usize],
                0xFFFF_0000,
                "the first sprite MSB appears on the following lores step",
            );
        }
    }

    #[test]
    fn manual_bpl1dat_displays_outside_vertical_dma_window_without_showing_sprites() {
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ocs::DeniseOcs;

        for (vertical_diw_active, expected) in [(false, 0xFF00_FF00), (true, 0xFFFF_0000)] {
            let mut agnus = Agnus::new();
            agnus.vpos = 50;
            agnus.hpos = 96;
            agnus.diwstrt = 0x4000;
            agnus.diwstop = 0xF4FF;
            agnus.bplcon0 = 0x1000;

            let mut denise = Denise::<DeniseOcs>::new();
            settle_window(&mut denise, agnus.diwstrt, agnus.diwstop);
            denise.horizontal_diw_active = true;
            denise.ocs.set_palette(1, 0x0F0);
            denise.ocs.set_palette(17, 0xF00);
            denise.ocs.bplcon2 = 0x0008; // Sprite 0 wins against PF1 if enabled.
            denise.ocs.write_sprite_pos(0, 0x3260); // HSTART=192.
            denise.ocs.write_sprite_ctl(0, 0x3C00);
            denise.ocs.write_sprite_data(0, 0xFFFF);
            let memory = Memory::new(vec![0; 2]);
            let line_ccks = agnus.current_line_ccks();
            denise.tick(0, None, vertical_diw_active, &mut agnus, &memory, line_ccks);
            denise.ocs.write_word(0x110, 0xFFFF); // BPL1DAT.
            denise.tick(1, None, vertical_diw_active, &mut agnus, &memory, line_ccks);

            let row = u32::from(agnus.vpos - 0x19) * 2;
            let x = u32::from(agnus.hpos - 0x2C) * 4 + 2;
            assert_eq!(
                denise.framebuffer()[(row * FB_WIDTH + x) as usize],
                expected
            );
        }
    }

    /// The two frame pixels of one super-hires lores pixel.
    fn superhires_frame_pixels(word: u16, color05: u16) -> [u32; 2] {
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ecs::DeniseEcs;

        let mut agnus = Agnus::new();
        agnus.vpos = 50;
        agnus.hpos = 96;
        agnus.diwstrt = 0x2C81;
        agnus.diwstop = 0xF4C1;
        agnus.bplcon0 = 0x1240;

        let mut denise = Denise::<DeniseEcs>::new();
        settle_window(&mut denise, agnus.diwstrt, agnus.diwstop);
        denise.horizontal_diw_active = true;
        denise.ocs.write_word(0x18A, color05);
        let memory = Memory::new(vec![0; 2]);
        let line_ccks = agnus.current_line_ccks();
        denise.tick(0, None, true, &mut agnus, &memory, line_ccks);
        denise.ocs.write_word(0x110, word); // BPL1DAT.
        denise.tick(1, None, true, &mut agnus, &memory, line_ccks);

        let row = u32::from(agnus.vpos - 0x19) * 2;
        let x = (row * FB_WIDTH + u32::from(agnus.hpos - 0x2C) * 4 + 2) as usize;
        [denise.framebuffer()[x], denise.framebuffer()[x + 1]]
    }

    #[test]
    fn a_superhires_frame_pixel_is_the_mean_of_its_two_samples() {
        // Super Denise shows the upper half of a register for two super-hires
        // pixels, then its lower half. The A500+ photographs of vAmigaTS
        // shramp1 to shramp6 show those stripes.
        assert_eq!(
            superhires_frame_pixels(0xFFFF, 0x0300),
            [0xFF00_0000, 0xFFFF_0000]
        );
        // Pixels 0 and 2 are COLOR05 and pixels 1 and 3 are COLOR00, so each
        // frame pixel holds one of each.
        assert_eq!(
            superhires_frame_pixels(0xAAAA, 0x0F0F),
            [0xFF7F_007F, 0xFF7F_007F]
        );
    }

    #[test]
    fn sprite_index_bypasses_ham_while_the_playfield_stream_advances() {
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ocs::DeniseOcs;

        let mut agnus = Agnus::new();
        agnus.vpos = 50;
        agnus.hpos = 100;
        agnus.diwstrt = 0x2C00;
        agnus.diwstop = 0xF4FF;
        agnus.bplcon0 = 0x6800; // six planes, HAM

        let mut denise = Denise::<DeniseOcs>::new();
        // This isolated pixel fixture starts after the horizontal start match.
        settle_window(&mut denise, agnus.diwstrt, agnus.diwstop);
        denise.horizontal_diw_active = true;
        denise.ocs.set_palette(0, 0x123);
        denise.ocs.set_palette(17, 0xF00);
        denise.ocs.write_sprite_pos(0, 0x3264); // HSTART=200
        denise.ocs.write_sprite_ctl(0, 0x3C00);
        denise.ocs.write_sprite_datb(0, 0x0000);
        denise.ocs.write_sprite_data(0, 0x8000);

        let memory = Memory::new(vec![0; 2]);
        let line_ccks = agnus.current_line_ccks();
        denise.tick(0, None, true, &mut agnus, &memory, line_ccks);

        // Put HAM command $2f (modify red to $f) underneath the sprite and
        // allow sprite group 0 in front of PF1.  The command must still
        // advance HAM's hidden hold even though COLOR17 supplies the visible
        // pixel.
        for plane in 0..6 {
            denise
                .ocs
                .load_bitplane(plane, if 0x2f & (1 << plane) != 0 { 0x8000 } else { 0 });
        }
        denise.ocs.bplcon2 = 0x0008;
        denise.ocs.queue_shift_load_from_bpl1dat();
        denise.ocs.trigger_shift_load();
        let hold_before = denise.ocs.diagnostic_snapshot().ham_previous_rgb12;
        denise.tick(1, None, true, &mut agnus, &memory, line_ccks);

        let y = u32::from(agnus.vpos - 0x19) * 2;
        let first_sprite_x = u32::from(agnus.hpos - 0x2C) * 4 + 2;
        let framebuffer = denise.framebuffer();
        assert_eq!(
            framebuffer[(y * FB_WIDTH + first_sprite_x) as usize],
            0xFFFF_0000,
            "a winning sprite selects its palette colour instead of becoming a HAM command",
        );
        assert_eq!(
            denise.ocs.diagnostic_snapshot().ham_previous_rgb12,
            0xF23,
            "the underlying playfield HAM command must advance the hidden hold",
        );
        assert_eq!(hold_before, 0x123);
    }

    #[test]
    fn wide_fetch_advances_pointer_by_width_words_per_line() {
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ocs::DeniseOcs;

        // Workbench 3.1 AGA: hires, 2 planes, FMODE=$0003 (64-bit). The
        // DMA scheduler grants 11 plane accesses per line; the fetch
        // loop turns each into 4 words, so each plane pointer must
        // advance by 11*4*2 = 88 bytes (44 words) per line, before the
        // end-of-line modulo. (Driven by Agnus FMODE, so the OCS chip
        // exercises the same fetch-loop path the AGA chip uses.)
        let mut agnus = Agnus::new();
        agnus.agnus_id = 0x2300;
        agnus.max_bitplanes = 8;
        agnus.dmacon = 0x0300; // DMAEN | BPLEN
        agnus.bplcon0 = 0xA302; // HIRES + 2 planes
        agnus.ddfstrt = 0x38;
        agnus.ddfstop = 0xD8;
        agnus.diwstrt = 0x2C81;
        agnus.diwstop = 0x2CC1;
        agnus.fmode = 0x0003;
        agnus.vpos = 100;
        agnus.bpl_pt[0] = 0x2000;
        agnus.bpl_pt[1] = 0x3000;
        let (bpl0, bpl1) = (agnus.bpl_pt[0], agnus.bpl_pt[1]);

        let mem = Memory::new(vec![0u8; 0x4_0000]);
        let mut denise = Denise::<DeniseOcs>::new();
        observe_ddf_start(&mut agnus);

        // Sweep from the observed start through the rest of the line.
        // Advancing Agnus normally lets the DDFSTOP comparator freeze
        // the terminal fetch unit. Stop before wrapping to hpos 0 again
        // so no modulo is applied.
        loop {
            let plan = agnus.cck_bus_plan();
            let width = agnus.bpl_fetch_width();
            let vertical_diw_active = agnus.vertical_diw_active();
            let line_ccks = agnus.current_line_ccks();
            denise.tick(
                0,
                plan.bitplane_dma_fetch_plane.map(|plane| BitplaneDmaFetch {
                    plane,
                    width_words: width,
                }),
                vertical_diw_active,
                &mut agnus,
                &mem,
                line_ccks,
            );
            if agnus.hpos == 0xE2 {
                break;
            }
            agnus.tick_cck();
        }

        assert_eq!(agnus.bpl_pt[0] - bpl0, 88, "BPL1 bytes/line (44 words)");
        assert_eq!(agnus.bpl_pt[1] - bpl1, 88, "BPL2 bytes/line (44 words)");
    }

    #[test]
    fn narrow_fetch_advances_pointer_by_one_word_per_access() {
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ocs::DeniseOcs;

        // OCS / ECS regression: FMODE=0 keeps 16-bit fetch. DDFSTRT=$40
        // DDFSTOP=$D0 hires = 38 accesses/plane → 38 words = 76 bytes.
        let mut agnus = Agnus::new();
        agnus.dmacon = 0x0300;
        agnus.bplcon0 = 0xA000; // HIRES + 2 planes
        agnus.ddfstrt = 0x40;
        agnus.ddfstop = 0xD0;
        agnus.diwstrt = 0x2C81;
        agnus.diwstop = 0x2CC1;
        agnus.vpos = 100;
        agnus.bpl_pt[0] = 0x2000;
        agnus.bpl_pt[1] = 0x3000;
        let (bpl0, bpl1) = (agnus.bpl_pt[0], agnus.bpl_pt[1]);

        let mem = Memory::new(vec![0u8; 0x4_0000]);
        let mut denise = Denise::<DeniseOcs>::new();
        observe_ddf_start(&mut agnus);

        loop {
            let plan = agnus.cck_bus_plan();
            let width = agnus.bpl_fetch_width();
            let vertical_diw_active = agnus.vertical_diw_active();
            let line_ccks = agnus.current_line_ccks();
            denise.tick(
                0,
                plan.bitplane_dma_fetch_plane.map(|plane| BitplaneDmaFetch {
                    plane,
                    width_words: width,
                }),
                vertical_diw_active,
                &mut agnus,
                &mem,
                line_ccks,
            );
            if agnus.hpos == 0xE2 {
                break;
            }
            agnus.tick_cck();
        }

        assert_eq!(agnus.bpl_pt[0] - bpl0, 76, "BPL1 bytes/line (38 words)");
        assert_eq!(agnus.bpl_pt[1] - bpl1, 76, "BPL2 bytes/line (38 words)");
    }

    #[test]
    fn aga_bitplane_dma_selects_word_lanes_before_the_pending_stage() {
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ocs::DeniseOcs;

        // Reference custom.cpp::fetch32_bpl/fetch64. Distinct data in every
        // lane distinguishes address selection from consecutive reads.
        let lanes = [0x1234, 0x5678, 0x9ABC, 0xDEF0, 0x1357, 0x2468, 0x369A];
        let cases = [
            (0, 0, &[0][..]),
            (0, 2, &[1][..]),
            (0, 4, &[2][..]),
            (0, 6, &[3][..]),
            (1, 0, &[0, 1][..]),
            (1, 2, &[1, 1][..]),
            (1, 4, &[2, 3][..]),
            (1, 6, &[3, 3][..]),
            (2, 0, &[0, 0][..]),
            (2, 2, &[1, 1][..]),
            (2, 4, &[2, 2][..]),
            (2, 6, &[3, 3][..]),
            (3, 0, &[0, 1, 2, 3][..]),
            (3, 2, &[1, 1, 3, 3][..]),
            (3, 4, &[2, 3, 2, 3][..]),
            (3, 6, &[3, 3, 3, 3][..]),
        ];
        for (mode, offset, expected) in cases {
            let mut agnus = Agnus::new();
            agnus.agnus_id = 0x2300;
            agnus.fmode = mode;
            agnus.bpl_pt[0] = 0x1000 + offset;
            agnus.hpos = 0x60;
            agnus.vpos = 0x30;
            let width = agnus.bpl_fetch_width();
            let mut memory = Memory::new(vec![0; 256 * 1024]);
            for (index, word) in lanes.into_iter().enumerate() {
                memory.write_word(0x1000 + index as u32 * 2, word);
            }
            let mut denise = Denise::<DeniseOcs>::new();
            let ccks = agnus.current_line_ccks();
            denise.tick(
                0,
                Some(BitplaneDmaFetch {
                    plane: 0,
                    width_words: width,
                }),
                true,
                &mut agnus,
                &memory,
                ccks,
            );
            let pending = denise
                .pending_bitplane_dma
                .expect("granted DMA enters pending stage");
            let expected: Vec<_> = expected.iter().map(|&lane| lanes[lane]).collect();
            assert_eq!(
                &pending.words[..usize::from(width)],
                expected,
                "FMODE={mode}, address offset={offset}"
            );
            assert_eq!(agnus.bpl_pt[0], 0x1000 + offset + u32::from(width) * 2);
            // The chosen words must survive pending-stage serialization,
            // later RAM writes and a different FMODE at retirement.
            let encoded = postcard::to_allocvec(&denise).expect("serialize selected DMA lanes");
            let mut restored: Denise<DeniseOcs> =
                postcard::from_bytes(&encoded).expect("restore selected DMA lanes");
            for index in 0..lanes.len() {
                memory.write_word(0x1000 + index as u32 * 2, 0);
            }
            assert_eq!(restored.pending_bitplane_dma, Some(pending));
            agnus.fmode = 0;
            agnus.hpos += 1;
            restored.tick(0, None, true, &mut agnus, &memory, ccks);
            assert!(restored.pending_bitplane_dma.is_none());
            assert_eq!(
                restored.ocs.diagnostic_snapshot().bitplanes.holding_data[0],
                pending.words[0]
            );
        }
    }

    #[test]
    fn pending_dma_roundtrip_preserves_fetched_words_and_wide_tails() {
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ocs::DeniseOcs;

        for width in [1, 2, 4] {
            let mut agnus = Agnus::new();
            agnus.dmacon = 0x0300;
            agnus.bplcon0 = 0x1000;
            agnus.ddfstrt = 0x30;
            agnus.diwstrt = 0x2C81;
            agnus.diwstop = 0x2CC1;
            agnus.vpos = 0x30;
            agnus.bpl_pt[0] = 0x1000;
            let mut memory = Memory::new(vec![0; 256 * 1024]);
            let words = [0x8000, 0x1234, 0x5678, 0x9ABC];
            for (index, word) in words.into_iter().enumerate() {
                memory.write_word(0x1000 + index as u32 * 2, word);
            }
            observe_ddf_start(&mut agnus);
            agnus.hpos = 0x37;
            let mut denise = Denise::<DeniseOcs>::new();
            let line_ccks = agnus.current_line_ccks();
            denise.tick(
                0,
                Some(BitplaneDmaFetch {
                    plane: 0,
                    width_words: width,
                }),
                true,
                &mut agnus,
                &memory,
                line_ccks,
            );
            assert_eq!(agnus.bpl_pt[0], 0x1000 + u32::from(width) * 2);
            assert!(
                denise.ocs.sprite_bpl1dat_enabled(),
                "early sprite enable must not wait for parallel copy"
            );
            assert_eq!(
                denise.ocs.diagnostic_snapshot().bitplanes.holding_data[0],
                0,
                "DMA fetch must not immediately reach the Denise latch"
            );
            let encoded = postcard::to_allocvec(&denise).expect("serialize pending DMA");
            let mut restored: Denise<DeniseOcs> =
                postcard::from_bytes(&encoded).expect("restore pending DMA");
            memory.write_word(0x1000, 0xFFFF);
            denise.tick(1, None, true, &mut agnus, &memory, line_ccks);
            restored.tick(1, None, true, &mut agnus, &memory, line_ccks);
            assert!(restored.pending_bitplane_dma.is_some());
            agnus.hpos += 1;
            let mut restored_agnus = agnus.clone();
            for phase in 0..2 {
                denise.tick(phase, None, true, &mut agnus, &memory, line_ccks);
                restored.tick(phase, None, true, &mut restored_agnus, &memory, line_ccks);
                assert_eq!(
                    denise.ocs.diagnostic_snapshot(),
                    restored.ocs.diagnostic_snapshot()
                );
                assert_eq!(denise.framebuffer, restored.framebuffer);
            }
            assert_eq!(
                restored.ocs.diagnostic_snapshot().bitplanes.holding_data[0],
                words[0],
                "in-flight DMA must retain the fetched word, not reread changed RAM"
            );
            assert!(restored.pending_bitplane_dma.is_none());
            assert_eq!(
                restored
                    .ocs
                    .diagnostic_snapshot()
                    .bitplanes
                    .active_fifo_lengths[0],
                width - 1
            );
        }
    }

    #[test]
    fn pending_dma_validation_rejects_invalid_plane_and_width() {
        use emu198x_commodore_denise_ocs::DeniseOcs;
        let mut denise = Denise::<DeniseOcs>::new();
        for (plane, width) in [(8, 1), (0, 0), (0, 3), (0, 5)] {
            denise.pending_bitplane_dma = Some(PendingBitplaneDma {
                plane,
                width_words: width,
                words: [0; 4],
            });
            assert!(denise.validate_pending_bitplane_dma().is_err());
        }
    }

    #[test]
    fn dma_fine_scroll_delays_the_same_stream_for_all_sixteen_values() {
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ocs::DeniseOcs;

        let render =
            |scroll: u16| {
                let mut agnus = Agnus::new();
                agnus.dmacon = 0x0300;
                agnus.bplcon0 = 0x1000;
                agnus.ddfstrt = 0x0030;
                agnus.ddfstop = 0x00D0;
                agnus.diwstrt = 0x2C81;
                agnus.diwstop = 0x2CC1;
                agnus.vpos = 0x0030;
                agnus.bpl_pt[0] = 0x1000;
                let mut memory = Memory::new(vec![0; 256 * 1024]);
                for word in 0..64u32 {
                    memory.write_word(
                        0x1000 + word * 2,
                        (word as u16).wrapping_mul(0x9E37) ^ 0xA55A,
                    );
                }
                let mut denise = Denise::<DeniseOcs>::new();
                settle_window(&mut denise, agnus.diwstrt, agnus.diwstop);
                denise.ocs.bplcon1 = scroll * 0x11;
                denise.ocs.set_palette(1, 0xFFF);
                observe_ddf_start(&mut agnus);
                loop {
                    let fetch = agnus.cck_bus_plan().bitplane_dma_fetch_plane.map(|plane| {
                        BitplaneDmaFetch {
                            plane,
                            width_words: 1,
                        }
                    });
                    let line_ccks = agnus.current_line_ccks();
                    denise.tick(0, fetch, true, &mut agnus, &memory, line_ccks);
                    denise.tick(1, None, true, &mut agnus, &memory, line_ccks);
                    if agnus.hpos == 0xE2 {
                        break;
                    }
                    agnus.tick_cck();
                }
                let row = (0x30 - 0x19) * 2 * FB_WIDTH as usize;
                denise.framebuffer[row..row + FB_WIDTH as usize].to_vec()
            };
        let baseline = render(0);
        assert!(baseline[200..500].windows(2).any(|pair| pair[0] != pair[1]));
        for scroll in 1..16 {
            let pixels = render(scroll);
            let delay = usize::from(scroll) * 2;
            assert_eq!(
                &pixels[200 + delay..500 + delay],
                &baseline[200..500],
                "scroll {scroll} must delay the identical stream without selecting a neighbouring word"
            );
        }
    }

    #[test]
    fn ddfstrt_rewrite_after_match_does_not_rephase_pixels() {
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ocs::DeniseOcs;

        let mut matched = Agnus::new();
        matched.agnus_id = 0x2000;
        matched.dmacon = 0x0300; // DMAEN | BPLEN
        matched.bplcon0 = 0x1000; // lowres, one bitplane
        matched.ddfstrt = 0x0038;
        matched.ddfstop = 0x0060;
        matched.diwstrt = 0x2C81;
        matched.diwstop = 0x2CC1;
        matched.vpos = 0x0030;
        matched.bpl_pt[0] = 0x0000_1000;

        let mut memory = Memory::new(vec![0u8; 256 * 1024]);
        for word in 0..32u32 {
            memory.write_word(
                0x0000_1000 + word * 2,
                (word as u16).wrapping_mul(0x9E37) ^ 0xA55A,
            );
        }

        observe_ddf_start(&mut matched);
        let mut rewritten = matched.clone();
        rewritten.write_ddfstrt(0x0080);

        let mut reference = Denise::<DeniseOcs>::new();
        let mut after_write = Denise::<DeniseOcs>::new();
        settle_window(&mut reference, matched.diwstrt, matched.diwstop);
        settle_window(&mut after_write, matched.diwstrt, matched.diwstop);
        reference.ocs.set_palette(1, 0xFFF);
        after_write.ocs.set_palette(1, 0xFFF);

        loop {
            let reference_fetch = matched
                .cck_bus_plan()
                .bitplane_dma_fetch_plane
                .map(|plane| BitplaneDmaFetch {
                    plane,
                    width_words: 1,
                });
            let rewritten_fetch = rewritten
                .cck_bus_plan()
                .bitplane_dma_fetch_plane
                .map(|plane| BitplaneDmaFetch {
                    plane,
                    width_words: 1,
                });

            let matched_line_ccks = matched.current_line_ccks();
            let rewritten_line_ccks = rewritten.current_line_ccks();
            reference.tick(
                0,
                reference_fetch,
                true,
                &mut matched,
                &memory,
                matched_line_ccks,
            );
            after_write.tick(
                0,
                rewritten_fetch,
                true,
                &mut rewritten,
                &memory,
                rewritten_line_ccks,
            );
            reference.tick(1, None, true, &mut matched, &memory, matched_line_ccks);
            after_write.tick(1, None, true, &mut rewritten, &memory, rewritten_line_ccks);
            if matched.hpos == 0x0070 {
                break;
            }
            matched.tick_cck();
            rewritten.tick_cck();
        }

        assert_eq!(matched.ddf_start_match(), Some(0x0038));
        assert_eq!(rewritten.ddf_start_match(), Some(0x0038));
        assert_eq!(matched.bpl_pt[0], rewritten.bpl_pt[0]);
        assert!(
            reference.framebuffer().contains(&0xFFFF_FFFF),
            "the fixture must render foreground pixels",
        );
        assert_eq!(
            reference.framebuffer(),
            after_write.framebuffer(),
            "the live DDFSTRT register must not move an active pixel pipeline",
        );
    }

    #[test]
    fn early_ddf_primes_bitplane_shifter_before_framebuffer_viewport() {
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ocs::DeniseOcs;

        let mut agnus = Agnus::new();
        agnus.agnus_id = 0x2300;
        agnus.max_bitplanes = 8;
        agnus.dmacon = 0x0300; // DMAEN | BPLEN
        agnus.bplcon0 = 0x1200; // one lores bitplane, COLOR enabled
        agnus.ddfstrt = 0x0020;
        agnus.ddfstop = 0x00D8;
        agnus.diwstrt = 0x1B51;
        agnus.diwstop = 0x37D1;
        agnus.vpos = 0x001B;
        agnus.bpl_pt[0] = 0x0000_1000;

        let mut memory = Memory::new(vec![0u8; 256 * 1024]);
        memory.write_word(0x0000_1000, 0xFFFF);
        memory.write_word(0x0000_1002, 0x0000);

        let mut denise = Denise::<DeniseOcs>::new();
        settle_window(&mut denise, agnus.diwstrt, agnus.diwstop);
        denise.ocs.write_word(0x102, 0); // BPLCON1
        denise.ocs.set_palette(0, 0x000);
        denise.ocs.set_palette(1, 0xFFF);
        observe_ddf_start(&mut agnus);

        loop {
            let plan = agnus.cck_bus_plan();
            let line_ccks = agnus.current_line_ccks();
            denise.tick(
                0,
                plan.bitplane_dma_fetch_plane.map(|plane| BitplaneDmaFetch {
                    plane,
                    width_words: 1,
                }),
                true,
                &mut agnus,
                &memory,
                line_ccks,
            );
            denise.tick(1, None, true, &mut agnus, &memory, line_ccks);
            if agnus.hpos == 0x0031 {
                break;
            }
            agnus.tick_cck();
        }

        let row = usize::from(agnus.vpos - 0x0019) * 2;
        let retained = &denise.framebuffer[row * FB_WIDTH as usize..][..24];
        assert!(
            retained[..18].iter().all(|pixel| *pixel == 0xFFFF_FFFF),
            "the first fetched word must already be shifting when retained output begins",
        );
        assert!(
            retained[18..].iter().all(|pixel| *pixel == 0xFF00_0000),
            "the second fetched word must begin at the next serial-load boundary",
        );
    }

    #[test]
    fn hires_overfetch_keeps_identical_plane_streams_pixel_aligned() {
        use emu198x_commodore_agnus_ocs::Agnus;
        use emu198x_commodore_denise_ocs::DeniseOcs;

        let mut agnus = Agnus::new();
        agnus.agnus_id = 0x2000;
        agnus.dmacon = 0x0300;
        agnus.bplcon0 = 0xA302; // HIRES + 2 planes + COLOR
        agnus.ddfstrt = 0x0038;
        agnus.ddfstop = 0x00D8;
        agnus.diwstrt = 0x2C81;
        agnus.diwstop = 0x2CC1;
        agnus.bpl1mod = -4;
        agnus.bpl2mod = -4;
        agnus.bpl_pt[0] = 0x0000_1000;
        agnus.bpl_pt[1] = 0x0000_2000;

        let mut mem = Memory::new(vec![0u8; 256 * 1024]);
        for word in 0..176u32 {
            let value = (word as u16).wrapping_mul(0x9E37) ^ 0xA55A;
            mem.write_word(0x0000_1000 + word * 2, value);
            mem.write_word(0x0000_2000 + word * 2, value);
        }

        let mut denise = Denise::<DeniseOcs>::new();
        settle_window(&mut denise, agnus.diwstrt, agnus.diwstop);
        denise.ocs.set_palette(0, 0x000);
        denise.ocs.set_palette(1, 0xF00);
        denise.ocs.set_palette(2, 0x0F0);
        denise.ocs.set_palette(3, 0x00F);
        agnus.vpos = 0x002C;
        agnus.hpos = 0;
        for _ in 0..4 {
            loop {
                let plan = agnus.cck_bus_plan();
                let vertical_diw_active = agnus.vertical_diw_active();
                let line_ccks = agnus.current_line_ccks();
                denise.tick(
                    0,
                    plan.bitplane_dma_fetch_plane.map(|plane| BitplaneDmaFetch {
                        plane,
                        width_words: 1,
                    }),
                    vertical_diw_active,
                    &mut agnus,
                    &mem,
                    line_ccks,
                );
                denise.tick(1, None, vertical_diw_active, &mut agnus, &mem, line_ccks);
                let line_end = line_ccks - 1;
                let was_line_end = agnus.hpos == line_end;
                agnus.tick_cck();
                if was_line_end {
                    break;
                }
            }
        }

        for vpos in 0x002Cu16..0x0030 {
            let row = usize::from(vpos - 0x19) * 2;
            let first_visible = row * FB_WIDTH as usize + 82;
            let visible = &denise.framebuffer[first_visible..first_visible + 640];
            assert!(
                visible.contains(&0xFF00_00FF),
                "both planes must contribute foreground on line {vpos}"
            );
            assert!(
                visible
                    .iter()
                    .all(|pixel| matches!(*pixel, 0xFF00_0000 | 0xFF00_00FF)),
                "identical BPL1/BPL2 data must remain aligned on line {vpos}",
            );
        }
    }
}
