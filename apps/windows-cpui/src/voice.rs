use crate::{
    Conversation,
    application::Pending,
    assets,
    voice_audio::{Segmenter, wav},
};
use cpui::{Key, KeyCode, Shortcut, Ui};
use serde_json::{Value, json};
use std::{
    ops::Range,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    generation: u64,
    thread: String,
    agent: String,
    cwd: String,
}
#[derive(Default)]
struct CaptureState {
    started: Option<Instant>,
    ended: bool,
    error: Option<String>,
}
enum Stage {
    Transcribe,
    Cleanup(String),
}
trait Capture {
    fn cancel(&self);
    fn stop(&self);
    fn is_finished(&self) -> bool;
}
impl Capture for cpui::audio::Recorder {
    fn cancel(&self) {
        cpui::audio::Recorder::cancel(self);
    }
    fn stop(&self) {
        cpui::audio::Recorder::stop(self);
    }
    fn is_finished(&self) -> bool {
        cpui::audio::Recorder::is_finished(self)
    }
}
struct Session {
    epoch: u64,
    operation: u64,
    target: Target,
    recorder: Option<Box<dyn Capture>>,
    state: Arc<Mutex<CaptureState>>,
    level: Arc<AtomicU32>,
    segments: Receiver<String>,
    stopping: bool,
    stage: Option<Stage>,
    insert: Option<String>,
    inserted: bool,
    had_error: bool,
    caret: Option<Range<usize>>,
}
#[derive(Default)]
pub(crate) struct Voice {
    epoch: u64,
    session: Option<Session>,
    retired: Vec<Box<dyn Capture>>,
    hold: Option<(Instant, bool)>,
    pointer_held: bool,
    pub progress: Value,
    pub refresh_again: bool,
}

