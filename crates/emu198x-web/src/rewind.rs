//! In-memory checkpoints and the inputs delivered between them.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::mem::size_of;

use emu198x_shell::machine::RunResult;
use emu198x_shell::query::SessionQueryProvider;
use emu198x_shell::{FamilyRuntime, InputEvent, MachineError};

use crate::{RgbaFrame, WebMachine};

pub(crate) const BYTE_LIMIT: usize = 8 * 1024 * 1024;
pub(crate) const CHECKPOINT_INTERVAL: usize = 50;
pub(crate) const SEEK_BATCH: usize = 5;

/// Inclusive range of frames available for rewind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RewindRange {
    /// First frame that can be restored and rendered.
    pub first: u32,
    /// Most recent recorded frame.
    pub last: u32,
}

/// Progress returned after a bounded batch of replay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RewindProgress {
    /// Frame reached so far.
    pub frame: u32,
    /// Requested destination.
    pub target: u32,
}

pub(crate) struct History {
    checkpoints: VecDeque<Checkpoint>,
    bytes: usize,
    limit: usize,
    pub(crate) discontinuous: bool,
}

pub(crate) struct Checkpoint {
    pub(crate) frame: u32,
    pub(crate) state: Box<[u8]>,
    pub(crate) inputs: Vec<Box<[InputEvent]>>,
    bytes: usize,
}

pub(crate) struct Seek {
    pub(crate) checkpoint: usize,
    pub(crate) progress: RewindProgress,
    pub(crate) rollback: Vec<u8>,
    pub(crate) frame: RgbaFrame,
    pub(crate) pending_input: Vec<InputEvent>,
    pub(crate) last_run_result: Option<RunResult>,
}

impl<R: FamilyRuntime, Q: SessionQueryProvider<R>> WebMachine<R, Q> {
    /// Begin a new, opt-in history from the current runtime state.
    ///
    /// # Errors
    /// Rejects a running seek or a state that cannot be saved within the budget.
    pub fn start_rewind(&mut self) -> Result<(), MachineError> {
        self.require_no_rewind_seek()?;
        let mut history = History::new(BYTE_LIMIT);
        if !history.push_checkpoint(self.save_state()?) {
            return Err(rewind_error("rewind checkpoint exceeds the history budget"));
        }
        self.rewind = Some(history);
        Ok(())
    }

    /// Discard rewind history, cancelling and rolling back an active seek.
    ///
    /// # Errors
    /// Reports a failure restoring the pre-seek state.
    pub fn stop_rewind(&mut self) -> Result<(), MachineError> {
        self.cancel_rewind()?;
        self.rewind = None;
        Ok(())
    }

    /// Frames that can currently be replayed to a rendered result.
    #[must_use]
    pub fn rewind_range(&self) -> Option<RewindRange> {
        self.rewind.as_ref()?.range()
    }

    /// Restore the checkpoint preceding a retained frame. Call
    /// [`advance_rewind`](Self::advance_rewind) to replay towards it.
    ///
    /// # Errors
    /// Rejects targets outside the retained range and reports snapshot errors.
    pub fn begin_rewind(&mut self, target: u32) -> Result<RewindProgress, MachineError> {
        self.require_no_rewind_seek()?;
        let Some((index, checkpoint)) = self
            .rewind
            .as_ref()
            .and_then(|history| history.preceding(target))
        else {
            return Err(rewind_error("rewind target is outside the retained range"));
        };
        let progress = RewindProgress {
            frame: checkpoint.frame,
            target,
        };
        let rollback = self.save_state()?;
        self.runtime.restore(&checkpoint.state)?;
        let seek = Seek {
            checkpoint: index,
            progress,
            rollback,
            frame: std::mem::take(&mut self.frame),
            pending_input: std::mem::take(&mut self.pending_input),
            last_run_result: self.last_run_result.take(),
        };
        self.rewind_seek = Some(seek);
        self.clear_rewind_audio();
        Ok(progress)
    }

