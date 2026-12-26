//! Count steps that have entered their final, delivery-only phase.
//! A step remains in the driver's flight set and owns its bundle until it
//! finishes. Only the admission calculation changes.

use std::{
    collections::BTreeMap,
    future::Future,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
use tokio::sync::Notify;

tokio::task_local! {
    // Scoped to polling one executor future, even when sibling futures
    // alternate on the same worker. No detached task can inherit it.
    static CURRENT: Option<DeliverySignal>;
}

pub(super) struct DeliverySignal {
    delivering: Arc<AtomicBool>,
    changed: Arc<Notify>,
}

/// Called only once proving and chain work for this step are over.
pub(crate) fn entering_delivery() {
    let _ = CURRENT.try_with(|signal| {
        if let Some(signal) = signal {
            signal.delivering.store(true, Ordering::Release);
            signal.changed.notify_one();
        }
    });
}

#[derive(Default)]
pub(super) struct Overlap {
    changed: Arc<Notify>,
    steps: BTreeMap<usize, Arc<AtomicBool>>,
}

impl Overlap {
    /// Recount on every wake. Multiple notifications may coalesce, or a
    /// step may already have completed before the driver polls again.
    pub(super) fn capacity(&self, limit: usize) -> usize {
        let delivering = self
            .steps
            .values()
            .filter(|flag| flag.load(Ordering::Acquire))
            .count();
        limit.saturating_add(delivering.min(limit))
    }

    pub(super) fn track(&mut self, sequence: usize) -> DeliverySignal {
        let delivering = Arc::new(AtomicBool::new(false));
        self.steps.insert(sequence, delivering.clone());
        DeliverySignal {
            delivering,
            changed: self.changed.clone(),
        }
    }

    pub(super) fn finish(&mut self, sequence: usize) {
        self.steps.remove(&sequence);
    }

    pub(super) async fn changed(&self) {
        self.changed.notified().await;
    }
}

pub(super) async fn scoped<F: Future>(signal: Option<DeliverySignal>, step: F) -> F::Output {
    CURRENT.scope(signal, step).await
}
