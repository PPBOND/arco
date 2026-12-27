use base64::Engine;
use std::collections::VecDeque;

const RATE: usize = 16_000;
const LIMIT: usize = RATE * 25;
const MIN_SAMPLES: usize = RATE / 4;

struct Chunk {
    samples: Vec<i16>,
    rms: f32,
    speech: bool,
    quiet_for: usize,
}

pub(crate) struct Segmenter {
    pending: VecDeque<Chunk>,
    count: usize,
    silent_run: usize,
    quiet_for: usize,
    silence: usize,
    speaking: bool,
    heard: bool,
    ever: bool,
    noise: f32,
    // Before speech, the fallback consists of these older buffers and the pending preroll.
    fallback: VecDeque<Vec<i16>>,
    fallback_count: usize,
    pub level: f32,
}
impl Default for Segmenter {
    fn default() -> Self {
        Self {
            pending: VecDeque::new(),
            count: 0,
            silent_run: 0,
            quiet_for: 0,
            silence: 0,
            speaking: false,
            heard: false,
            ever: false,
            noise: 0.008,
            fallback: VecDeque::new(),
            fallback_count: 0,
            level: 0.,
        }
    }
}
impl Segmenter {
    pub fn push(&mut self, samples: Vec<i16>) -> Option<Vec<Vec<i16>>> {
        if samples.is_empty() {
            return None;
        }
        let (rms, speech) = self.measure_speech(&samples);
        if speech {
            self.heard = true;
            self.ever = true;
            self.fallback.clear();
            self.fallback_count = 0;
        } else if !self.ever {
            self.fallback_count += samples.len();
        }
        self.quiet_for = if speech {
            0
        } else {
            self.quiet_for.saturating_add(1)
        };
        self.silent_run = if speech { 0 } else { self.silent_run + 1 };
        self.count += samples.len();
        let pause = if self.heard {
            (RATE.div_ceil(samples.len())).max(5)
        } else {
            3
        };
        self.pending.push_back(Chunk {
            samples,
            rms,
            speech,
            quiet_for: self.quiet_for,
        });
        while self.silent_run > pause {
            // Only the bounded pause tail moves; the growing spoken prefix is never shifted.
            let at = self.pending.len() - self.silent_run + pause - 3;
            let dropped = self.pending.remove(at).unwrap().samples;
            self.count -= dropped.len();
            self.silent_run -= 1;
            if !self.ever {
                self.fallback.push_back(dropped);
                while self.fallback_count > LIMIT && !self.fallback.is_empty() {
                    self.fallback_count -= self.fallback.pop_front().unwrap().len();
                }
            }
        }
        if self.count < LIMIT {
            return None;
        }
        let cut = self.cut();
        let mut has_speech = false;
        let chunks = self
            .pending
            .drain(..cut)
            .map(|c| {
                self.count -= c.samples.len();
                has_speech |= c.speech;
                c.samples
            })
            .collect();
        self.heard = self.pending.iter().any(|c| c.speech);
        self.silent_run = self.pending.iter().rev().take_while(|c| !c.speech).count();
        has_speech.then_some(chunks)
    }

    fn measure_speech(&mut self, samples: &[i16]) -> (f32, bool) {
        let rms = (samples
            .iter()
            .map(|s| (*s as f64 / 32768.).powi(2))
            .sum::<f64>()
            / samples.len() as f64)
            .sqrt() as f32;
        self.level = (rms * 4.5).min(1.);
        let threshold = if self.speaking {
            (self.noise * 1.7).max(0.01)
        } else {
            (self.noise * 2.5).max(0.015)
        };
        let speech = rms > threshold;
        if speech {
            self.speaking = true;
            self.silence = 0;
        } else if self.speaking {
            self.silence += samples.len();
            if self.silence >= RATE * 650 / 1000 {
                self.speaking = false;
            }
        } else {
            self.noise = (self.noise * 0.96 + rms * 0.04).clamp(0.004, 0.035);
        }
        (rms, speech)
    }
    fn cut(&self) -> usize {
        let mut last_long = None;
        let mut spoke = false;
        let mut run = 0;
        for (i, c) in self.pending.iter().enumerate() {
            spoke |= c.speech;
            run = if c.speech { 0 } else { run + 1 };
            if spoke && run > 0 && c.quiet_for.saturating_mul(c.samples.len()) >= RATE * 1200 / 1000
            {
                last_long = Some(i - run / 2);
            }
        }
        let mut start = self.pending.len();
        let mut latest = start;
        let mut count = 0;
        while start > 1 && count < RATE * 10 {
            start -= 1;
            // A stop just after this cut must not turn the final word into a short tap.
            if count < MIN_SAMPLES {
                latest = start;
            }
            count += self.pending[start].samples.len();
        }
        if let Some(i) = last_long.filter(|i| *i > 0) {
            return i.min(latest);
        }
        let mut best = None;
        let mut best_quiet = 0;
        let mut quietest = start;
        run = 0;
        for i in start..latest {
            let c = &self.pending[i];
            if c.rms <= self.pending[quietest].rms {
                quietest = i;
            }
            run = if c.speech { 0 } else { run + 1 };
            if run > 0 && c.quiet_for >= best_quiet {
                best_quiet = c.quiet_for;
                best = Some(i - run / 2);
            }
        }
        best.unwrap_or(quietest + 1).clamp(1, latest)
    }
    pub fn finish(&mut self) -> Option<Vec<Vec<i16>>> {
        if !self.ever {
            return (self.fallback_count >= MIN_SAMPLES).then(|| {
                self.fallback
                    .drain(..)
                    .chain(self.pending.drain(..).map(|c| c.samples))
                    .collect()
            });
        }
        if !self.heard {
            return None;
        }
        let keep = self.pending.len() - self.silent_run.saturating_sub(2);
        let chunks: Vec<_> = self.pending.drain(..keep).map(|c| c.samples).collect();
        (chunks.iter().map(Vec::len).sum::<usize>() >= MIN_SAMPLES).then_some(chunks)
    }
}

