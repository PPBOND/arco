use crate::Conversation;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const MAX_UPDATES: usize = 64;
const UPDATE_TIME: Duration = Duration::from_millis(4);
const UPDATE_PAUSE: Duration = Duration::from_millis(8);

fn history_phase(update: &crate::backend::Update) -> Option<(&'static str, usize, Instant)> {
    static TRACE: OnceLock<bool> = OnceLock::new();
    if !*TRACE.get_or_init(|| std::env::var_os("CPUI_TRACE").is_some()) {
        return None;
    }
    let (kind, count) = match update {
        crate::backend::Update::Opened(_, open) => ("history-open", open.count),
        crate::backend::Update::Earlier(_, page) => ("history-page", page.items.len()),
        _ => return None,
    };
    eprintln!("arco-ui: phase={kind} begin items={count}");
    Some((kind, count, Instant::now()))
}

impl Conversation {
    pub(crate) fn pump_backend(&mut self) {
        self.pump_backend_with_clock(Instant::now);
    }
    fn pump_backend_with_clock(&mut self, mut now: impl FnMut() -> Instant) {
        let Some(backend) = &mut self.backend else {
            return;
        };
        // Posting publishes the entry before arming the wake. When idle,
        // a producer racing this load will still wake the event loop.
        if backend.updates_drained() || !backend.begin_drain(now()) {
            return;
        }
        let started = Instant::now();
        for _ in 0..MAX_UPDATES {
            let Some(update) = self
                .backend
                .as_ref()
                .and_then(|backend| backend.next_update())
            else {
                return;
            };
            let trace = history_phase(&update);
            self.update_model(update);
            if let Some((phase, count, started)) = trace {
                eprintln!(
                    "arco-ui: phase={phase} end items={count} elapsed_ms={:.3}",
                    started.elapsed().as_secs_f64() * 1000.
                );
            }
            if started.elapsed() >= UPDATE_TIME {
                break;
            }
        }
        if let Some(backend) = &mut self.backend {
            // Immediate posted wakes can outrank Windows input and paint while output continues.
            backend.defer_updates(now() + UPDATE_PAUSE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{Backend, Update};

    #[test]
    fn a_backend_burst_yields_and_preserves_all_later_updates() {
        let mut app = Conversation::default();
        app.backend = Some(Backend::with_updates(
            (0..2000)
                .map(|n| Update::Failed(n.to_string()))
                .chain(std::iter::once(Update::Failed("finished".into()))),
        ));
        let mut now = Instant::now();
        app.pump_backend_with_clock(|| now);
        assert_ne!(app.status, "finished");
        let yielded = app.status.clone();
        app.pump_backend_with_clock(|| now);
        assert_eq!(
            app.status, yielded,
            "another update/frame must honor the pause"
        );
        app.pump_backend_with_clock(|| now + UPDATE_PAUSE / 2);
        assert_eq!(app.status, yielded);
        for _ in 0..2001 {
            now += UPDATE_PAUSE;
            app.pump_backend_with_clock(|| now);
            if app.status == "finished" {
                break;
            }
        }
        assert_eq!(app.status, "finished");
    }
}
