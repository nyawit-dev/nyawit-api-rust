//! The app's side of the storage thread. Writes are queued the moment they
//! happen, so they land in order and never block the UI. A write that fails
//! sends its message to a feed the app subscribes to ([`Store::failures`]),
//! so handlers stay as they are and their tasks are only their own.
//!
//! The failure feed is bounded: a store that keeps failing (a full disk, a
//! vanished folder) must not queue one message per write forever while the
//! UI is busy. Pending duplicates coalesce into one message, and failures
//! past the bound are dropped and logged — the first ones already told the
//! user saving is broken and re-dirtied the session for a retry.

use std::collections::VecDeque;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, PoisonError};

use iced::Subscription;
use iced::futures::stream;
use nyawit_core::store::{Change, StoreError, WorkspaceStore};
use nyawit_store::{FileStore, StoreThread};
use tokio::sync::mpsc;

use crate::message::{AppMsg, Message};

pub(crate) struct Store {
    thread: StoreThread,
    /// `false` when the data is read-only (another window holds it, or a
    /// newer build wrote it): writes are dropped, and the status line says
    /// why.
    writable: bool,
    failed: mpsc::Sender<Message>,
    feed: Feed,
}

/// The receiving end of the failure feed, taken once by its subscription.
#[derive(Clone)]
struct Feed(Arc<Mutex<Option<mpsc::Receiver<Message>>>>);

impl Hash for Feed {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.0).hash(state);
    }
}

impl Store {
    pub(crate) fn spawn(store: FileStore, writable: bool) -> std::io::Result<Self> {
        let (failed, feed) = mpsc::channel(FAILURE_FEED_CAPACITY);
        Ok(Self {
            thread: StoreThread::spawn(store)?,
            writable,
            failed,
            feed: Feed(Arc::new(Mutex::new(Some(feed)))),
        })
    }

    pub(crate) fn writable(&self) -> bool {
        self.writable
    }

    /// Queues `changes` as one transaction.
    pub(crate) fn write(&self, changes: Vec<Change>) {
        self.write_with(
            move |store| store.apply(&changes),
            |error| Message::App(AppMsg::StoreFailed(error)),
        );
    }

    /// Queues `job`, a write whose failure becomes `on_failure`'s message.
    pub(crate) fn write_with(
        &self,
        job: impl FnOnce(&mut FileStore) -> Result<(), StoreError> + Send + 'static,
        on_failure: impl FnOnce(String) -> Message + Send + 'static,
    ) {
        if !self.writable {
            return;
        }
        let failed = self.failed.clone();
        // Queued as it is called; nothing has to wait for it.
        drop(self.thread.run(move |store| {
            if let Err(e) = job(store) {
                match failed.try_send(on_failure(e.to_string())) {
                    Ok(()) => {}
                    // The feed is gone only when the app is.
                    Err(mpsc::error::TrySendError::Closed(_)) => {}
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        log::error!(
                            "a save failure was dropped: {FAILURE_FEED_CAPACITY}                              failures are already waiting for the UI"
                        );
                    }
                }
            }
            Ok(())
        }));
    }

    /// Runs `job`, which only reads, after every write queued before it.
    pub(crate) fn read<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut FileStore) -> Result<T, StoreError> + Send + 'static,
    ) -> impl Future<Output = Result<T, String>> + Send + 'static {
        let read = self.thread.run(job);
        async move { read.await.map_err(|e| e.to_string()) }
    }

    /// Waits until every write queued so far has landed.
    pub(crate) fn flush(&self) -> Result<(), String> {
        self.thread
            .run_blocking(|_| Ok(()))
            .map_err(|e| e.to_string())
    }

    /// The messages of writes that failed, as they fail. Whatever else is
    /// already pending is drained with each message and consecutive
    /// duplicates coalesce, so a burst of identical failures (every write
    /// hitting the same full disk) reaches the UI once.
    pub(crate) fn failures(&self) -> Subscription<Message> {
        Subscription::run_with(self.feed.clone(), |feed| {
            let feed = feed.0.lock().unwrap_or_else(PoisonError::into_inner).take();
            stream::unfold(
                feed.map(|feed| (feed, VecDeque::new())),
                |state| async move {
                    let (mut feed, mut pending) = state?;
                    if pending.is_empty() {
                        pending.push_back(feed.recv().await?);
                        while let Ok(message) = feed.try_recv() {
                            pending.push_back(message);
                        }
                        pending = coalesce_failures(pending);
                    }
                    let message = pending.pop_front()?;
                    Some((message, Some((feed, pending))))
                },
            )
        })
    }

    /// The failures of every write queued so far, for tests, which run no
    /// subscriptions.
    #[cfg(test)]
    pub(crate) fn failed_so_far(&self) -> Vec<Message> {
        self.flush().expect("queued writes land");
        let mut feed = self.feed.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut failed = VecDeque::new();
        while let Some(message) = feed.as_mut().and_then(|feed| feed.try_recv().ok()) {
            failed.push_back(message);
        }
        coalesce_failures(failed).into_iter().collect()
    }
}

impl Drop for Store {
    /// What was queued lands before the store goes, so a state dropped to
    /// restart the app (or by a test) never races its own last writes.
    fn drop(&mut self) {
        if let Err(e) = self.flush() {
            log::error!("queued writes were lost: {e}");
        }
    }
}

/// Pending save failures kept for the UI. Far more than a person can act
/// on; the bound only exists so a failing store cannot grow the queue
/// without limit.
const FAILURE_FEED_CAPACITY: usize = 64;

/// Collapses consecutive identical failure messages into one. Distinct
/// failures keep their order; only exact repeats of the message before
/// them (the same write error, again) are dropped.
fn coalesce_failures(pending: VecDeque<Message>) -> VecDeque<Message> {
    let mut coalesced: VecDeque<Message> = VecDeque::with_capacity(pending.len());
    for message in pending {
        if coalesced
            .back()
            .is_some_and(|last| same_failure(last, &message))
        {
            continue;
        }
        coalesced.push_back(message);
    }
    coalesced
}

fn same_failure(a: &Message, b: &Message) -> bool {
    match (a, b) {
        (Message::App(AppMsg::StoreFailed(x)), Message::App(AppMsg::StoreFailed(y))) => x == y,
        (
            Message::App(AppMsg::RequestSaveFailed {
                tab_id: tab_a,
                error: error_a,
            }),
            Message::App(AppMsg::RequestSaveFailed {
                tab_id: tab_b,
                error: error_b,
            }),
        ) => tab_a == tab_b && error_a == error_b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(error: &str) -> Message {
        Message::App(AppMsg::StoreFailed(error.to_owned()))
    }

    #[test]
    fn consecutive_duplicate_failures_coalesce() {
        let pending: VecDeque<Message> = [
            failed("disk full"),
            failed("disk full"),
            failed("disk full"),
            failed("permission denied"),
            failed("disk full"),
        ]
        .into_iter()
        .collect();
        let coalesced: Vec<String> = coalesce_failures(pending)
            .into_iter()
            .map(|message| match message {
                Message::App(AppMsg::StoreFailed(error)) => error,
                other => panic!("unexpected message {other:?}"),
            })
            .collect();
        assert_eq!(
            coalesced,
            ["disk full", "permission denied", "disk full"],
            "only consecutive repeats collapse; order is kept"
        );
    }
}
