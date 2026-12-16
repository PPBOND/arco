use base64::{Engine, engine::general_purpose::STANDARD};
use cpui::{AnimatedGif, Bitmap, Waker};
use std::sync::{
    Arc, OnceLock, Weak,
    atomic::{AtomicU64, AtomicUsize, Ordering},
    mpsc::{self, Receiver, SyncSender, TrySendError},
};

const QUEUED: usize = 4;

/// Keep small first frames only for the displayed draft. A text edit never
/// hashes, decodes or copies the original image. Queue one thumbnail at a time.
#[derive(Default)]
pub(crate) struct Thumbnails {
    owner: String,
    ready: Vec<Option<Bitmap>>,
    pending: Option<Pending>,
}

impl Thumbnails {
    pub(crate) fn invalidate(&mut self, key: &str) {
        if self.owner == key {
            self.ready.clear();
            self.pending = None;
        }
    }

    pub(crate) fn get(
        &mut self,
        ui: &mut cpui::Ui<'_>,
        owner: &str,
        index: usize,
        mime: &str,
        data: &str,
    ) -> Option<Bitmap> {
        if self.owner != owner {
            *self = Self {
                owner: owner.to_owned(),
                ..Self::default()
            };
        }
        if index == self.ready.len() && index < 32 {
            if let Some(job) = &self.pending {
                if let Poll::Ready(result) = job.take() {
                    self.pending = None;
                    self.ready.push(match result {
                        Some(Decoded::Still(bitmap)) => Some(bitmap),
                        _ => None,
                    });
                }
            } else if data.len() > 32 * 1024 * 1024 || data.is_empty() {
                self.ready.push(None);
            } else {
                let work = Work::Thumbnail {
                    mime: mime.to_owned(),
                    data: data.to_owned(),
                };
                match submit(work, ui.waker()) {
                    Ok(pending) => self.pending = Some(pending),
                    Err(Rejected::Busy(_)) => {
                        ui.request_repaint_after(std::time::Duration::from_millis(60))
                    }
                    Err(Rejected::Stopped) => self.ready.push(None),
                }
            }
        }
        self.ready.get(index).cloned().flatten()
    }
}

pub(super) enum Work {
    Decode { mime: String, data: String },
    Thumbnail { mime: String, data: String },
    Advance(Box<AnimatedGif>),
}

impl Work {
    fn memory_usage(&self) -> usize {
        match self {
            Self::Decode { data, .. } | Self::Thumbnail { data, .. } => data.capacity(),
            Self::Advance(gif) => gif.memory_usage(),
        }
    }
}

pub(super) enum Decoded {
    Still(Bitmap),
    Playing(Box<AnimatedGif>),
}

impl Decoded {
    fn memory_usage(&self) -> usize {
        match self {
            Self::Still(bitmap) => {
                let (w, h) = bitmap.size();
                w as usize * h as usize * 4
            }
            Self::Playing(gif) => gif.memory_usage(),
        }
    }
}

pub(super) enum Rejected {
    Busy(Work),
    Stopped,
}

pub(super) enum Poll {
    Waiting,
    Ready(Option<Decoded>),
}

struct Life {
    bytes: AtomicUsize,
}

pub(crate) struct Pending {
    generation: u64,
    life: Arc<Life>,
    receiver: Receiver<(u64, Option<Decoded>)>,
}

impl Pending {
    pub(super) fn memory_usage(&self) -> usize {
        self.life.bytes.load(Ordering::Acquire)
    }

    pub(super) fn take(&self) -> Poll {
        match self.receiver.try_recv() {
            Ok((generation, image)) if generation == self.generation => Poll::Ready(image),
            Ok(_) | Err(mpsc::TryRecvError::Empty) => Poll::Waiting,
            Err(mpsc::TryRecvError::Disconnected) => Poll::Ready(None),
        }
    }
}

