//! Drawing Lisa's pixels in runs instead of one tick at a time.
//!
//! Most lores pixels leave Denise with nothing to decide: no register is on
//! its way, no window or blanking edge is near and no sprite starts. While
//! [`Denise::set_deferral`] is on, such ticks are only counted. Anything that
//! could change what they show, or read what they did, first calls
//! [`Denise::catch_up`], which draws them all with the inputs they had.
//!
//! Bitplane words are the one input that arrives too often to end a run, so
//! they are fetched on time and kept with the tick that fetched them.

use crate::denise::{BitplaneDmaInput, Denise, FB_HEIGHT, LineInputs, PendingBitplaneDma};
use crate::denise_chip::{DeniseChip, HorizontalDiwComparatorPhase};
use crate::denise_thread::BlankingInputs;
use crate::memory::Memory;
use emu198x_commodore_denise_ocs::{HorizontalBlanking, SteadyRun};

/// Colour clocks at the start of a line that finish the previous row and
/// deliver the line's strobe. They always take the ordinary path.
const FIRST_DEFERRED_CCK: u16 = 0x17;

/// Consecutive output ticks on one line that have not been drawn yet.
#[derive(Debug, Clone, Default)]
pub(crate) struct DeferredRun {
    enabled: bool,
    ticks: u32,
    /// Position of the first tick, in lores pixels from the line's start.
    first: u32,
    inputs: Option<(LineInputs, BlankingInputs)>,
    /// Bitplane words, each with the tick that fetched it.
    fetches: Vec<(u32, PendingBitplaneDma)>,
    /// Samples of the run being drawn, kept to reuse the allocation.
    samples: Vec<u32>,
}

impl<C: DeniseChip> Denise<C> {
    /// Allow output ticks to wait. Turning this off draws any that have.
    ///
    /// Framebuffer, chip state and collisions are only current while nothing
    /// waits, so a caller must turn it off before looking at them.
    pub fn set_deferral(&mut self, enabled: bool) {
        self.take_back();
        self.catch_up();
        self.deferred.enabled = enabled;
        self.renew_loans();
    }

    pub(crate) const fn ticks_may_wait(&self) -> bool {
        self.deferred.enabled
    }

    /// Mark a stand-in for a lent chip as taking ticks.
    pub(crate) fn let_ticks_wait(&mut self) {
        self.deferred.enabled = true;
    }

    /// Take one output tick without drawing it, if it can wait.
    ///
    /// Returns false, leaving everything as it was, if it cannot. The caller
    /// must then call [`Self::catch_up`] and output the tick itself.
    #[allow(clippy::too_many_arguments)]
    pub fn defer_tick(
        &mut self,
        phase: u8,
        fetch: Option<BitplaneDmaInput>,
        vertical_diw_active: bool,
        blanking: BlankingInputs,
        agnus: &mut emu198x_commodore_agnus_ocs::Agnus,
        memory: &Memory,
        line_ccks: u16,
    ) -> bool {
        if !self.deferred.enabled {
            return false;
        }
        if self.queue_tick(
            phase,
            fetch,
            vertical_diw_active,
            blanking,
            agnus,
            memory,
            line_ccks,
        ) {
            return true;
        }
        // The last colour clock saves the line's context for the next one.
        if agnus.hpos + 1 >= line_ccks {
            return false;
        }
        let tick = u32::from(agnus.hpos) * 2 + u32::from(phase);
        let line = LineInputs::new(agnus, vertical_diw_active, line_ccks);
        if self.deferred.ticks != 0 {
            if tick != self.deferred.first + self.deferred.ticks
                || !self
                    .deferred
                    .inputs
                    .as_ref()
                    .is_some_and(|(held, held_blanking)| {
                        held.same_as(&line) && *held_blanking == blanking
                    })
            {
                return false;
            }
        } else {
            if agnus.hpos < FIRST_DEFERRED_CCK || !self.can_start_run(&line, blanking) {
                return false;
            }
            self.deferred.first = tick;
            self.deferred.inputs = Some((line, blanking));
        }
        if let Some(fetch) = fetch {
            let words = self.fetch_bitplane_words(fetch, agnus, memory);
            self.deferred.fetches.push((self.deferred.ticks, words));
        }
        self.deferred.ticks += 1;
        true
    }

