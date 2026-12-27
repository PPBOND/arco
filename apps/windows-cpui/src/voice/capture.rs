//! A recorder owns the producers. Only the UI owns the consumers.
//! Stopping must be observable even if all four pending audio slots are full.
use super::{Arc, AtomicU32, Instant, Ordering, Segmenter, wav};
use cpui::audio::Event;
use rtrb::{Consumer, Producer, RingBuffer};

const SEGMENTS: usize = 4;

enum Notice {
    Started(Instant),
    Backlog,
    Stopped(Result<(), String>),
}

pub(super) struct RecorderOutput {
    segments: Producer<String>,
    notices: Producer<Notice>,
    level: Arc<AtomicU32>,
    segmenter: Segmenter,
}

pub(super) struct Inbox {
    pub started: Option<Instant>,
    pub ended: bool,
    segments: Consumer<String>,
    notices: Consumer<Notice>,
    level: Arc<AtomicU32>,
}

pub(super) fn channel() -> (RecorderOutput, Inbox) {
    let (sender, segments) = RingBuffer::new(SEGMENTS);
    // CPUI sends at most one start and one stop, and stops pumping samples
    // after the first rejected chunk. No lifecycle notice can be displaced.
    let (events, notices) = RingBuffer::new(3);
    let level = Arc::new(AtomicU32::new(0));
    let output = RecorderOutput {
        segments: sender,
        notices: events,
        level: level.clone(),
        segmenter: Segmenter::default(),
    };
    let inbox = Inbox {
        started: None,
        ended: false,
        segments,
        notices,
        level,
    };
    (output, inbox)
}

impl RecorderOutput {
    fn notify(&mut self, notice: Notice) {
        assert!(
            self.notices.push(notice).is_ok(),
            "recorder lifecycle out of order"
        );
    }

    fn publish(&mut self, chunks: Vec<Vec<i16>>) -> bool {
        if self.segments.is_abandoned() {
            return false;
        }
        // Avoid encoding a WAV we cannot enqueue. The consumer can only
        // increase available space between the capacity check and the push.
        if self.segments.slots() == 0 {
            self.notify(Notice::Backlog);
            return false;
        }
        self.segments.push(wav(chunks)).is_ok()
    }

    pub fn record(&mut self, event: Event) -> bool {
        match event {
            Event::Started => self.notify(Notice::Started(Instant::now())),
            Event::Samples(samples) => {
                let ready = self.segmenter.push(samples);
                self.level
                    .store(self.segmenter.level.to_bits(), Ordering::Relaxed);
                if let Some(chunks) = ready {
                    return self.publish(chunks);
                }
            }
            Event::Stopped { cancelled, result } => {
                if !cancelled && let Some(chunks) = self.segmenter.finish() {
                    self.publish(chunks);
                }
                self.notify(Notice::Stopped(result));
            }
        }
        true
    }
}

impl Inbox {
    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }
    pub fn next_segment(&mut self) -> Option<String> {
        self.segments.pop().ok()
    }

    pub fn poll(&mut self) -> Option<String> {
        let mut error = None;
        while let Ok(notice) = self.notices.pop() {
            match notice {
                Notice::Started(at) => self.started = Some(at),
                Notice::Backlog => {
                    error = Some("语音识别跟不上录音，已停止录音；已排队的片段将继续处理".into())
                }
                Notice::Stopped(result) => {
                    self.ended = true;
                    if let Err(reason) = result {
                        error = Some(reason);
                    }
                }
            }
        }
        error
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saturation_keeps_existing_audio_and_still_delivers_stop() {
        let (mut worker, mut ui) = channel();
        worker.record(Event::Started);
        for sample in 1..=4 {
            assert!(worker.publish(vec![vec![sample]]));
        }
        assert!(!worker.publish(vec![vec![5]]));
        worker.record(Event::Stopped {
            cancelled: true,
            result: Ok(()),
        });
        assert!(ui.poll().is_some());
        assert!(ui.ended && ui.started.is_some());
        assert!(ui.poll().is_none());
        for sample in 1..=4 {
            assert_eq!(ui.next_segment(), Some(wav(vec![vec![sample]])));
        }
        assert!(ui.next_segment().is_none());
    }

    #[test]
    fn failed_start_and_abandoned_consumer_do_not_block() {
        let (mut worker, mut ui) = channel();
        worker.record(Event::Stopped {
            cancelled: false,
            result: Err("missing device".into()),
        });
        assert_eq!(ui.poll().as_deref(), Some("missing device"));
        assert!(ui.ended && ui.started.is_none());
        drop(ui);
        assert!(!worker.publish(vec![vec![1]]));
    }
}