struct Job {
    generation: u64,
    work: Work,
    life: Weak<Life>,
    sender: SyncSender<(u64, Option<Decoded>)>,
    waker: Waker,
}

struct Pool {
    sender: SyncSender<Job>,
}

impl Pool {
    fn start(
        capacity: usize,
        mut decode: impl FnMut(Work) -> Option<Decoded> + Send + 'static,
    ) -> std::io::Result<Self> {
        let (sender, receiver) = mpsc::sync_channel::<Job>(capacity);
        let worker = std::thread::Builder::new()
            .name("arco-image-decode".into())
            .spawn(move || {
                while let Ok(job) = receiver.recv() {
                    if job.life.strong_count() == 0 {
                        job.waker.wake();
                        continue;
                    }
                    let image =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decode(job.work)))
                            .ok()
                            .flatten();
                    if let Some(life) = job.life.upgrade() {
                        life.bytes.store(
                            image.as_ref().map_or(0, Decoded::memory_usage),
                            Ordering::Release,
                        );
                        let _ = job.sender.try_send((job.generation, image));
                    }
                    job.waker.wake();
                }
            })?;
        drop(worker);
        Ok(Self { sender })
    }

    fn submit(&self, work: Work, waker: Waker) -> Result<Pending, Rejected> {
        static GENERATION: AtomicU64 = AtomicU64::new(0);
        let generation = GENERATION.fetch_add(1, Ordering::Relaxed);
        let life = Arc::new(Life {
            bytes: AtomicUsize::new(work.memory_usage()),
        });
        let (sender, receiver) = mpsc::sync_channel(1);
        let job = Job {
            generation,
            work,
            life: Arc::downgrade(&life),
            sender,
            waker,
        };
        match self.sender.try_send(job) {
            Ok(()) => Ok(Pending {
                generation,
                life,
                receiver,
            }),
            Err(TrySendError::Full(job)) => Err(Rejected::Busy(job.work)),
            Err(TrySendError::Disconnected(_)) => Err(Rejected::Stopped),
        }
    }
}

pub(super) fn submit(work: Work, waker: Waker) -> Result<Pending, Rejected> {
    static POOL: OnceLock<Option<Pool>> = OnceLock::new();
    match POOL.get_or_init(|| Pool::start(QUEUED, decode).ok()) {
        Some(pool) => pool.submit(work, waker),
        None => Err(Rejected::Stopped),
    }
}