    /// Draw ticks from lores position `first` that share their inputs, with the
    /// words fetched in them.
    pub(crate) fn draw_ticks(
        &mut self,
        first: u32,
        ticks: u32,
        line: LineInputs,
        blanking: BlankingInputs,
        fetches: impl Iterator<Item = (u32, PendingBitplaneDma)>,
    ) {
        let last_cck = u32::from(line.line_ccks.saturating_sub(1)) * 2;
        let mut fetches = fetches.peekable();
        let mut tick = 0;
        while tick < ticks {
            let position = first + tick;
            if position >= u32::from(FIRST_DEFERRED_CCK) * 2
                && position < last_cck
                && self.can_start_run(&line, blanking)
            {
                let run = ticks.min(last_cck - first) - tick;
                self.deferred.first = position;
                self.deferred.ticks = run;
                self.deferred.inputs = Some((line, blanking));
                while let Some((at, words)) = fetches.next_if(|&(at, _)| at < tick + run) {
                    self.deferred.fetches.push((at - tick, words));
                }
                self.draw_deferred_run();
                tick += run;
                continue;
            }
            let blanked = self.advance_blanking(position, blanking);
            let fetched = fetches
                .next_if(|&(at, _)| at == tick)
                .map(|(_, words)| words);
            self.output_tick(
                (position & 1) as u8,
                (position / 2) as u16,
                line,
                fetched,
                blanked,
            );
            tick += 1;
        }
    }

    /// Horizontal blanking for the output tick at a lores position.
    fn advance_blanking(&mut self, position: u32, blanking: BlankingInputs) -> HorizontalBlanking {
        if let Some(rule) = self.blanking_rule {
            let counter = self.horizontal_counter.position();
            return (rule.advance)(&mut self.ocs, counter, (position & 1) as u8, blanking);
        }
        self.prepare_output_timing_strobe();
        let next = self.horizontal_counter.next_comparison_position();
        self.ocs.blanking_for_next_counter(next, blanking.registers)
    }

    /// Whether the board has nothing of its own in flight.
    fn can_start_run(&self, line: &LineInputs, blanking: BlankingInputs) -> bool {
        let line_begun = self.last_begin_line == Some(line.vpos);
        let line_settled = if line.vertical_diw_active {
            line_begun
        } else {
            self.last_begin_line.is_none()
                || (line_begun && Self::retains_lores_tail(line) && line.ddf_start.is_some())
        };
        line.dma_stages_started
            && line_settled
            && self
                .blanking_rule
                .is_none_or(|rule| (rule.steady)(&self.ocs, blanking))
            && self.prior_line_raster.is_none()
            && self.pending_early_writes.is_empty()
            && !self.horizontal_window.write_in_flight()
            && !self.horizontal_counter.strobe_in_flight()
            && self.ocs.horizontal_diw_comparator_phase()
                == HorizontalDiwComparatorPhase::BeforeOutput
    }

    /// Draw every tick that is waiting.
    #[inline]
    pub fn catch_up(&mut self) {
        if self.deferred.ticks != 0 {
            self.draw_deferred_run();
        }
    }

    fn draw_deferred_run(&mut self) {
        let ticks = std::mem::take(&mut self.deferred.ticks);
        let first = self.deferred.first;
        let Some((line, blanking)) = self.deferred.inputs.take() else {
            unreachable!("waiting ticks always have inputs");
        };
        let fetches = std::mem::take(&mut self.deferred.fetches);
        let mut samples = std::mem::take(&mut self.deferred.samples);
        samples.resize(ticks as usize * C::OUTPUT_SAMPLES_PER_LORES as usize, 0);

        self.ocs.sync_bplcon0_input(line.bplcon0);
        self.ocs.set_interlace_active(line.bplcon0 & 4 != 0);
        self.ocs.set_lof(line.lof);

        let mut waiting = fetches.iter().peekable();
        let mut sprites_enabled = false;
        let mut tick = 0;
        while tick < ticks {
            let fetched = waiting
                .next_if(|(at, _)| *at == tick)
                .map(|&(_, words)| words);
            // Plane 1's word lets sprites show from its fetch, and starts the
            // copy to the shifters once latched. Other planes only fill
            // holding registers, which nothing reads until then.
            let is_plane_1 = |words: &PendingBitplaneDma| words.plane == 0;
            if fetched.as_ref().is_some_and(is_plane_1) {
                self.ocs.enable_sprites_from_bpl1dat();
                sprites_enabled = true;
            }
            let end = self.end_of_steady_words(
                first + tick,
                ticks - tick,
                fetched,
                waiting.clone().map(|&(at, words)| (at - tick, words)),
                sprites_enabled,
            );
            let steady = self.draw_steady_pixels(first + tick, end, &line, blanking, &mut samples);
            if steady == 0 {
                let position = first + tick;
                let blanked = self.advance_blanking(position, blanking);
                self.output_tick(
                    (position & 1) as u8,
                    (position / 2) as u16,
                    line,
                    fetched,
                    blanked,
                );
                tick += 1;
                continue;
            }
            // Move the words through the board's holding stage, in the same
            // colour clocks as the ordinary path would.
            let end = tick + steady;
            let mut arriving = fetched;
            let mut at = tick;
            while at < end {
                if (first + at) & 1 == 0 {
                    let retired = self.pending_bitplane_dma.take();
                    self.pending_bitplane_dma = arriving.take();
                    if let Some(retired) = retired {
                        self.latch_bitplane_words(retired);
                    }
                    if self.pending_bitplane_dma.is_none() {
                        // Nothing to retire until the next fetch.
                        at = waiting.peek().map_or(end, |&&(next, _)| next.min(end));
                    } else {
                        at += 2;
                    }
                } else {
                    at += 1;
                }
                if at < end {
                    arriving = waiting
                        .next_if(|(next, _)| *next == at)
                        .map(|&(_, words)| words);
                }
            }
            tick = end;
        }
        self.deferred.fetches = fetches;
        self.deferred.fetches.clear();
        self.deferred.samples = samples;
    }

