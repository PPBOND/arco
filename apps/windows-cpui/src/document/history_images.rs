use super::*;
use std::{rc::Weak, sync::Arc};

#[derive(Clone)]
pub(super) enum Source {
    User {
        item: Arc<arco_proto::Item>,
        index: usize,
    },
    Generated(Arc<(String, String)>),
}

impl Source {
    pub(super) fn payload(&self) -> Option<(&str, &str)> {
        match self {
            Self::Generated(pair) => Some((&pair.0, &pair.1)),
            Self::User { item, index } => {
                let ItemKind::UserMessage { content, .. } = &item.kind else {
                    return None;
                };
                preparation::payload(content.get(*index)?)
            }
        }
    }
}

type Slot = RefCell<Option<Picture>>;

pub struct HistoryImage {
    source: Source,
    decoded: Rc<Slot>,
    size: Option<(u32, u32)>,
    stored: std::cell::OnceCell<Option<(u32, u32)>>,
}

/// The width and height of an embedded picture, from no more of its data than that takes.
fn stored_size(mime: &str, base64: &str) -> Option<(u32, u32)> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    // Most name their size at once. A photo can carry a small copy of itself in front.
    [4 * 1024, 256 * 1024].into_iter().find_map(|head| {
        let head = &base64.as_bytes()[..base64.len().min(head)];
        let data = STANDARD.decode(head).ok()?;
        arco_core::workspace::embedded_size(mime, &data)
    })
}

impl HistoryImage {
    pub(super) fn is_still(&self) -> bool {
        self.decoded
            .borrow()
            .as_ref()
            .is_some_and(Picture::is_still)
    }

    pub(super) fn new(item: Arc<arco_proto::Item>, index: usize) -> Self {
        Self {
            source: Source::User { item, index },
            decoded: Rc::default(),
            size: None,
            stored: Default::default(),
        }
    }

    pub(crate) fn generated(mime: String, data: String) -> Rc<RefCell<Picture>> {
        Rc::new(RefCell::new(Picture::History(Self {
            source: Source::Generated(Arc::new((mime, data))),
            decoded: Rc::default(),
            size: None,
            stored: Default::default(),
        })))
    }

    /// Where to read an attachment whose data the page left out: its item and place in it.
    pub(super) fn left_out(&self) -> Option<(u64, u32)> {
        let Source::User { item, index } = &self.source else {
            return None;
        };
        let (_, data) = self.source.payload()?;
        data.is_empty().then_some((item.ordinal, *index as u32))
    }

    pub(super) fn memory_usage(&self) -> usize {
        let source = match &self.source {
            Source::Generated(pair) => pair.0.capacity() + pair.1.capacity(),
            Source::User { .. } => 0, // counted by the action index
        };
        source
            + self
                .decoded
                .borrow()
                .as_ref()
                .map_or(0, Picture::memory_usage)
    }

    pub(super) fn pending(&self) -> bool {
        matches!(self.decoded.borrow().as_ref(), Some(Picture::Loading(..)))
    }

    pub(super) fn loading(&self) -> bool {
        self.decoded.borrow().as_ref().is_none_or(Picture::loading)
    }

    pub(super) fn retry(&self) -> Option<Duration> {
        self.decoded
            .borrow()
            .is_none()
            .then_some(Duration::from_millis(50))
    }

    pub(crate) fn size(&self) -> Option<(u32, u32)> {
        self.size
    }

    pub(super) fn stored_size(&self) -> Option<(u32, u32)> {
        *self.stored.get_or_init(|| {
            let (mime, data) = self.source.payload()?;
            stored_size(mime, data)
        })
    }