    /// Replay at most five frames. Once the target is reached, the later
    /// history is discarded and normal execution can resume from that frame.
    ///
    /// # Errors
    /// Reports a missing seek or a runtime error. A failed batch is rolled back.
    pub fn advance_rewind(&mut self) -> Result<RewindProgress, MachineError> {
        let Some(mut seek) = self.rewind_seek.take() else {
            return Err(rewind_error("no rewind seek is active"));
        };
        let end = seek
            .progress
            .target
            .min(seek.progress.frame.saturating_add(SEEK_BATCH as u32));
        while seek.progress.frame < end {
            // Reborrow on each iteration so the runtime can run independently.
            if let Some(history) = &self.rewind {
                self.pending_input
                    .extend_from_slice(history.inputs(seek.checkpoint, seek.progress.frame));
            }
            if let Err(error) = self.run_frame() {
                self.rollback_rewind(seek)?;
                return Err(error);
            }
            self.pending_input.clear();
            seek.progress.frame += 1;
        }
        let progress = seek.progress;
        if progress.frame == progress.target {
            if let Some(history) = &mut self.rewind {
                history.truncate(progress.frame);
            }
        } else {
            self.rewind_seek = Some(seek);
        }
        self.clear_rewind_audio();
        Ok(progress)
    }

    /// Roll back a seek between batches. Returns whether a seek was active.
    ///
    /// # Errors
    /// Reports a failure restoring the pre-seek state.
    pub fn cancel_rewind(&mut self) -> Result<bool, MachineError> {
        let Some(seek) = self.rewind_seek.take() else {
            return Ok(false);
        };
        self.rollback_rewind(seek)?;
        Ok(true)
    }

    fn rollback_rewind(&mut self, seek: Seek) -> Result<(), MachineError> {
        if let Err(error) = self.runtime.restore(&seek.rollback) {
            self.rewind = None;
            return Err(error);
        }
        self.frame = seek.frame;
        self.pending_input = seek.pending_input;
        self.last_run_result = seek.last_run_result;
        self.clear_rewind_audio();
        Ok(())
    }

    fn clear_rewind_audio(&mut self) {
        let _ = self.audio.drain();
        self.pacer = crate::Pacer::new(self.pacer.frame_ms());
    }

    pub(crate) fn require_no_rewind_seek(&self) -> Result<(), MachineError> {
        if self.rewind_seek.is_some() {
            return Err(rewind_error("a rewind seek is active"));
        }
        Ok(())
    }

    pub(crate) fn prepare_rewind_frame(&mut self) {
        if self
            .rewind
            .as_ref()
            .is_some_and(|history| history.discontinuous)
        {
            self.rewind = None;
            let _ = self.start_rewind();
        } else if self.rewind.as_ref().is_some_and(History::needs_checkpoint) {
            let snapshot = self.save_state();
            if !self
                .rewind
                .as_mut()
                .is_some_and(|history| snapshot.is_ok_and(|state| history.push_checkpoint(state)))
            {
                self.rewind = None;
            }
        }
    }
}

fn rewind_error(operation: &'static str) -> MachineError {
    MachineError::UnsupportedOperation { operation }
}

impl History {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            checkpoints: VecDeque::new(),
            bytes: 0,
            limit,
            discontinuous: false,
        }
    }

    fn last_frame(&self) -> u32 {
        self.checkpoints.back().map_or(0, |checkpoint| {
            checkpoint.frame + checkpoint.inputs.len() as u32
        })
    }

    pub(crate) fn range(&self) -> Option<RewindRange> {
        let start = self.checkpoints.front()?.frame;
        let last = self.last_frame();
        (start < last).then(|| RewindRange {
            first: start + 1,
            last,
        })
    }

    pub(crate) fn needs_checkpoint(&self) -> bool {
        self.checkpoints
            .back()
            .is_none_or(|checkpoint| checkpoint.inputs.len() == CHECKPOINT_INTERVAL)
    }

    pub(crate) fn push_checkpoint(&mut self, state: Vec<u8>) -> bool {
        let bytes = state.len()
            + size_of::<Checkpoint>()
            + CHECKPOINT_INTERVAL * size_of::<Box<[InputEvent]>>();
        if bytes > self.limit || self.last_frame() > u32::MAX - CHECKPOINT_INTERVAL as u32 {
            return false;
        }
        self.checkpoints.push_back(Checkpoint {
            frame: self.last_frame(),
            state: state.into_boxed_slice(),
            inputs: Vec::with_capacity(CHECKPOINT_INTERVAL),
            bytes,
        });
        self.bytes += bytes;
        self.evict()
    }

    pub(crate) fn push_frame(&mut self, inputs: Vec<InputEvent>) -> bool {
        let Some(checkpoint) = self.checkpoints.back_mut() else {
            return false;
        };
        let bytes = inputs.iter().map(input_bytes).sum::<usize>();
        checkpoint.bytes += bytes;
        checkpoint.inputs.push(inputs.into_boxed_slice());
        self.bytes += bytes;
        self.evict()
    }

    fn evict(&mut self) -> bool {
        while self.bytes > self.limit {
            let Some(dropped) = self.checkpoints.pop_front() else {
                return false;
            };
            self.bytes -= dropped.bytes;
        }
        !self.checkpoints.is_empty()
    }

    pub(crate) fn preceding(&self, target: u32) -> Option<(usize, &Checkpoint)> {
        let range = self.range()?;
        if !(range.first..=range.last).contains(&target) {
            return None;
        }
        // The target's own snapshot cannot supply its completed host frame.
        self.checkpoints
            .iter()
            .enumerate()
            .rfind(|(_, checkpoint)| checkpoint.frame < target)
    }

    pub(crate) fn inputs(&self, checkpoint: usize, frame: u32) -> &[InputEvent] {
        let checkpoint = &self.checkpoints[checkpoint];
        &checkpoint.inputs[(frame - checkpoint.frame) as usize]
    }

    pub(crate) fn truncate(&mut self, frame: u32) {
        while self
            .checkpoints
            .back()
            .is_some_and(|last| last.frame > frame)
        {
            if let Some(dropped) = self.checkpoints.pop_back() {
                self.bytes -= dropped.bytes;
            }
        }
        if let Some(last) = self.checkpoints.back_mut() {
            let keep = (frame - last.frame) as usize;
            let bytes = last.inputs[keep..]
                .iter()
                .flatten()
                .map(input_bytes)
                .sum::<usize>();
            last.inputs.truncate(keep);
            last.bytes -= bytes;
            self.bytes -= bytes;
        }
        self.discontinuous = false;
    }
}

