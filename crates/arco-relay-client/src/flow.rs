//! How much may be on its way to the relay at once.
//!
//! The relay pings each end every 25 seconds and closes the circuit after two pongs in a row that
//! took over ten. A pong waits behind everything written before it, in the kernel, the modem and the
//! network, and on a weak uplink a single picture is a minute of that. So a ping follows each
//! fragment and tells how far the relay has read, and only what the link carries in two seconds goes
//! out ahead of the answers.
use arco_relay_wire::{FRAME, PAYLOAD};
use std::collections::VecDeque;
use tokio::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::Bytes;

/// The seconds that whatever is written next may have to wait.
const WAIT: f64 = 2.0;
const LEAST: u64 = FRAME as u64;
const START: u64 = 4 * LEAST;
/// A fast link gets this much, or half as much again as it needs to stay busy over its round trip.
/// Two seconds' worth would take too long to drain when it turns weak all of a sudden.
const AMPLE: u64 = 16 * LEAST;
/// After this long without an answer the window may be too large for the link.
const FORGET: Duration = Duration::from_secs(10);
/// A relay that says nothing for this long and owes an answer is gone. It waits for a silent end
/// almost as long.
const STALL: Duration = Duration::from_secs(40);

struct Asked {
    position: u64,
    /// What was not known to be read then, up to the position.
    ahead: u64,
    at: Instant,
}

pub(crate) struct Flow {
    written: u64,
    /// The relay has read this far.
    read: u64,
    asked: VecDeque<Asked>,
    /// Enough was written since the last ping to ask again.
    due: bool,
    answered: Instant,
    /// The quickest answer in seconds, about what the round trip takes.
    trip: f64,
    window: u64,
}

impl Flow {
    pub fn new(now: Instant) -> Self {
        Self {
            written: 0,
            read: 0,
            asked: VecDeque::new(),
            due: false,
            answered: now,
            trip: f64::MAX,
            window: START,
        }
    }

    /// Whether another fragment may go out.
    pub fn open(&mut self, now: Instant) -> bool {
        if self.asked.is_empty() && now.duration_since(self.answered) > FORGET {
            self.window = self.window.min(START);
        }
        self.written - self.read < self.window
    }

    /// A frame of `size` bytes went out. `last` ends a message of several.
    pub fn wrote(&mut self, size: usize, last: bool) {
        self.written += size as u64;
        let known = self.asked.back().map_or(self.read, |asked| asked.position);
        // A full fragment is a few bytes shorter than the first one of a message.
        self.due |= last || self.written - known >= PAYLOAD as u64;
    }

    /// The ping that asks about what went out before it.
    pub fn ask(&mut self, now: Instant) -> Option<Bytes> {
        if !std::mem::take(&mut self.due) {
            return None;
        }
        self.asked.push_back(Asked {
            position: self.written,
            ahead: self.written - self.read,
            at: now,
        });
        Some(Bytes::copy_from_slice(&self.written.to_be_bytes()))
    }

    /// The relay answered a ping. It may skip all but the last of several.
    pub fn answer(&mut self, payload: &[u8], now: Instant) {
        let Ok(position) = payload.try_into().map(u64::from_be_bytes) else {
            return;
        };
        let mut last = None;
        while let Some(asked) = self.asked.pop_front_if(|asked| asked.position <= position) {
            last = Some(asked);
        }
        let Some(asked) = last else {
            return;
        };
        let arrived = asked.position - self.read;
        self.read = asked.position;
        self.answered = now;
        let took = now.duration_since(asked.at).as_secs_f64().max(1e-6);
        self.trip = self.trip.min(took);
        let rate = asked.ahead as f64 / took;
        let busy = (1.5 * rate * self.trip).max(AMPLE as f64);
        let window = ((WAIT * rate).min(busy) as u64).max(LEAST);
        if window > self.window {
            // Only by what got there. Many networks let a little through at full speed first.
            self.window = window.min(self.window + arrived);
        } else if took > WAIT || took > 2.0 * self.trip {
            // A little on its own takes the round trip on any link and tells no more than that.
            self.window = window;
        }
    }

    /// Some of what was written may not be read yet.
    pub fn outstanding(&self) -> bool {
        self.due || !self.asked.is_empty()
    }

