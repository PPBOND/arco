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
    app.voice.session = Some(Session {
        epoch,
        operation: 1,
        target: app.voice_target(),
        recorder: None,
        audio: capture::channel().1,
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
        app.product.host.voice = json!({"cleanup":true});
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
    app.product.host.voice = json!({"cleanup":true});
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
    assert_eq!(app.product.host.voice["ready"], true);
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
