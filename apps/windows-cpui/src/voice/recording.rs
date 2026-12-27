use super::*;
use crate::application::{Product, SettingsRequest};

fn voice_queue_full(product: &Product) -> bool {
    product
        .pending
        .values()
        .filter(|p| matches!(p, Pending::Settings(SettingsRequest::Voice { .. })))
        .nth(1)
        .is_some()
}

impl Conversation {
    fn voice_source(&self) -> (&str, &str) {
        let thread = self.product.thread.as_ref();
        let agent = thread.map_or(self.product.agent.as_str(), |t| t.agent_id.as_str());
        let cwd = thread
            .and_then(|t| t.cwd.as_deref())
            .unwrap_or(&self.product.cwd);
        (agent, cwd)
    }

    pub(super) fn voice_target(&self) -> Target {
        let (agent, cwd) = self.voice_source();
        Target {
            generation: self.generation,
            thread: self.draft_owner().to_owned(),
            agent: agent.to_owned(),
            cwd: cwd.to_owned(),
        }
    }

    pub(super) fn voice_valid(&self) -> bool {
        self.product.connected
            && self.product.settings_page.is_none()
            && self.voice.session.as_ref().is_some_and(|s| {
                let (agent, cwd) = self.voice_source();
                s.target.generation == self.generation
                    && s.target.thread == self.draft_owner()
                    && s.target.agent == agent
                    && s.target.cwd == cwd
            })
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
        // The model change returns its own status. A previous read may arrive after it.
        self.supersede_fetch("voice");
        self.product.host.voice_progress = json!({});
        self.rpc(
            if install {
                "voice.install"
            } else {
                "voice.uninstall"
            },
            json!({"modelId":id}),
            Pending::Settings(SettingsRequest::VoiceModel {
                id: id.into(),
                install,
            }),
        );
    }

    pub(crate) fn refresh_voice(&mut self) {
        let current = self.product.revisions.get("voice");
        if self
            .product
            .pending
            .values()
            .any(|p| matches!(p, Pending::Data("voice", _, revision) if Some(revision) == current))
        {
            self.product.host.voice_again = true;
            return;
        }
        self.product.host.voice_again = false;
        if self.product.connected {
            self.fetch("voice.status", json!({}), "voice");
        }
    }

    pub(super) fn take_microphone(&mut self) {
        // Only the microphone is shared. A stopped recording still owns its transcript.
        for pane in self.split.others_mut() {
            if pane.voice.session.as_ref().is_some_and(|s| !s.stopping) {
                pane.voice.cancel();
            }
        }
    }

    pub(super) fn begin_voice(&mut self, ui: &mut Ui<'_>) {
        if !self.composer_enabled() || self.product.settings_page.is_some() {
            return;
        }
        if self.voice.session.is_some() || !self.voice.retired.is_empty() {
            return;
        }
        if self.product.host.voice["ready"] != true {
            self.product.settings_page = Some("voice".into());
            self.refresh_voice();
            return;
        }
        if voice_queue_full(&self.product) {
            self.status = assets::t("voice.transcribing").into();
            return;
        }
        self.take_microphone();
        let target = self.voice_target();
        let (mut output, audio) = capture::channel();
        let waker = ui.waker();
        let recorder = cpui::audio::Recorder::start(move |event| {
            let keep = output.record(event);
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
                    audio,
                    stopping: false,
                    stage: None,
                    insert: None,
                    inserted: false,
                    had_error: false,
                    caret: None,
                });
                if self.product.host.voice["mode"] == "local" {
                    self.fetch("voice.warmup", json!({}), "ignore");
                }
            }
            Err(error) => self.status = error,
        }
    }

    pub(super) fn stop_voice(&mut self) {
        self.voice.hold = None;
        if let Some(s) = &mut self.voice.session {
            s.stopping = true;
            if let Some(r) = &s.recorder {
                r.stop();
            }
        }
    }

    pub(super) fn release_voice(&mut self) {
        if self
            .voice
            .hold
            .take()
            .is_some_and(|(at, _)| at.elapsed() >= Duration::from_millis(300))
        {
            self.stop_voice();
        }
    }

    pub(super) fn press_voice(&mut self, ui: &mut Ui<'_>, key: bool) {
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
        if self.voice.session.is_some() && !self.voice_valid() {
            self.cancel_voice();
        }
        self.voice.reap(ui);
        let Some(s) = &mut self.voice.session else {
            return;
        };
        if let Some(error) = s.audio.poll() {
            s.had_error = true;
            self.status = error;
        }
        if s.audio.ended {
            s.stopping = true;
            if s.recorder
                .as_ref()
                .is_some_and(|recorder| !recorder.is_finished())
            {
                ui.request_repaint_after(Duration::from_millis(50));
            }
        }
        if s.stage.is_none() && s.insert.is_none() {
            self.transcribe_next(ui);
        }
        if self.voice.session.as_ref().is_some_and(|s| !s.stopping) {
            ui.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn transcribe_next(&mut self, ui: &mut Ui<'_>) {
        let Some(s) = &mut self.voice.session else {
            return;
        };
        if s.audio.is_empty() {
            if s.audio.ended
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
            return;
        }
        if voice_queue_full(&self.product) {
            ui.request_repaint_after(Duration::from_millis(100));
            return;
        }
        if let Some(audio) = s.audio.next_segment() {
            s.stage = Some(Stage::Transcribe);
            let epoch = s.epoch;
            s.operation += 1;
            let operation = s.operation;
            let mut params = json!({});
            params["audioBase64"] = Value::String(audio);
            self.rpc(
                "voice.transcribe",
                params,
                Pending::Settings(SettingsRequest::Voice {
                    epoch,
                    operation,
                    cleanup: false,
                }),
            );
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
            if self.product.host.voice["cleanup"] == true {
                s.operation += 1;
                let operation = s.operation;
                let params = json!({"text":text});
                s.stage = Some(Stage::Cleanup(text));
                self.rpc(
                    "voice.cleanup",
                    params,
                    Pending::Settings(SettingsRequest::Voice {
                        epoch,
                        operation,
                        cleanup: true,
                    }),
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
        if self.product.host.voice.is_null() && !self.awaits(&["voice"]) {
            self.refresh_voice();
        }
        let active = self.voice.session.is_some();
        let stopping = self.voice.session.as_ref().is_some_and(|s| s.stopping);
        if active {
            let (started, level) = {
                let s = self.voice.session.as_ref().unwrap();
                (s.audio.started, s.audio.level())
            };
            if stopping {
                crate::activity::loading(ui, 14.);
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
                self.recording_clock(ui, started, level);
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

    fn recording_clock(&mut self, ui: &mut Ui<'_>, started: Option<Instant>, level: f32) {
        if let Some(at) = started {
            let color = ui.theme().danger;
            ui.text("●").text_color(color.alpha(0.4 + level * 0.6));
            let seconds = at.elapsed().as_secs();
            ui.text(format!("{}:{:02}", seconds / 60, seconds % 60))
                .text_sm();
        } else {
            crate::activity::loading(ui, 14.);
        }
        if assets::button(ui, "square", assets::t("voice.finish")) {
            self.stop_voice();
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
        if self.voice.session.is_some()
            && ui.take_key(Key::Escape)
            && let Some(s) = &mut self.voice.session
        {
            if s.stopping && matches!(s.stage, Some(Stage::Cleanup(_))) {
                let Some(Stage::Cleanup(raw)) = s.stage.take() else {
                    unreachable!()
                };
                s.insert = Some(raw);
            } else {
                self.cancel_voice();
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
