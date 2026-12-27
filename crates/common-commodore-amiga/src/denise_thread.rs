//! Drawing the picture on a second thread.
//!
//! For most of a field the machine only sends to the display chip: register
//! writes, strobes, bitplane words and the passing of time. So at the start of
//! a field the whole [`Denise`] is lent to a drawing thread, and those are put
//! in a queue for it to work through in the same order.
//!
//! The two threads never share the chip. Whatever needs an answer from it, such
//! as a CLXDAT read or the end of the field, first takes it back, which waits
//! for the queue to be drawn. A stand-in with a copy of its
//! registers takes its place meanwhile.

use std::sync::mpsc::{Receiver, Sender, channel};

use emu198x_commodore_denise_ocs::{BlankingRegisters, HorizontalBlanking};

use crate::denise::{BitplaneDmaInput, Denise, LineInputs, PendingBitplaneDma};
use crate::denise_chip::DeniseChip;
use crate::denise_counter::DeniseStrobe;
use crate::memory::Memory;

/// Jobs to collect before waking the drawing thread: a few lines' worth.
const JOBS_PER_BATCH: usize = 32;
/// Times the chip may be lent in one field. A program that keeps reading it
/// back is faster drawn on the machine's own thread.
const LOANS_PER_FIELD: u32 = 8;

const BPLCON3: u16 = 0x106;

/// What a board's horizontal blanking depends on for one output tick, besides
/// the chip itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlankingInputs {
    pub registers: BlankingRegisters,
    /// Level Agnus routes to the display chip, on boards that wire it.
    pub routed_level: bool,
}

impl BlankingInputs {
    /// For a board whose [`BlankingRule`] uses no Agnus registers.
    #[must_use]
    pub const fn from_routed_level(routed_level: bool) -> Self {
        Self {
            registers: BlankingRegisters {
                bplcon0: 0,
                hbstrt: 0,
                hbstop: 0,
            },
            routed_level,
        }
    }
}

impl From<BlankingRegisters> for BlankingInputs {
    fn from(registers: BlankingRegisters) -> Self {
        Self {
            registers,
            routed_level: false,
        }
    }
}

/// How a board works out horizontal blanking when its chip can't from the
/// registers alone.
pub struct BlankingRule<C> {
    /// Advance the chip to one output tick, given its comparison position and
    /// which half of the colour clock it is.
    pub advance: fn(&mut C, u16, u8, BlankingInputs) -> HorizontalBlanking,
    /// Whether [`DeniseChip::output_steady_pixels`] can do that for the ticks
    /// ahead, while these inputs hold.
    pub steady: fn(&C, BlankingInputs) -> bool,
}

impl<C> Clone for BlankingRule<C> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<C> Copy for BlankingRule<C> {}

/// A change to the concrete chip, with the sprite channel and data it takes.
pub type ChipChange<C> = fn(&mut C, usize, u64);

enum Job<C> {
    /// Output ticks in a row with the same inputs. `first` is a lores position
    /// from the line's start; `fetches` counts the batch's words they use.
    Ticks {
        first: u32,
        ticks: u32,
        fetches: usize,
        line: LineInputs,
        blanking: BlankingInputs,
    },
    Write(u16, u16),
    WriteBeforeOutput(u16, u16),
    Strobe(DeniseStrobe),
    Change(ChipChange<C>, usize, u64),
}

struct Batch<C> {
    jobs: Vec<Job<C>>,
    /// Bitplane words, each with its tick's place in its run.
    fetches: Vec<(u32, PendingBitplaneDma)>,
}

impl<C> Default for Batch<C> {
    fn default() -> Self {
        Self {
            jobs: Vec::new(),
            fetches: Vec::new(),
        }
    }
}

enum Message<C: DeniseChip> {
    Lend(Box<Denise<C>>),
    Draw(Batch<C>),
    GiveBack,
}

struct DrawingThread<C: DeniseChip> {
    work: Sender<Message<C>>,
    chips: Receiver<Box<Denise<C>>>,
    /// Drawn batches, returned to reuse their allocations.
    drawn: Receiver<Batch<C>>,
    batch: Batch<C>,
    /// What the machine holds while the chip is lent, kept between loans.
    stand_in: Option<Box<Denise<C>>>,
    /// The field the chip was lent for, while it is.
    lent_for: Option<u64>,
    loans: u32,
}

/// The drawing thread, if there is one. Never saved or copied: a chip restored
/// from a saved state starts without.
pub(crate) struct Drawing<C: DeniseChip>(Option<Box<DrawingThread<C>>>);