pub(crate) fn wav(chunks: Vec<Vec<i16>>) -> String {
    let size = chunks.iter().map(Vec::len).sum::<usize>() * 2;
    let mut bytes = Vec::with_capacity(44 + size);
    bytes.extend(b"RIFF");
    bytes.extend((36 + size as u32).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend((RATE as u32).to_le_bytes());
    bytes.extend((RATE as u32 * 2).to_le_bytes());
    bytes.extend(2u16.to_le_bytes());
    bytes.extend(16u16.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend((size as u32).to_le_bytes());
    for sample in chunks.into_iter().flatten() {
        bytes.extend(sample.to_le_bytes());
    }
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quiet_capture_keeps_only_the_last_25_seconds_and_rejects_short_taps() {
        let mut s = Segmenter::default();
        s.push(vec![0; 1600]);
        assert!(s.finish().is_none());
        let mut s = Segmenter::default();
        for _ in 0..10000 {
            assert!(s.push(vec![0; 1600]).is_none());
        }
        assert!(s.pending.len() <= 3);
        assert_eq!(s.fallback_count, LIMIT);
        let rest = s.finish().unwrap();
        assert_eq!(rest.iter().map(Vec::len).sum::<usize>(), LIMIT);
    }

    #[test]
    fn quiet_fallback_reuses_buffers_and_keeps_preroll_in_order() {
        let mut s = Segmenter::default();
        let mut buffers = Vec::new();
        for value in 0..=250 {
            let samples = vec![value; 1600];
            buffers.push(samples.as_ptr());
            assert!(s.push(samples).is_none());
        }
        let rest = s.finish().unwrap();
        assert_eq!(rest.len(), 250);
        for (i, samples) in rest.iter().enumerate() {
            assert_eq!(samples[0], (i + 1) as i16);
            assert_eq!(samples.as_ptr(), buffers[i + 1]);
        }
    }

    #[test]
    fn stopping_just_after_a_cut_keeps_the_last_word() {
        let mut s = Segmenter::default();
        let mut recorded = Vec::new();
        for _ in 0..250 {
            if let Some(segment) = s.push(vec![12000; 1600]) {
                recorded.extend(segment.into_iter().flatten());
            }
        }
        assert!(!recorded.is_empty());
        assert!(s.push(vec![9000; 1600]).is_none());
        let tail = s.finish().unwrap();
        assert!(tail.iter().map(Vec::len).sum::<usize>() >= MIN_SAMPLES);
        recorded.extend(tail.into_iter().flatten());
        assert_eq!(recorded.len(), LIMIT + 1600);
        assert!(recorded[..LIMIT].iter().all(|&sample| sample == 12000));
        assert!(recorded[LIMIT..].iter().all(|&sample| sample == 9000));
    }
    #[test]
    fn long_speech_is_cut_without_lost_or_duplicated_samples() {
        let mut s = Segmenter::default();
        let mut count = 0;
        for _ in 0..10000 {
            if let Some(c) = s.push(vec![12000; 1600]) {
                count += c.iter().map(Vec::len).sum::<usize>();
            }
            assert!(s.count < LIMIT);
        }
        if let Some(rest) = s.finish() {
            count += rest.iter().map(Vec::len).sum::<usize>();
        }
        assert_eq!(count, 10000 * 1600);
    }
    #[test]
    fn long_pauses_keep_preroll_and_a_short_tail() {
        let mut s = Segmenter::default();
        for _ in 0..20 {
            s.push(vec![0; 1600]);
        }
        for _ in 0..20 {
            s.push(vec![12000; 1600]);
        }
        for _ in 0..1000 {
            s.push(vec![0; 1600]);
        }
        assert!(s.pending.len() <= 33);
        let rest = s.finish().unwrap();
        assert_eq!(rest.len(), 25);
    }
    #[test]
    fn wave_header_and_signed_samples_match_the_wire_contract() {
        let encoded = wav(vec![vec![i16::MIN, 0, i16::MAX]]);
        let b = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .unwrap();
        assert_eq!(&b[..4], b"RIFF");
        assert_eq!(&b[8..16], b"WAVEfmt ");
        assert_eq!(u32::from_le_bytes(b[24..28].try_into().unwrap()), 16000);
        assert_eq!(&b[44..], &[0, 128, 0, 0, 255, 127]);
        assert_eq!(u32::from_le_bytes(b[40..44].try_into().unwrap()), 6);
    }
}