    /// When the relay is given up, last heard at `heard`. An answer may wait behind a large message
    /// on its way here, or until the other end has room for more.
    pub fn deadline(&self, heard: Instant) -> Option<Instant> {
        let first = self.asked.front()?;
        Some(first.at.max(heard) + STALL)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sends `size` bytes over an uplink with a deep queue that carries `rate` bytes a second, with
    /// a round trip of 100 ms. Returns how long it took and, for each second, how long a pong
    /// written then waits at most.
    fn upload(size: u64, rate: impl Fn(f64) -> f64) -> (f64, Vec<f64>) {
        const TICK: f64 = 0.01;
        let start = Instant::now();
        let at = |time: f64| start + Duration::from_secs_f64(time);
        let mut flow = Flow::new(start);
        let (mut left, mut queued, mut time) = (size, 0.0_f64, 0.0);
        let mut pings: VecDeque<(f64, Bytes)> = VecDeque::new();
        let mut answers: VecDeque<(f64, Bytes)> = VecDeque::new();
        let mut waits: Vec<f64> = Vec::new();
        while left > 0 || flow.outstanding() {
            let end = flow.deadline(flow.answered);
            assert!(end.is_none_or(|end| at(time) < end), "stalled");
            while left > 0 && flow.open(at(time)) {
                let part = left.min(LEAST);
                left -= part;
                queued += part as f64;
                flow.wrote(part as usize, left == 0);
                if let Some(ping) = flow.ask(at(time)) {
                    pings.push_back((queued, ping));
                }
            }
            let wait = queued / rate(time);
            match waits.get_mut(time as usize) {
                None => waits.push(wait),
                Some(longest) => *longest = wait.max(*longest),
            }
            let carried = (rate(time) * TICK).min(queued);
            queued -= carried;
            for (ahead, _) in &mut pings {
                *ahead -= carried;
            }
            while let Some((_, ping)) = pings.pop_front_if(|(ahead, _)| *ahead <= 1e-3) {
                answers.push_back((time + 0.1, ping));
            }
            while let Some((_, ping)) = answers.pop_front_if(|(due, _)| *due <= time) {
                flow.answer(&ping, at(time));
            }
            time += TICK;
        }
        (time, waits)
    }

    /// The relay looks at the pongs of two pings 25 s apart, wherever they fall.
    fn survives(waits: &[f64]) -> bool {
        waits
            .windows(26)
            .all(|pings| pings[0] < 10.0 || pings[25] < 10.0)
    }

    #[test]
    fn a_pong_gets_through_and_the_link_stays_busy() {
        for kib in [2.0, 4.0, 12.5, 25.0, 60.0, 200.0, 1000.0, 8000.0, 40000.0] {
            let rate = kib * 1024.0;
            let (took, waits) = upload((rate * 90.0) as u64, |_| rate);
            assert!(survives(&waits), "{kib} KiB/s: {waits:.0?}");
            // Once the window fits, it holds two seconds or the one fragment that is the least.
            let longest = waits[40..].iter().fold(0.0_f64, |a, b| a.max(*b));
            let fragment = LEAST as f64 / rate;
            assert!(
                longest < WAIT + fragment + 0.2,
                "{kib} KiB/s: {longest:.1} s"
            );
            assert!(took < 90.0 * 1.05, "{kib} KiB/s: {took:.0} s, not 90");
        }
    }

    #[test]
    fn a_link_that_turns_weak_drains_in_time() {
        let (took, waits) = upload(4 << 20, |time| if time < 1.0 { 2e6 } else { 10e3 });
        assert!(took > 60.0 && waits[1] > 20.0, "it is no test of that");
        assert!(survives(&waits), "{waits:.0?}");
    }

    /// Some networks let a little through at full speed and only then keep to their rate.
    #[test]
    fn a_quick_start_does_not_fill_the_link() {
        for burst in [0.01, 0.02, 0.03] {
            let (_, waits) = upload(650 << 10, |time| if time < burst { 2e6 } else { 6250.0 });
            assert!(survives(&waits), "{burst} s: {waits:.0?}");
        }
    }

    #[test]
    fn a_relay_that_owes_an_answer_may_be_silent_for_so_long() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut flow = Flow::new(start);
        flow.wrote(PAYLOAD, false);
        assert!(flow.ask(at(100)).is_some());
        assert_eq!(flow.deadline(at(90)), Some(at(140)), "asked after that");
        assert_eq!(flow.deadline(at(130)), Some(at(170)), "still talking");
    }

    #[test]
    fn answers_count_once_and_only_for_what_was_asked() {
        let now = Instant::now();
        let mut flow = Flow::new(now);
        flow.wrote(100, false);
        assert!(flow.ask(now).is_none(), "a small message needs no answer");
        flow.wrote(PAYLOAD, false);
        let first = flow.ask(now).unwrap();
        flow.wrote(10, true);
        let second = flow.ask(now).unwrap();
        assert!(flow.outstanding());
        // The relay answers the last ping it read. What it says about the one before is old then.
        flow.answer(&second, now);
        assert!(!flow.outstanding() && flow.deadline(now).is_none());
        flow.answer(&first, now);
        flow.answer(&u64::MAX.to_be_bytes(), now);
        flow.answer(b"other", now);
        assert_eq!(flow.read, flow.written);
    }
}
