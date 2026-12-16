use super::*;
use crate::browser::test_view::{pump, with_view};

#[test]
#[ignore = "requires a Windows desktop with WebView2"]
fn script_approval_execution_and_revocation() {
    with_view(check_script_access);
}

fn check_script_access(view: wry::WebView, epoch: Arc<AtomicU64>) {
    let mut grant = Grant::start(view.url().unwrap(), Waker::new(|| {}), epoch.clone()).unwrap();
    let code = grant.code.clone();
    // An invalid new pairing must drop the old transport even before writing.
    let previous = Grant::start(
        view.url().unwrap(),
        Waker::new(|| {}),
        Arc::new(AtomicU64::new(0)),
    )
    .unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let mut client = Some(BufReader::new(
            ClientOptions::new()
                .open(pipe(&previous.code).unwrap())
                .unwrap(),
        ));
        assert!(
            call(
                &mut client,
                &json!({"name":"browser_connect","arguments":{"code":"bad"}})
            )
            .await
            .is_err()
        );
        assert!(client.is_none());
    });
    drop(previous);
    let (tx, rx) = mpsc::channel::<Value>();
    let (out, results) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut client = None;
        while let Ok(req) = rx.recv() {
            out.send(rt.block_on(call(&mut client, &req))).unwrap();
        }
    });
    let send = |grant: &mut Grant, req: Value| {
        tx.send(req).unwrap();
        let mut received = None;
        pump(|| {
            if let Ok(r) = results.try_recv() {
                received = Some(r.unwrap());
                return true;
            }
            assert!(grant.poll(&view));
            false
        });
        received.unwrap()
    };
    let eval = |code: &str| json!({"name":"browser_evaluate","arguments":{"code":code}});
    assert_eq!(
        send(
            &mut grant,
            json!({"name":"browser_connect","arguments":{"code":code}})
        )["status"],
        "pending"
    );
    assert!(
        send(&mut grant, eval("document.title='no'"))
            .get("error")
            .is_some()
    );
    assert_eq!(grant.control(), Control::AwaitingApproval);
    grant.handoff();
    assert_eq!(grant.control(), Control::Agent);
    assert_eq!(send(&mut grant, eval("document.title"))["value"], "Fixture");
    assert_eq!(
        send(
            &mut grant,
            eval("document.title='ok'; return await Promise.resolve(document.title)")
        )["value"],
        "ok"
    );
    assert!(
        send(&mut grant, eval("throw new Error('demo')"))["error"]
            .as_str()
            .unwrap()
            .contains("demo")
    );
    assert_eq!(send(&mut grant, eval("1 + 2"))["value"], 3);
    assert!(
        send(&mut grant, eval("'x'.repeat(70000)"))
            .get("error")
            .is_some()
    );
    assert!(grant.recently_active());
    let snapshot = grant.session.clone();
    grant.handoff();
    assert_eq!(grant.control(), Control::User);
    assert!(
        send(&mut grant, eval("document.title='blocked'"))
            .get("error")
            .is_some()
    );
    assert!(
        send(
            &mut grant,
            json!({"name":"browser_snapshot","arguments":{}})
        )
        .get("error")
        .is_some()
    );
    grant.handoff();
    assert_ne!(snapshot, grant.session);
    assert_eq!(send(&mut grant, eval("document.title"))["value"], "ok");
    // Exercise the visible controls against the same live, paired WebView2.
    use crate::{browser::Tab, test_driver::Driver};
    use cpui::accesskit::Role;
    use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
    use wry::WebViewExtWindows;
    struct Surface(Tab);
    impl cpui::App for Surface {
        fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
            self.0.control_bar(ui, true);
            self.0.sync_control(ui, true);
        }
    }
    let hwnd = view.hwnd();
    // SAFETY: the child is owned by the test fixture for this whole check.
    let enabled = || unsafe { IsWindowEnabled(hwnd).as_bool() };
    let mut d = Driver::with_size(
        Surface(Tab {
            view: Some(view),
            grant: Some(grant),
            ..Default::default()
        }),
        360.,
        54.,
    );
    d.frame();
    crate::render_tests::save(&d.r, "browser-ai-active");
    assert!(!enabled());
    d.click(Role::Button, "接管");
    d.frame();
    assert!(enabled());
    crate::render_tests::save(&d.r, "browser-ai-paused");
    d.click(Role::Button, "交还");
    d.frame();
    assert!(!enabled());
    crate::render_tests::save(&d.r, "browser-ai-ready");
    d.ctx.set_theme(cpui::Theme {
        motion: 0.,
        ..cpui::Theme::dark()
    });
    d.frame();
    crate::render_tests::save(&d.r, "browser-ai-dark");
    let view = d.app.0.view.take().unwrap();
    let mut grant = d.app.0.grant.take().unwrap();
    let actual = grant.url.clone();
    grant.url = "https://different.invalid/".into();
    assert!(!grant.poll(&view));
    grant.url = actual;
    let generation = grant.generation;
    view.load_url("data:text/html,%3Ctitle%3ENext%3C/title%3E")
        .unwrap();
    pump(|| epoch.load(Ordering::Acquire) != generation || view.url().unwrap() != grant.url);
    assert!(!grant.poll(&view));
    drop(grant);
    tx.send(eval("42")).unwrap();
    assert!(
        results
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .is_err()
    );
    drop(tx);
    worker.join().unwrap();
}