    pub(super) fn frame(
        &mut self,
        now: Instant,
        waker: cpui::Waker,
    ) -> Option<(Bitmap, Option<Duration>)> {
        let mut slot = self.decoded.borrow_mut();
        if slot.is_none() {
            if self
                .source
                .payload()
                .is_none_or(|(_, data)| data.len() > 32 * 1024 * 1024)
            {
                *slot = Some(Picture::Invalid);
                return None;
            }
            match image_worker::submit(
                image_worker::Work::History(self.source.clone()),
                waker.clone(),
            ) {
                Ok(job) => *slot = Some(Picture::Loading(job, None)),
                Err(image_worker::Rejected::Busy(_)) => return None,
                Err(image_worker::Rejected::Stopped) => {
                    *slot = Some(Picture::Invalid);
                    return None;
                }
            }
        }
        let picture = slot.as_mut()?;
        let frame = picture.frame(now, waker);
        if !matches!(picture, Picture::Invalid) {
            RECENT.with_borrow_mut(|cache| cache.touch(&self.decoded));
        }
        if let Some((bitmap, _)) = &frame {
            self.size = Some(bitmap.size());
        }
        frame
    }
}

// The window thread owns the bitmaps. Weak slots let a closed timeline drop
// both its pictures and its original items immediately, even between frames.
thread_local! {
    static RECENT: RefCell<Recent> = RefCell::new(Recent::default());
}

#[derive(Default)]
struct Recent {
    slots: Vec<Weak<Slot>>,
    visible: usize,
}

impl Recent {
    fn touch(&mut self, slot: &Rc<Slot>) {
        let weak = Rc::downgrade(slot);
        if let Some(index) = self.slots.iter().position(|other| other.ptr_eq(&weak)) {
            if index < self.visible {
                return;
            }
            self.slots.remove(index);
        }
        self.slots.insert(0, weak);
        self.visible += 1;
    }

    fn finish(&mut self, mut bytes: usize, mut count: usize) {
        let mut visible = std::mem::take(&mut self.visible);
        self.slots.retain(|weak| {
            // Pin every picture painted this frame, including an open viewer.
            // A single visible bitmap can exceed the entire reuse budget.
            if visible != 0 {
                visible -= 1;
                return weak.strong_count() != 0;
            }
            let Some(slot) = weak.upgrade() else {
                return false;
            };
            let mut decoded = slot.borrow_mut();
            let Some(picture) = decoded.as_ref() else {
                return false;
            };
            let size = picture.memory_usage();
            if count == 0 || size > bytes || picture.pending_decode() {
                // Dropping Pending also cancels a queued job and discards late results.
                *decoded = None;
                return false;
            }
            bytes -= size;
            count -= 1;
            true
        });
    }
}