impl<C: DeniseChip> Default for Drawing<C> {
    fn default() -> Self {
        Self(None)
    }
}

impl<C: DeniseChip> Clone for Drawing<C> {
    fn clone(&self) -> Self {
        Self(None)
    }
}

impl<C: DeniseChip> Drawing<C> {
    fn lent(&mut self) -> Option<&mut DrawingThread<C>> {
        self.0
            .as_deref_mut()
            .filter(|thread| thread.lent_for.is_some())
    }

    /// Queue a job if the chip is lent. Returns whether it was.
    fn queue(&mut self, job: Job<C>) -> bool {
        let Some(thread) = self.lent() else {
            return false;
        };
        thread.batch.jobs.push(job);
        true
    }
}

impl<C: DeniseChip> DrawingThread<C> {
    fn send(&self, message: Message<C>) {
        self.work
            .send(message)
            .expect("the drawing thread stopped: its panic is reported above");
    }

    fn send_batch(&mut self) {
        let empty = self.drawn.try_recv().unwrap_or_default();
        let batch = std::mem::replace(&mut self.batch, empty);
        self.send(Message::Draw(batch));
    }
}

impl<C: DeniseChip + Send + 'static> Denise<C> {
    /// Draw on a second thread while ticks may wait, or stop doing so.
    ///
    /// Does nothing where a thread can't be started, such as in a browser.
    pub fn set_drawing_thread(&mut self, enabled: bool) {
        if enabled == self.drawing.0.is_some() {
            return;
        }
        self.take_back();
        self.drawing.0 = None;
        if !enabled {
            return;
        }
        let (work, jobs) = channel();
        let (chip_sender, chips) = channel();
        let (drawn_sender, drawn) = channel();
        let started = std::thread::Builder::new()
            .name("amiga-display".into())
            .spawn(move || draw(&jobs, &chip_sender, &drawn_sender));
        if started.is_ok() {
            self.drawing.0 = Some(Box::new(DrawingThread {
                work,
                chips,
                drawn,
                batch: Batch::default(),
                stand_in: None,
                lent_for: None,
                loans: 0,
            }));
        }
    }
}

impl<C: DeniseChip> Denise<C> {
    /// Use a board's own rule for horizontal blanking when drawing late.
    pub fn set_blanking_rule(&mut self, rule: BlankingRule<C>) {
        self.blanking_rule = Some(rule);
    }

    /// Let the chip be lent again, at the start of a run window.
    pub(crate) fn renew_loans(&mut self) {
        if let Some(thread) = &mut self.drawing.0 {
            thread.loans = LOANS_PER_FIELD;
        }
    }

    /// Get the chip back with everything drawn, if it was lent.
    pub(crate) fn take_back(&mut self) {
        let Some(thread) = self.drawing.lent() else {
            return;
        };
        thread.send_batch();
        thread.send(Message::GiveBack);
        let mut chip = thread
            .chips
            .recv()
            .expect("the drawing thread stopped: its panic is reported above");
        thread.lent_for = None;
        std::mem::swap(self, &mut chip);
        std::mem::swap(&mut self.drawing, &mut chip.drawing);
        if let Some(thread) = &mut self.drawing.0 {
            thread.stand_in = Some(chip);
        }
    }

    fn lend(&mut self, field: u64) {
        let Some(thread) = &mut self.drawing.0 else {
            return;
        };
        thread.loans -= 1;
        let mut chip = thread
            .stand_in
            .take()
            .unwrap_or_else(|| Box::new(Self::without_framebuffer()));
        std::mem::swap(self, &mut chip);
        std::mem::swap(&mut self.drawing, &mut chip.drawing);
        self.ocs.clone_from(&chip.ocs);
        self.let_ticks_wait();
        if let Some(thread) = &mut self.drawing.0 {
            thread.lent_for = Some(field);
            thread.send(Message::Lend(chip));
        }
    }

    /// Whether the chip can be lent on this tick.
    fn can_lend(&self, thread: &DrawingThread<C>, line: &LineInputs) -> bool {
        self.ticks_may_wait()
            && thread.loans > 0
            && line.dma_stages_started
            && self.prior_line_raster.is_none()
            && self.has_no_line_modulo()
    }