fn input_bytes(event: &InputEvent) -> usize {
    let owned = |text: &Cow<'_, str>| match text {
        Cow::Owned(text) => text.capacity(),
        Cow::Borrowed(_) => 0,
    };
    size_of::<InputEvent>()
        + match event {
            InputEvent::Key { name, .. }
            | InputEvent::Button { name, .. }
            | InputEvent::Axis { name, .. } => owned(name),
            InputEvent::PointerMotion { device, .. } => owned(device),
            InputEvent::PointerButton { device, button, .. } => owned(device) + owned(button),
            _ => 0,
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checkpoint_bytes(snapshot: usize) -> usize {
        snapshot + size_of::<Checkpoint>() + CHECKPOINT_INTERVAL * size_of::<Box<[InputEvent]>>()
    }

    #[test]
    fn retained_range_starts_after_the_oldest_checkpoint() {
        let mut history = History::new(2 * checkpoint_bytes(80));
        for _ in 0..2 {
            assert!(history.push_checkpoint(vec![0; 80]));
            for _ in 0..CHECKPOINT_INTERVAL {
                assert!(history.push_frame(Vec::new()));
            }
        }
        assert!(history.push_checkpoint(vec![0; 80]));
        assert!(history.push_frame(Vec::new()));
        assert_eq!(
            history.range(),
            Some(RewindRange {
                first: 51,
                last: 101
            })
        );
        assert!(history.preceding(50).is_none());
        assert_eq!(
            history.preceding(100).map(|(_, saved)| saved.frame),
            Some(50)
        );
        assert_eq!(
            history.preceding(101).map(|(_, saved)| saved.frame),
            Some(100)
        );
        assert!(history.bytes <= history.limit);
    }

    #[test]
    fn truncating_history_preserves_earlier_input_edges_in_order() {
        let mut history = History::new(BYTE_LIMIT);
        assert!(history.push_checkpoint(vec![0; 80]));
        let edge = |pressed| InputEvent::Key {
            name: Cow::Owned("Space".to_owned()),
            pressed,
        };
        assert!(history.push_frame(vec![edge(true), edge(false)]));
        assert!(history.push_frame(vec![edge(true)]));
        let before = history.bytes;
        history.truncate(1);
        assert_eq!(history.bytes, before - input_bytes(&edge(true)));
        assert_eq!(history.inputs(0, 0), &[edge(true), edge(false)]);
        assert!(history.preceding(2).is_none());
        assert!(history.push_frame(vec![edge(false)]));
        assert_eq!(history.inputs(0, 1), &[edge(false)]);
    }

    #[test]
    fn an_input_larger_than_the_budget_cannot_leave_partial_history() {
        let mut history = History::new(checkpoint_bytes(1) + size_of::<InputEvent>());
        assert!(history.push_checkpoint(vec![0]));
        assert!(!history.push_frame(vec![InputEvent::Key {
            name: Cow::Owned("Space".to_owned()),
            pressed: true,
        }]));
        assert_eq!(history.bytes, 0);
        assert!(history.range().is_none());
    }
}
