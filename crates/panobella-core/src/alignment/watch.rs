//! Cancelling a running alignment and following its progress.

use super::AlignmentError;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Receives `(step, done, total)`: how many photos are detected or pairs
/// matched. A step starts at zero and can come up again.
pub type StepProgress = dyn Fn(&'static str, usize, usize) + Send + Sync;

/// The cancel flag and progress callback of an alignment. The default never
/// cancels and reports nothing.
#[derive(Clone, Default)]
pub struct Watch {
    pub cancel: Option<Arc<AtomicBool>>,
    pub progress: Option<Arc<StepProgress>>,
}

impl Watch {
    pub fn is_cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(|c| c.load(Ordering::Relaxed))
    }

    /// Checked before every photo and every pair.
    pub(super) fn check(&self) -> super::Result<()> {
        if self.is_cancelled() {
            Err(AlignmentError::Cancelled)
        } else {
            Ok(())
        }
    }

    /// Announce a step of `total` parts.
    pub(super) fn start(&self, step: &'static str, total: usize) -> StepCounter<'_> {
        let counter = StepCounter {
            watch: self,
            step,
            total,
            done: Mutex::new(0),
        };
        counter.report(0);
        counter
    }
}

/// Counts the finished parts of a step, from any thread and in order.
pub(super) struct StepCounter<'a> {
    watch: &'a Watch,
    step: &'static str,
    total: usize,
    done: Mutex<usize>,
}

impl StepCounter<'_> {
    pub(super) fn one_done(&self) {
        // Reported under the lock, or a later count could arrive first.
        let mut done = self.done.lock().unwrap_or_else(|p| p.into_inner());
        *done += 1;
        self.report(*done);
    }

    fn report(&self, done: usize) {
        if let Some(progress) = self.watch.progress.as_ref().filter(|_| self.total > 0) {
            progress(self.step, done, self.total);
        }
    }
}