    /// Queue one output tick for the drawing thread, lending it the chip first
    /// if need be. Returns false, leaving the tick to the caller, if the chip
    /// has to stay here.
    #[allow(clippy::too_many_arguments)]
    pub fn queue_tick(
        &mut self,
        phase: u8,
        fetch: Option<BitplaneDmaInput>,
        vertical_diw_active: bool,
        blanking: BlankingInputs,
        agnus: &mut emu198x_commodore_agnus_ocs::Agnus,
        memory: &Memory,
        line_ccks: u16,
    ) -> bool {
        let Some(thread) = &self.drawing.0 else {
            return false;
        };
        let line = LineInputs::new(agnus, vertical_diw_active, line_ccks);
        match thread.lent_for {
            None => {
                if !self.can_lend(thread, &line) {
                    return false;
                }
                self.catch_up();
                self.lend(line.vbl_count);
            }
            // The last row runs on into the next field. Finishing it here
            // ends the field on the same tick as without a thread.
            Some(field) if field != line.vbl_count => {
                self.take_back();
                return false;
            }
            Some(_) => {}
        }
        let at = u32::from(agnus.hpos) * 2 + u32::from(phase);
        let words = fetch.map(|fetch| self.fetch_bitplane_words(fetch, agnus, memory));
        let Some(thread) = self.drawing.lent() else {
            unreachable!("the chip has just been lent");
        };
        if let Some(Job::Ticks {
            first,
            ticks,
            fetches,
            line: held,
            blanking: held_blanking,
        }) = thread.batch.jobs.last_mut()
            && at == *first + *ticks
            && held.same_as(&line)
            && *held_blanking == blanking
        {
            if let Some(words) = words {
                thread.batch.fetches.push((*ticks, words));
                *fetches += 1;
            }
            *ticks += 1;
            return true;
        }
        if thread.batch.jobs.len() >= JOBS_PER_BATCH {
            thread.send_batch();
        }
        thread.batch.fetches.extend(words.map(|words| (0, words)));
        thread.batch.jobs.push(Job::Ticks {
            first: at,
            ticks: 1,
            fetches: usize::from(words.is_some()),
            line,
            blanking,
        });
        true
    }

    pub(crate) fn queue_write(&mut self, offset: u16, val: u16) -> bool {
        let queued = self.drawing.queue(Job::Write(offset, val));
        if queued && offset == BPLCON3 {
            // The machine logs this one with each palette write.
            self.ocs.write_word(offset, val);
        }
        queued
    }

    pub(crate) fn queue_write_before_output(&mut self, offset: u16, val: u16) -> bool {
        self.drawing.queue(Job::WriteBeforeOutput(offset, val))
    }

    pub(crate) fn queue_strobe(&mut self, strobe: DeniseStrobe) -> bool {
        self.drawing.queue(Job::Strobe(strobe))
    }

    /// Change the concrete chip between output ticks.
    pub fn change_chip(&mut self, change: ChipChange<C>, channel: usize, value: u64) {
        if !self.drawing.queue(Job::Change(change, channel, value)) {
            self.catch_up();
            change(&mut self.ocs, channel, value);
        }
    }

    /// The concrete chip with everything up to now drawn, for reads that need
    /// its live state.
    pub fn settled_chip(&mut self) -> &mut C {
        self.take_back();
        self.catch_up();
        &mut self.ocs
    }

    fn draw_batch(&mut self, batch: &mut Batch<C>) {
        let mut fetches = batch.fetches.drain(..);
        for job in batch.jobs.drain(..) {
            match job {
                Job::Ticks {
                    first,
                    ticks,
                    fetches: count,
                    line,
                    blanking,
                } => self.draw_ticks(first, ticks, line, blanking, fetches.by_ref().take(count)),
                Job::Write(offset, val) => self.write_word(offset, val),
                Job::WriteBeforeOutput(offset, val) => {
                    self.write_word_before_output_tick(offset, val);
                }
                Job::Strobe(strobe) => self.service_timing_strobe(strobe),
                Job::Change(change, channel, value) => change(&mut self.ocs, channel, value),
            }
        }
    }
}

/// The drawing thread: runs until the machine drops its end.
fn draw<C: DeniseChip>(
    work: &Receiver<Message<C>>,
    chips: &Sender<Box<Denise<C>>>,
    drawn: &Sender<Batch<C>>,
) {
    let mut lent: Option<Box<Denise<C>>> = None;
    while let Ok(message) = work.recv() {
        match message {
            Message::Lend(chip) => lent = Some(chip),
            Message::Draw(mut batch) => {
                if let Some(chip) = &mut lent {
                    chip.draw_batch(&mut batch);
                }
                // Nobody left to reuse it is no loss.
                let _ = drawn.send(batch);
            }
            Message::GiveBack => {
                if let Some(chip) = lent.take()
                    && chips.send(chip).is_err()
                {
                    return;
                }
            }
        }
    }
}
