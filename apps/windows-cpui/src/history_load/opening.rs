//! Transfer an open reply to the history pool before waking the UI. Only
//! the UI owns timeline state and decides whether a generation is current.
use super::*;

pub(super) struct PageWork {
    pub(super) cancelled: Arc<AtomicBool>,
    pub(super) result: oneshot::Receiver<PreparedPage>,
    pub(super) waiting: Option<Job>,
    pub(super) empty: bool,
}

impl PageWork {
    pub(super) fn new(items: Vec<Item>) -> Self {
        let cancelled = Arc::new(AtomicBool::new(false));
        let (result, receiver) = oneshot::channel();
        let empty = items.is_empty();
        let waiting = (!empty).then(|| Job {
            items,
            cancelled: cancelled.clone(),
            result,
            waker: None,
        });
        Self {
            cancelled,
            result: receiver,
            waiting,
            empty,
        }
    }
}

pub(crate) struct Opening {
    pub(crate) snapshot: ThreadOpenResult,
    pub(crate) count: usize,
    pub(super) before: Option<u64>,
    /// Page items and any older pending requests, in ordinal order.
    items: Vec<(u64, String)>,
    work: Pending,
}

struct Pending(Option<PageWork>);

impl Opening {
    pub(crate) fn new(mut snapshot: ThreadOpenResult, waker: Option<&Waker>) -> Self {
        let count = snapshot.items.len();
        let before = snapshot.items.iter().map(|item| item.ordinal).min();
        // Pending requests must not move the history page's backwards cursor.
        snapshot.merge_pending_requests();
        let items = std::mem::take(&mut snapshot.items);
        let known = items
            .iter()
            .map(|item| (item.ordinal, item.id.clone()))
            .collect();
        let mut work = PageWork::new(items);
        if let Some(waker) = waker
            && !work.empty
            && pool().workers != 0
            && let Some(mut job) = work.waiting.take()
        {
            job.waker = Some(waker.clone());
            // Saturation leaves the job with the UI's existing bounded retry path.
            work.waiting = pool().submit(job).err();
        }
        Self {
            snapshot,
            count,
            before,
            items: known,
            work: Pending(Some(work)),
        }
    }

    /// Whether the page goes on from what is loaded. Then only what is new or changed is drawn.
    pub(super) fn joins(&self, timeline: &crate::timeline::Timeline) -> bool {
        self.before.is_some_and(|first| {
            timeline.joins(first, self.snapshot.has_more, &self.items, |(at, id)| {
                (*at, id.as_str())
            })
        })
    }

    pub(super) fn into_parts(mut self) -> (ThreadOpenResult, PageWork) {
        let work = self.work.0.take().unwrap();
        (self.snapshot, work)
    }

    #[cfg(test)]
    pub(crate) async fn into_snapshot(self) -> ThreadOpenResult {
        let (mut snapshot, work) = self.into_parts();
        if let Some(job) = work.waiting {
            snapshot.items = job.items;
        } else if !work.empty {
            snapshot.items = work
                .result
                .await
                .unwrap()
                .unwrap()
                .into_iter()
                .flatten()
                .map(|p| p.item)
                .collect();
        }
        snapshot
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        // A superseded reply can be discarded without ever creating a UI batch.
        if let Some(work) = &self.0 {
            work.cancelled.store(true, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discarded_open_cancels_early_work_and_install_transfers_ownership() {
        let mut app = crate::render_tests::conversation_fixture();
        let page = || ThreadOpenResult {
            thread: app.product.thread.clone().unwrap(),
            items: vec![Item {
                id: "body".into(),
                ordinal: 23,
                ts: None,
                turn_id: None,
                kind: arco_proto::ItemKind::AgentMessage {
                    text: "Early reply".into(),
                    streaming: false,
                },
            }],
            has_more: true,
            seq: 7,
            options: vec![],
            commands: vec![],
            queue: vec![],
            pending_requests: vec![],
            usage: Default::default(),
        };
        let waker = Waker::new(|| {});
        let old = Opening::new(page(), Some(&waker));
        let dropped = old.work.0.as_ref().unwrap().cancelled.clone();
        drop(old);
        assert!(dropped.load(Ordering::Acquire));
        let incoming = Opening::new(page(), Some(&waker));
        let live = incoming.work.0.as_ref().unwrap().cancelled.clone();
        app.install_open(app.generation, incoming);
        assert!(!live.load(Ordering::Acquire));
        app.finish_history_for_test();
        assert_eq!(app.history_before, Some(23));
        assert_eq!(app.timeline.item_count(), 1);
        assert!(app.snapshot_ready && app.has_more);
        assert!(live.load(Ordering::Acquire));
    }
}