    /// How many of the next `ticks` pixels come out before a plane 1 word can
    /// change what the chip does. The pixel that latches one still counts.
    fn end_of_steady_words(
        &self,
        position: u32,
        ticks: u32,
        fetched: Option<PendingBitplaneDma>,
        waiting: impl Iterator<Item = (u32, PendingBitplaneDma)>,
        sprites_enabled: bool,
    ) -> u32 {
        // A word latches after the first pixel of the colour clock following
        // its fetch, which is two pixels later.
        let to_next_cck = position & 1;
        if self
            .pending_bitplane_dma
            .is_some_and(|words| words.plane == 0)
        {
            return ticks.min(to_next_cck + 1);
        }
        if fetched.is_some_and(|words| words.plane == 0) {
            return ticks.min(3);
        }
        for (at, words) in waiting {
            if words.plane == 0 {
                return ticks.min(if sprites_enabled { at + 3 } else { at });
            }
        }
        ticks
    }

    /// Draw up to `ticks` pixels from lores position `position`, if the chip
    /// can take them together. Returns how many it drew.
    fn draw_steady_pixels(
        &mut self,
        position: u32,
        ticks: u32,
        line: &LineInputs,
        blanking: BlankingInputs,
        samples: &mut [u32],
    ) -> u32 {
        // First and last retained lores pixel, and first retained line. See
        // the viewport constants in `output_tick`.
        const VIEWPORT_PIXELS: std::ops::Range<u32> = (0x2C + 4) * 2..(0xEC + 4) * 2;
        const VIEWPORT_LINES: std::ops::Range<u16> = 0x19..0x139;

        let lisa = C::OUTPUT_SAMPLES_PER_LORES == 4;
        let per_pixel = C::OUTPUT_SAMPLES_PER_LORES as usize;
        let beam_x = self.horizontal_counter.position();
        let ticks = (ticks as usize).min(self.horizontal_window.ticks_until_edge(beam_x, lisa));
        if ticks == 0 {
            return 0;
        }
        let window_open = self.horizontal_diw_active;
        let run = SteadyRun {
            beam_x,
            beam_y: line.vpos,
            horizontal_window: window_open,
            vertical_window: line.vertical_diw_active,
            retain_playfield: !line.vertical_diw_active
                && Self::retains_lores_tail(line)
                && self.last_begin_line == Some(line.vpos)
                && line.ddf_start.is_some(),
        };
        let samples = &mut samples[..ticks * per_pixel];
        let (drawn, blanked) = self
            .ocs
            .output_steady_pixels(run, blanking.registers, samples);
        if drawn == 0 {
            return 0;
        }
        self.horizontal_window.pass_edgeless_ticks(window_open);
        self.horizontal_counter.pass_output_ticks(drawn);

        let drawn = drawn as u32;
        let shown =
            position.max(VIEWPORT_PIXELS.start)..(position + drawn).min(VIEWPORT_PIXELS.end);
        if !shown.is_empty() && VIEWPORT_LINES.contains(&line.vpos) {
            let samples = &mut samples[(shown.start - position) as usize * per_pixel
                ..(shown.end - position) as usize * per_pixel];
            let border = !(line.vertical_diw_active && window_open);
            if blanked || self.ocs.border_blanking_for_output(!border) {
                samples.fill(0xFF00_0000);
            }
            let top = u32::from(line.vpos - VIEWPORT_LINES.start) * 2;
            let rows = if line.bplcon0 & 4 == 0 {
                top..top + 2
            } else {
                top + u32::from(!line.lof)..top + u32::from(!line.lof) + 1
            };
            debug_assert!(rows.end <= FB_HEIGHT);
            for row in rows {
                let start = (row * Self::FRAMEBUFFER_WIDTH) as usize
                    + (shown.start - VIEWPORT_PIXELS.start) as usize * per_pixel;
                self.framebuffer[start..start + samples.len()].copy_from_slice(samples);
            }
        }
        drawn
    }
}