pub(crate) fn finish_history_frame() {
    RECENT.with_borrow_mut(|cache| cache.finish(8 * 1024 * 1024, 16));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timeline::{Timeline, prepare_history};
    use arco_proto::Item;
    use std::collections::HashSet;

    fn message(ordinal: u64, content: Vec<ContentBlock>) -> Item {
        Item {
            id: ordinal.to_string(),
            ordinal,
            ts: None,
            turn_id: None,
            kind: ItemKind::user(content),
        }
    }

    #[test]
    fn history_images_share_one_payload_per_attachment_across_actions_rows_and_jobs() {
        let mut timeline = Timeline::default();
        let mut originals = HashSet::new();
        // Model the former action-index clone alongside the unpainted rows.
        let mut copies = Vec::new();
        for ordinal in (1..=130).rev() {
            let data = format!("{ordinal:04}{}", "AAAA".repeat(4095));
            originals.insert(data.as_ptr());
            copies.push(data.clone());
            let item = message(
                ordinal,
                vec![
                    ContentBlock::Text {
                        text: "text first".into(),
                    },
                    ContentBlock::Image {
                        mime_type: "image/png".into(),
                        data: Some(data),
                        uri: None,
                    },
                ],
            );
            if ordinal == 130 {
                timeline.set_live(item);
            } else {
                let prepared = prepare_history(&item);
                timeline.set_history(item, prepared);
            }
        }
        let mut pointers = HashSet::new();
        let mut owners = Vec::new();
        for item in timeline.actions.users_after(None) {
            let ItemKind::UserMessage { content, .. } = &item.kind else {
                unreachable!()
            };
            pointers.insert(preparation::payload(&content[1]).unwrap().1.as_ptr());
        }
        assert_eq!(pointers.len(), 130);
        for row in &timeline.rows {
            let Block::Image(pic) = &row.block else {
                continue;
            };
            let picture = pic.borrow();
            let Picture::History(image) = &*picture else {
                panic!("expected a deferred image")
            };
            assert!(image.decoded.borrow().is_none());
            assert_eq!(image.memory_usage(), 0);
            let job = image.source.clone();
            let data = job.payload().unwrap().1;
            assert!(data.starts_with(&format!("{:04}", row.ordinal)));
            pointers.insert(data.as_ptr());
            let Source::User { item, .. } = job else {
                panic!("expected user attachment")
            };
            owners.push(Arc::downgrade(&item));
        }
        assert_eq!(owners.len(), 130);
        assert_eq!(pointers, originals);
        let mut baseline = originals;
        baseline.extend(copies.iter().map(|data| data.as_ptr()));
        assert_eq!(baseline.len(), 260);
        assert_eq!((baseline.len() - pointers.len()) * 16384, 2_129_920);
        drop(timeline);
        assert!(owners.iter().all(|owner| owner.upgrade().is_none()));
    }

    #[test]
    fn history_images_evict_offscreen_by_bytes_and_count_and_pin_visible() {
        let mut cache = Recent::default();
        let slots: Vec<Rc<Slot>> = (0..4)
            .map(|_| {
                Rc::new(RefCell::new(Some(Picture::Still(
                    Bitmap::from_rgba(2, 2, vec![255; 16]).unwrap(),
                ))))
            })
            .collect();
        for slot in &slots {
            cache.touch(slot);
        }
        cache.finish(0, 0);
        assert_eq!(cache.slots.len(), 4);
        cache.touch(&slots[0]);
        cache.touch(&slots[0]);
        cache.finish(32, 10);
        assert!(slots[1].borrow().is_none());
        assert_eq!(cache.slots.len(), 3);
        cache.finish(100, 1);
        assert!(slots[0].borrow().is_some());
        assert_eq!(cache.slots.len(), 1);
        cache.finish(0, 0);
        assert!(slots.iter().all(|slot| slot.borrow().is_none()));
    }

    #[test]
    fn history_images_decode_data_uri_only_on_demand_and_reload_after_eviction() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let mut bytes = Vec::new();
        {
            let mut encoder = gif::Encoder::new(&mut bytes, 1, 1, &[255, 0, 0, 0, 0, 255]).unwrap();
            encoder
                .write_frame(&gif::Frame {
                    width: 1,
                    height: 1,
                    delay: 2,
                    buffer: std::borrow::Cow::Owned(vec![0]),
                    ..Default::default()
                })
                .unwrap();
        }
        let uri = format!("data:image/gif;base64,{}", STANDARD.encode(bytes));
        let item = Arc::new(message(
            1,
            vec![ContentBlock::Image {
                mime_type: "image/gif".into(),
                data: None,
                uri: Some(uri),
            }],
        ));
        let mut image = HistoryImage::new(item, 0);
        assert!(!image.pending());
        assert_eq!(image.size(), None);
        for _ in 0..2 {
            let deadline = Instant::now() + Duration::from_secs(5);
            let frame = loop {
                if let Some(frame) = image.frame(Instant::now(), cpui::Waker::new(|| {})) {
                    break frame;
                }
                assert!(image.loading() && Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(2));
            };
            assert_eq!(frame.0.size(), (1, 1));
            finish_history_frame();
            RECENT.with_borrow_mut(|cache| cache.finish(0, 0));
            assert_eq!(image.size(), Some((1, 1)));
            assert!(image.decoded.borrow().is_none());
        }
    }
}