fn decode(work: Work) -> Option<Decoded> {
    match work {
        Work::Thumbnail { mime, data } => {
            let bitmap = match decode(Work::Decode { mime, data })? {
                Decoded::Still(bitmap) => bitmap,
                Decoded::Playing(gif) => gif.bitmap().clone(),
            };
            Some(Decoded::Still(bitmap.thumbnail(144)))
        }
        Work::Decode { mime, data } => {
            let bytes = STANDARD.decode(data).ok()?;
            match mime.as_str() {
                "image/png" => Bitmap::from_png(&bytes).ok().map(Decoded::Still),
                "image/jpeg" => Bitmap::from_jpeg(&bytes).ok().map(Decoded::Still),
                "image/webp" => Bitmap::from_webp(&bytes).ok().map(Decoded::Still),
                "image/gif" => AnimatedGif::decode(Arc::from(bytes))
                    .ok()
                    .map(Box::new)
                    .map(Decoded::Playing),
                _ => None,
            }
        }
        Work::Advance(mut gif) => {
            gif.advance().ok()?;
            Some(Decoded::Playing(gif))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn accepted(result: Result<Pending, Rejected>) -> Pending {
        match result {
            Ok(pending) => pending,
            Err(_) => panic!("Expected available image worker capacity"),
        }
    }

    fn ready(pending: &Pending) -> Option<Decoded> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match pending.take() {
                Poll::Ready(image) => return image,
                Poll::Waiting => {
                    assert!(Instant::now() < deadline, "Image worker did not complete");
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }

    fn work(label: &str) -> Work {
        Work::Decode {
            mime: "fixture".into(),
            data: label.into(),
        }
    }

    #[test]
    fn a_bounded_single_worker_skips_cancelled_generations_and_keeps_the_latest_result() {
        let ui_thread = std::thread::current().id();
        let (started, starts) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let pool = Pool::start(2, move |work| {
            let Work::Decode { data, .. } = work else {
                panic!("Unexpected fixture work")
            };
            started
                .send((data.clone(), std::thread::current().id()))
                .ok()?;
            gate.recv().ok()?;
            Some(Decoded::Still(
                Bitmap::from_rgba(
                    1,
                    1,
                    vec![if data == "latest" { 255 } else { 0 }, 0, 0, 255],
                )
                .unwrap(),
            ))
        })
        .unwrap();
        let waker = Waker::new(|| {});
        let first = accepted(pool.submit(work("first"), waker.clone()));
        let (label, worker) = starts.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(label, "first");
        assert_ne!(worker, ui_thread);
        assert!(matches!(first.take(), Poll::Waiting));
        let obsolete = accepted(pool.submit(work("obsolete"), waker.clone()));
        let latest = accepted(pool.submit(work("latest"), waker.clone()));
        assert_ne!(first.generation, latest.generation);
        assert!(matches!(
            pool.submit(work("overflow"), waker),
            Err(Rejected::Busy(_))
        ));
        drop(obsolete);
        drop(first);
        release.send(()).unwrap();
        let (label, next_worker) = starts.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            label, "latest",
            "The cancelled queued image must not decode"
        );
        assert_eq!(worker, next_worker);
        release.send(()).unwrap();
        let Some(Decoded::Still(bitmap)) = ready(&latest) else {
            panic!("Expected the surviving generation's bitmap")
        };
        assert_eq!(
            bitmap,
            Bitmap::from_rgba(1, 1, vec![255, 0, 0, 255]).unwrap()
        );
        assert_eq!(latest.memory_usage(), 4);
    }

    #[test]
    fn dropping_a_pending_image_does_not_join_its_blocked_decoder() {
        let (started, start) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let (finish, done) = mpsc::channel();
        let guard = std::thread::spawn(move || {
            let _ = done.recv_timeout(Duration::from_secs(2));
            let _ = release.send(());
        });
        let pool = Pool::start(1, move |_| {
            let _ = started.send(());
            let _ = gate.recv();
            None
        })
        .unwrap();
        let pending = accepted(pool.submit(work("blocked"), Waker::new(|| {})));
        start.recv_timeout(Duration::from_secs(5)).unwrap();
        let before = Instant::now();
        drop(pending);
        drop(pool);
        assert!(before.elapsed() < Duration::from_millis(250));
        let _ = finish.send(());
        guard.join().unwrap();
    }

    #[test]
    fn background_png_decode_preserves_full_resolution_and_invalid_data_finishes() {
        let pool = Pool::start(2, decode).unwrap();
        let png = include_bytes!("../../desktop/src-tauri/icons/128x128.png");
        let pending = accepted(pool.submit(
            Work::Decode {
                mime: "image/png".into(),
                data: STANDARD.encode(png),
            },
            Waker::new(|| {}),
        ));
        let Some(Decoded::Still(bitmap)) = ready(&pending) else {
            panic!("Expected a decoded original PNG")
        };
        assert_eq!(bitmap.size(), (128, 128));
        assert_eq!(bitmap, Bitmap::from_png(png).unwrap());
        assert_eq!(pending.memory_usage(), 128 * 128 * 4);
        let invalid = accepted(pool.submit(
            Work::Decode {
                mime: "image/png".into(),
                data: "invalid base64".into(),
            },
            Waker::new(|| {}),
        ));
        assert!(ready(&invalid).is_none());
        assert_eq!(invalid.memory_usage(), 0);
    }

    #[test]
    fn background_gif_frames_keep_pixels_delay_and_end_of_playback() {
        let mut bytes = Vec::new();
        {
            let mut encoder = gif::Encoder::new(&mut bytes, 1, 1, &[255, 0, 0, 0, 0, 255]).unwrap();
            for index in [0, 1] {
                encoder
                    .write_frame(&gif::Frame {
                        width: 1,
                        height: 1,
                        delay: 2,
                        buffer: std::borrow::Cow::Owned(vec![index]),
                        ..Default::default()
                    })
                    .unwrap();
            }
        }
        let pool = Pool::start(2, decode).unwrap();
        let pending = accepted(pool.submit(
            Work::Decode {
                mime: "image/gif".into(),
                data: STANDARD.encode(bytes),
            },
            Waker::new(|| {}),
        ));
        let Some(Decoded::Playing(gif)) = ready(&pending) else {
            panic!("Expected GIF")
        };
        assert_eq!(gif.delay(), Some(Duration::from_millis(20)));
        assert_eq!(
            *gif.bitmap(),
            Bitmap::from_rgba(1, 1, vec![255, 0, 0, 255]).unwrap()
        );
        let pending = accepted(pool.submit(Work::Advance(gif), Waker::new(|| {})));
        let Some(Decoded::Playing(gif)) = ready(&pending) else {
            panic!("Expected next GIF frame")
        };
        assert_eq!(gif.delay(), Some(Duration::from_millis(20)));
        assert_eq!(
            *gif.bitmap(),
            Bitmap::from_rgba(1, 1, vec![0, 0, 255, 255]).unwrap()
        );
        let pending = accepted(pool.submit(Work::Advance(gif), Waker::new(|| {})));
        let Some(Decoded::Playing(gif)) = ready(&pending) else {
            panic!("Expected finite GIF end")
        };
        assert!(gif.delay().is_none());
        assert_eq!(
            *gif.bitmap(),
            Bitmap::from_rgba(1, 1, vec![0, 0, 255, 255]).unwrap()
        );
    }

    #[test]
    fn ready_gif_advance_counts_the_retained_frame_until_the_result_is_taken() {
        let mut bytes = Vec::new();
        {
            let mut encoder = gif::Encoder::new(&mut bytes, 4, 3, &[255, 0, 0, 0, 0, 255]).unwrap();
            for index in [0, 1] {
                encoder
                    .write_frame(&gif::Frame {
                        width: 4,
                        height: 3,
                        delay: 2,
                        buffer: std::borrow::Cow::Owned(vec![index; 12]),
                        ..Default::default()
                    })
                    .unwrap();
            }
        }
        let gif = Box::new(AnimatedGif::decode(Arc::from(bytes)).unwrap());
        let previous = gif.bitmap().clone();
        let red = Bitmap::from_rgba(4, 3, [255, 0, 0, 255].repeat(12)).unwrap();
        let blue = Bitmap::from_rgba(4, 3, [0, 0, 255, 255].repeat(12)).unwrap();
        assert_eq!(previous, red);

        let pool = Pool::start(2, decode).unwrap();
        let (completed, completion) = mpsc::channel();
        let pending = accepted(pool.submit(
            Work::Advance(gif),
            Waker::new(move || {
                let _ = completed.send(());
            }),
        ));
        completion.recv_timeout(Duration::from_secs(5)).unwrap();
        let ready_bytes = pending.memory_usage();
        let mut picture = super::super::Picture::Loading(pending, Some(previous.clone()));
        assert_eq!(picture.memory_usage(), ready_bytes + 4 * 3 * 4);

        let (bitmap, delay) = picture.frame(Instant::now(), Waker::new(|| {})).unwrap();
        assert_eq!(bitmap, blue);
        assert_eq!(previous, red);
        assert_eq!(delay, Some(Duration::from_millis(20)));
        assert_eq!(picture.memory_usage(), ready_bytes);
    }
}