fn insertion(draft: &str, range: Range<usize>, text: &str) -> (Range<usize>, String) {
    let floor = |mut at: usize| {
        at = at.min(draft.len());
        while !draft.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    let start = floor(range.start);
    let end = floor(range.end).max(start);
    let before = draft[..start].chars().next_back();
    let after = draft[end..].chars().next();
    let mut text = text.trim().to_owned();
    if before.is_some_and(|c| c.is_ascii_alphanumeric() || ".,!?;:".contains(c))
        && text
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
    {
        text.insert(0, ' ');
    }
    if text
        .chars()
        .next_back()
        .is_some_and(|c| c.is_ascii_alphanumeric())
        && after.is_some_and(|c| c.is_ascii_alphanumeric())
    {
        text.push(' ');
    }
    (start..end, text)
}

impl Voice {
    pub(crate) fn cancel(&mut self) {
        self.epoch += 1;
        self.hold = None;
        self.pointer_held = false;
        if let Some(mut s) = self.session.take()
            && let Some(r) = s.recorder.take()
        {
            self.retired.push(r);
        }
        for recorder in &self.retired {
            recorder.cancel();
        }
    }
    fn reap_recorders(&mut self) {
        self.retired.retain(|recorder| !recorder.is_finished());
    }
}
impl Conversation {
    fn voice_target(&self) -> Target {
        Target {
            generation: self.generation,
            thread: self.selected.clone(),
            agent: self
                .product
                .thread
                .as_ref()
                .map(|t| t.agent_id.clone())
                .unwrap_or_else(|| self.product.agent.clone()),
            cwd: self
                .product
                .thread
                .as_ref()
                .and_then(|t| t.cwd.clone())
                .unwrap_or_else(|| self.product.cwd.clone()),
        }
    }
    fn voice_valid(&self) -> bool {
        self.voice
            .session
            .as_ref()
            .is_some_and(|s| s.target == self.voice_target())
            && self.product.connected
            && self.product.settings_page.is_none()
    }
    pub(crate) fn cancel_voice(&mut self) {
        self.voice.cancel();
    }
    pub(crate) fn poll_voice_shutdown(&mut self) -> bool {
        self.voice.cancel();
        self.voice.reap_recorders();
        self.voice.retired.is_empty()
    }
    pub(crate) fn voice_model(&mut self, id: &str, install: bool) {
        self.voice.progress = json!({});
        self.rpc(
            if install {
                "voice.install"
            } else {
                "voice.uninstall"
            },
            json!({"modelId":id}),
            Pending::VoiceModel {
                id: id.into(),
                install,
            },
        );
    }
    pub(crate) fn refresh_voice(&mut self) {
        if self
            .product
            .pending
            .values()
            .any(|p| matches!(p, Pending::Data("voice", ..)))
        {
            self.voice.refresh_again = true;
            return;
        }
        self.voice.refresh_again = false;
        if self.product.connected
            && !self
                .product
                .pending
                .values()
                .any(|p| matches!(p, Pending::Data("voice", _, _)))
        {
            self.fetch("voice.status", json!({}), "voice");
        }
    }
    fn begin_voice(&mut self, ui: &mut Ui<'_>) {
        if !self.composer_enabled() || self.product.settings_page.is_some() {
            return;
        }
        if self.voice.session.is_some() || !self.voice.retired.is_empty() {
            return;
        }
        if self.product.voice["ready"] != true {
            self.product.settings_page = Some("voice".into());
            self.refresh_voice();
            return;
        }
        if self
            .product
            .pending
            .values()
            .filter(|p| matches!(p, Pending::Voice { .. }))
            .count()
            >= 2
        {
            self.status = assets::t("voice.transcribing").into();
            return;
        }
        let target = self.voice_target();
        let state = Arc::new(Mutex::new(CaptureState::default()));
        let level = Arc::new(AtomicU32::new(0));
        let worker_state = state.clone();
        let worker_level = level.clone();
        let waker = ui.waker();
        let (sender, segments) = mpsc::sync_channel(4);
        let mut segmenter = Segmenter::default();
        let publish = move |chunks: Vec<Vec<i16>>| -> bool { sender.try_send(wav(chunks)).is_ok() };
        let recorder = cpui::audio::Recorder::start(move |event| {
            let mut keep = true;
            match event {
                cpui::audio::Event::Started => {
                    worker_state.lock().unwrap().started = Some(Instant::now())
                }
                cpui::audio::Event::Samples(samples) => {
                    if let Some(chunks) = segmenter.push(samples) {
                        keep = publish(chunks);
                    }
                    worker_level.store(segmenter.level.to_bits(), Ordering::Relaxed);
                }
                cpui::audio::Event::Stopped { cancelled, result } => {
                    if !cancelled {
                        if let Some(chunks) = segmenter.finish() {
                            keep = publish(chunks);
                        }
                    }
                    let mut state = worker_state.lock().unwrap();
                    state.ended = true;
                    if let Err(error) = result {
                        state.error = Some(error);
                    }
                }
            }
            if !keep {
                worker_state.lock().unwrap().error =
                    Some("语音识别跟不上录音，已停止录音；已排队的片段将继续处理".into());
            }
            waker.wake();
            keep
        });
        match recorder {
            Ok(recorder) => {
                self.voice.epoch += 1;
                self.voice.session = Some(Session {
                    epoch: self.voice.epoch,
                    operation: 0,
                    target,
                    recorder: Some(Box::new(recorder)),
                    state,
                    level,
                    segments,
                    stopping: false,
                    stage: None,
                    insert: None,
                    inserted: false,
                    had_error: false,
                    caret: None,
                });
                if self.product.voice["mode"] == "local" {
                    self.fetch("voice.warmup", json!({}), "ignore");
                }
            }
            Err(error) => self.status = error,
        }
    }
    fn stop_voice(&mut self) {
        self.voice.hold = None;
        if let Some(s) = &mut self.voice.session {
            s.stopping = true;
            if let Some(r) = &s.recorder {
                r.stop();
            }
        }
    }
    fn release_voice(&mut self) {
        if self
            .voice
            .hold
            .take()
            .is_some_and(|(at, _)| at.elapsed() >= Duration::from_millis(300))
        {
            self.stop_voice();
        }
    }
    fn press_voice(&mut self, ui: &mut Ui<'_>, key: bool) {
        if let Some(s) = &self.voice.session {
            if !s.stopping {
                self.stop_voice();
            }
            return;
        }
        self.begin_voice(ui);
        if self.voice.session.is_some() {
            self.voice.hold = Some((Instant::now(), key));
        }
    }
    pub(crate) fn voice_tick(&mut self, ui: &mut Ui<'_>) {
        self.voice.reap_recorders();
        if self.voice.session.is_some() && !self.voice_valid() {
            self.cancel_voice();
        }
        if !self.voice.retired.is_empty() {
            ui.request_repaint_after(Duration::from_millis(50));
        }
        let Some(s) = &mut self.voice.session else {
            return;
        };
        let (ended, error) = {
            let mut state = s.state.lock().unwrap();
            (state.ended, state.error.take())
        };
        if let Some(error) = error {
            s.had_error = true;
            self.status = error;
        }
        if ended {
            s.stopping = true;
        }
        if s.stage.is_none() && s.insert.is_none() {
            if self
                .product
                .pending
                .values()
                .filter(|p| matches!(p, Pending::Voice { .. }))
                .count()
                >= 2
            {
                ui.request_repaint_after(Duration::from_millis(100));
                return;
            }
            match s.segments.try_recv() {
                Ok(audio) => {
                    s.stage = Some(Stage::Transcribe);
                    let epoch = s.epoch;
                    s.operation += 1;
                    let operation = s.operation;
                    self.rpc(
                        "voice.transcribe",
                        json!({"audioBase64":audio}),
                        Pending::Voice {
                            epoch,
                            operation,
                            cleanup: false,
                        },
                    );
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => {
                    if ended
                        && s.recorder
                            .as_ref()
                            .is_none_or(|recorder| recorder.is_finished())
                    {
                        if !s.inserted && !s.had_error {
                            self.status = assets::t("voice.empty").into();
                        }
                        self.voice.session = None;
                        self.voice.hold = None;
                    }
                }
            }
        }
        if self.voice.session.as_ref().is_some_and(|s| !s.stopping)
            || !self.voice.retired.is_empty()
        {
            ui.request_repaint_after(Duration::from_millis(100));
        }
    }
    pub(crate) fn voice_reply(
        &mut self,
        epoch: u64,
        operation: u64,
        cleanup: bool,
        value: Result<Value, String>,
    ) {
        if !self.voice_valid() {
            return;
        }
        let Some(s) = self
            .voice
            .session
            .as_mut()
            .filter(|s| s.epoch == epoch && s.operation == operation)
        else {
            return;
        };
        let raw = match s.stage.take() {
            Some(Stage::Transcribe) if !cleanup => None,
            Some(Stage::Cleanup(raw)) if cleanup => Some(raw),
            stage => {
                s.stage = stage;
                return;
            }
        };
        let text = match value {
            Ok(value) => value["text"].as_str().unwrap_or("").trim().to_owned(),
            Err(error) => {
                s.had_error = true;
                self.status = error;
                String::new()
            }
        };
        if let Some(raw) = raw {
            s.insert = Some(if text.is_empty() { raw } else { text });
        } else if !text.is_empty() {
            if self.product.voice["cleanup"] == true {
                s.operation += 1;
                let operation = s.operation;
                s.stage = Some(Stage::Cleanup(text.clone()));
                self.rpc(
                    "voice.cleanup",
                    json!({"text":text}),
                    Pending::Voice {
                        epoch,
                        operation,
                        cleanup: true,
                    },
                );
            } else {
                s.insert = Some(text);
            }
        }
    }
    pub(crate) fn voice_insert(&mut self, ui: &mut Ui<'_>, input: &cpui::Response, draft: &str) {
        if self.voice.session.is_some() && !self.voice_valid() {
            self.cancel_voice();
            return;
        }
        let Some(s) = &mut self.voice.session else {
            return;
        };
        if input.focused() || s.caret.is_none() {
            s.caret = ui.text_selection(input).map(|s| s.range());
        }
        if !ui.input().preedit.is_empty() {
            return;
        }
        if let Some(text) = s.insert.take() {
            let (range, text) = insertion(
                draft,
                s.caret.clone().unwrap_or(draft.len()..draft.len()),
                &text,
            );
            let end = range.start + text.len();
            ui.replace_text(input, range, &text);
            s.caret = Some(end..end);
            s.inserted = true;
        }
    }
    /// The width [`Self::voice_controls`] takes beside the send button, so that the composer
    /// leaves room for it: the microphone, or a recording's dot, time, finish and cancel, or a
    /// transcription's spinner, its status with `status`, and cancel. Each follows a 6-pixel gap.
    pub(crate) fn voice_width(&self, ui: &Ui<'_>, status: bool) -> f32 {
        let button = 28.;
        let Some(session) = &self.voice.session else {
            return button;
        };
        let fonts = ui.font_system();
        let small = cpui::Font::ui(ui.theme().font_size_sm);
        if session.stopping {
            let cleaning = matches!(session.stage, Some(Stage::Cleanup(_)));
            let text = if status {
                let label = if cleaning {
                    "voice.cleaning"
                } else {
                    "voice.transcribing"
                };
                fonts.measure(small, assets::t(label)).ceil() + 1. + 6.
            } else {
                0.
            };
            return 14. + 6. + text + button;
        }
        let dot = fonts
            .measure(cpui::Font::ui(ui.theme().font_size), "●")
            .ceil()
            + 1.;
        let time = fonts.measure(small, "00:00").ceil() + 1.;
        dot + 6. + time + 6. + button + 6. + button
    }
    /// The voice controls; a transcription names its stage only with `status`, when the composer
    /// has room for it.
    pub(crate) fn voice_controls(&mut self, ui: &mut Ui<'_>, enabled: bool, status: bool) {
        if self.product.voice.is_null() {
            self.refresh_voice();
        }
        let active = self.voice.session.is_some();
        let stopping = self.voice.session.as_ref().is_some_and(|s| s.stopping);
        if active {
            let (started, level) = {
                let s = self.voice.session.as_ref().unwrap();
                (
                    s.state.lock().unwrap().started,
                    f32::from_bits(s.level.load(Ordering::Relaxed)),
                )
            };
            if stopping {
                ui.spinner().size(14);
                let cleaning = self
                    .voice
                    .session
                    .as_ref()
                    .is_some_and(|s| matches!(s.stage, Some(Stage::Cleanup(_))));
                if status {
                    ui.text(assets::t(if cleaning {
                        "voice.cleaning"
                    } else {
                        "voice.transcribing"
                    }))
                    .text_sm()
                    .muted();
                }
            } else {
                if let Some(at) = started {
                    let color = ui.theme().danger;
                    ui.text("●").text_color(color.alpha(0.4 + level * 0.6));
                    let seconds = at.elapsed().as_secs();
                    ui.text(format!("{}:{:02}", seconds / 60, seconds % 60))
                        .text_sm();
                } else {
                    ui.spinner().size(14);
                }
                if assets::button(ui, "square", assets::t("voice.finish")) {
                    self.stop_voice();
                }
            }
            if assets::button(ui, "x", assets::t("common.cancel")) {
                self.cancel_voice();
            }
        } else {
            let icon = assets::icon(ui, "mic", false);
            let button = ui
                .button(assets::t("voice.dictate"))
                .icon(&icon)
                .icon_only()
                .ghost()
                .small()
                .tooltip(format!("{} · Ctrl Shift M", assets::t("voice.dictate")))
                .disabled(!enabled || !self.voice.retired.is_empty())
                .response();
            if button.pressed() && !self.voice.pointer_held {
                self.voice.pointer_held = true;
                self.press_voice(ui, false);
            }
            if button.clicked() && !self.voice.pointer_held {
                self.press_voice(ui, false);
            }
        }
    }
    pub(crate) fn voice_keys(&mut self, ui: &mut Ui<'_>, enabled: bool) {
        if self.voice.pointer_held && (!ui.input().down || !ui.window_focused()) {
            self.voice.pointer_held = false;
            self.release_voice();
        }
        if self.voice.hold.is_some_and(|(_, key)| key) {
            let release = ui
                .input()
                .key_events
                .iter()
                .find(|e| !e.pressed && e.shortcut.key == KeyCode::Char('m'))
                .map(|e| e.shortcut);
            if let Some(shortcut) = release {
                ui.take_key_event(shortcut, false);
                self.release_voice();
            } else if !ui.input().command || !ui.input().shift || !ui.window_focused() {
                self.release_voice();
            }
        }
        if self.voice.session.is_some() && ui.take_key(Key::Escape) {
            if let Some(s) = &mut self.voice.session {
                if s.stopping && matches!(s.stage, Some(Stage::Cleanup(_))) {
                    let Some(Stage::Cleanup(raw)) = s.stage.take() else {
                        unreachable!()
                    };
                    s.insert = Some(raw);
                } else {
                    self.cancel_voice();
                }
            }
        }
        if ui.take_key_event(Shortcut::command('m').shift(), true) == Some(false)
            && enabled
            && !ui.has_overlay()
            && ui.input().preedit.is_empty()
        {
            self.press_voice(ui, true);
        }
    }
}

#[cfg(test)]
#[path = "voice_shutdown_tests.rs"]
mod shutdown_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transcript_spacing_and_unicode_selection_are_preserved() {
        assert_eq!(
            insertion("hello world", 5..6, "there"),
            (5..6, " there ".into())
        );
        assert_eq!(insertion("你好🙂再见", 7..8, "中文"), (6..6, "中文".into()));
        assert_eq!(insertion("hello.", 99..100, "next"), (6..6, " next".into()));
        assert_eq!(insertion("前后", 3..3, "AI"), (3..3, "AI".into()));
    }
    fn session(app: &mut Conversation) -> u64 {
        app.product.connected = true;
        app.voice.epoch += 1;
        let epoch = app.voice.epoch;
        let (_tx, rx) = mpsc::sync_channel(4);
        app.voice.session = Some(Session {
            epoch,
            operation: 1,
            target: app.voice_target(),
            recorder: None,
            state: Arc::default(),
            level: Arc::default(),
            segments: rx,
            stopping: true,
            stage: Some(Stage::Transcribe),
            insert: None,
            inserted: false,
            had_error: false,
            caret: None,
        });
        epoch
    }
    #[test]
    fn late_results_cannot_cross_navigation_or_new_conversation_targets() {
        let mut app = Conversation::default();
        let epoch = session(&mut app);
        app.generation += 1;
        app.voice_reply(epoch, 1, false, Ok(json!({"text":"old"})));
        assert!(app.voice.session.as_ref().unwrap().insert.is_none());
        let epoch = session(&mut app);
        app.product.cwd = "elsewhere".into();
        app.voice_reply(epoch, 1, false, Ok(json!({"text":"wrong directory"})));
        assert!(app.voice.session.as_ref().unwrap().insert.is_none());
        let epoch = session(&mut app);
        app.cancel_voice();
        app.voice_reply(epoch, 1, false, Ok(json!({"text":"cancelled"})));
        assert!(app.voice.session.is_none());
    }
    #[test]
    fn cleanup_failure_and_empty_result_preserve_the_raw_transcript() {
        for result in [Ok(json!({"text":" "})), Err("offline".into())] {
            let mut app = Conversation::default();
            let epoch = session(&mut app);
            app.product.voice = json!({"cleanup":true});
            app.voice_reply(epoch, 1, false, Ok(json!({"text":"raw"})));
            app.voice_reply(epoch, 2, true, result);
            assert_eq!(
                app.voice.session.as_ref().unwrap().insert.as_deref(),
                Some("raw")
            );
        }
    }
    #[test]
    fn skipped_cleanup_cannot_overwrite_a_later_segment() {
        let mut app = Conversation::default();
        let epoch = session(&mut app);
        app.product.voice = json!({"cleanup":true});
        app.voice_reply(epoch, 1, false, Ok(json!({"text":"raw"})));
        let s = app.voice.session.as_mut().unwrap();
        s.operation = 3;
        s.stage = Some(Stage::Transcribe);
        app.voice_reply(epoch, 2, true, Ok(json!({"text":"late cleanup"})));
        assert!(matches!(
            app.voice.session.as_ref().unwrap().stage,
            Some(Stage::Transcribe)
        ));
    }
    #[test]
    fn native_insertion_is_one_undo_step_and_waits_for_ime_commit() {
        struct Edit {
            app: Conversation,
            draft: String,
            selection: Option<Range<usize>>,
        }
        impl cpui::App for Edit {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let response = ui.textarea(&mut self.draft).aria_label("Draft").response();
                if let Some(range) = self.selection.take() {
                    ui.select_text(&response, range);
                    ui.focus(&response);
                }
                self.app.voice_insert(ui, &response, &self.draft);
            }
        }
        let mut app = Conversation::default();
        let epoch = session(&mut app);
        let mut d = crate::test_driver::Driver::new(Edit {
            app,
            draft: "Hello 中文🙂 end".into(),
            selection: Some(6..16),
        });
        d.frame();
        d.ctx.input.preedit = "拼".into();
        d.app
            .app
            .voice_reply(epoch, 1, false, Ok(json!({"text":"新的内容"})));
        d.frame();
        assert_eq!(d.app.draft, "Hello 中文🙂 end");
        assert!(d.app.app.voice.session.as_ref().unwrap().insert.is_some());
        d.ctx.input.preedit.clear();
        d.frame();
        assert_eq!(d.app.draft, "Hello 新的内容 end");
        d.key(Key::Undo);
        assert_eq!(d.app.draft, "Hello 中文🙂 end");
    }
    #[test]
    fn deferred_voice_edit_does_not_follow_navigation_in_the_same_frame() {
        struct Editor {
            app: Conversation,
            navigate: bool,
        }
        impl cpui::App for Editor {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.app.composer(ui, 0.);
                if self.navigate {
                    self.navigate = false;
                    self.app.open("b".into());
                }
            }
        }
        let mut app = Conversation::default();
        app.selected = "a".into();
        app.drafts.insert("a".into(), "old".into());
        app.drafts.insert("b".into(), "other".into());
        session(&mut app);
        let mut d = crate::test_driver::Driver::with_size(
            Editor {
                app,
                navigate: false,
            },
            700.,
            300.,
        );
        d.app.app.voice.session.as_mut().unwrap().insert = Some("dictation".into());
        d.app.navigate = true;
        d.frame();
        d.frame();
        assert_eq!(d.app.app.selected, "b");
        assert_eq!(d.app.app.drafts["b"], "other");
        assert!(d.app.app.voice.session.is_none());
    }
    #[test]
    fn status_refresh_requests_are_coalesced_without_losing_a_post_write_refresh() {
        let mut app = Conversation::default();
        app.product.connected = true;
        app.refresh_voice();
        let first = app.product.next;
        app.refresh_voice();
        assert_eq!(app.product.next, first);
        app.receive_reply(first, json!({"ready":false}));
        assert!(app.product.next > first);
        let second = app.product.next;
        app.receive_reply(second, json!({"ready":true}));
        assert_eq!(app.product.next, second);
        assert_eq!(app.product.voice["ready"], true);
    }
    #[test]
    fn escape_cancels_recording_and_only_skips_cleanup_after_stop() {
        struct Editor(Conversation);
        impl cpui::App for Editor {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.voice_keys(ui, false);
            }
        }
        for stopped in [false, true] {
            let mut app = Conversation::default();
            session(&mut app);
            let s = app.voice.session.as_mut().unwrap();
            s.stopping = stopped;
            s.stage = Some(Stage::Cleanup("raw".into()));
            let mut d = crate::test_driver::Driver::new(Editor(app));
            d.key(Key::Escape);
            if stopped {
                assert_eq!(
                    d.app.0.voice.session.as_ref().unwrap().insert.as_deref(),
                    Some("raw")
                );
            } else {
                assert!(d.app.0.voice.session.is_none());
            }
        }
    }
    #[test]
    fn hold_release_stops_and_repeats_do_not_start_a_new_capture() {
        struct Editor(Conversation);
        impl cpui::App for Editor {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.voice_keys(ui, true);
            }
        }
        let mut app = Conversation::default();
        session(&mut app);
        app.voice.session.as_mut().unwrap().stopping = false;
        app.voice.hold = Some((Instant::now() - Duration::from_millis(350), true));
        let mut d = crate::test_driver::Driver::new(Editor(app));
        assert!(d.app.0.voice.session.as_ref().unwrap().stopping);
        d.ctx.input.key_events.push(cpui::KeyEvent {
            shortcut: Shortcut::command('m').shift(),
            pressed: true,
            repeat: true,
        });
        d.frame();
        assert!(d.app.0.product.settings_page.is_none());
        assert!(d.app.0.voice.session.is_some());
        assert!(!Conversation::default().composer_enabled());
    }
}
