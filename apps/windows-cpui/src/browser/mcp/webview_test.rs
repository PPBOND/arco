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
    let mut cdp = cdp::State::default();
    let mut send = |grant: &mut Grant, req: Value| {
        tx.send(req).unwrap();
        let mut received = None;
        pump(|| {
            if let Ok(r) = results.try_recv() {
                received = Some(r.unwrap());
                return true;
            }
            assert!(grant.poll(&view, &mut cdp, None, || {}));
            false
        });
        received.unwrap()
    };
    let eval = |code: &str| json!({"name":"browser_evaluate","arguments":{"code":code}});
    let console = || json!({"name":"browser_console_messages","arguments":{}});
    let device = |preset: &str| json!({"name":"browser_set_device","arguments":{"preset":preset}});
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
    assert!(send(&mut grant, console()).get("error").is_some());
    assert!(send(&mut grant, device("phone")).get("error").is_some());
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
    send(
        &mut grant,
        eval(
            r#"document.body.innerHTML = '<input><br><button>Test</button>';
        document.querySelector('button').onclick = () => document.title = document.querySelector('input').value;"#,
        ),
    );
    let snapshot = send(
        &mut grant,
        json!({"name":"browser_snapshot","arguments":{}}),
    );
    assert_eq!(snapshot["title"], "ok");
    let click = || json!({"name":"browser_click","arguments":{"index":1}});
    assert_eq!(
        send(
            &mut grant,
            json!({"name":"browser_fill","arguments":{"index":0,"text":"typed"}})
        )["ok"],
        true
    );
    assert_eq!(send(&mut grant, click())["ok"], true);
    assert_eq!(send(&mut grant, eval("document.title"))["value"], "typed");
    assert_eq!(
        send(
            &mut grant,
            json!({"name":"browser_scroll","arguments":{"pixels":1}})
        )["ok"],
        true
    );
    send(
        &mut grant,
        eval("console.log('before approval of monitoring')"),
    );
    assert_eq!(send(&mut grant, console())["total"], 0);
    send(
        &mut grant,
        eval(
            "await new Promise(resolve => setTimeout(() => {console.warn('private fixture', 42); resolve()}, 10))",
        ),
    );
    let observed = send(&mut grant, console());
    assert_eq!(observed["warnings"], 1);
    assert_eq!(observed["recent"][0]["arguments"], 2);
    assert!(!observed.to_string().contains("private fixture"));
    assert_eq!(send(&mut grant, device("phone"))["size"], json!([390, 844]));
    assert_eq!(
        send(&mut grant, eval("navigator.maxTouchPoints > 0"))["value"],
        true
    );
    assert_eq!(send(&mut grant, device("desktop"))["ok"], true);
    assert!(
        send(&mut grant, eval("'x'.repeat(70000)"))
            .get("error")
            .is_some()
    );
    assert!(grant.recently_active());
    let snapshot = grant.session.clone();
    grant.handoff();
    assert_eq!(grant.control(), Control::User);
    assert!(send(&mut grant, console()).get("error").is_some());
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
    assert_eq!(send(&mut grant, console())["total"], 0);
    assert_eq!(
        send(
            &mut grant,
            json!({"name":"browser_console_messages","arguments":{"enabled":false}})
        )["enabled"],
        false
    );
    assert!(send(&mut grant, click()).get("error").is_some());
    assert_eq!(send(&mut grant, eval("document.title"))["value"], "typed");
    // Exercise the visible controls against the same live, paired WebView2.
    use crate::{
        browser::{Browser, Tab},
        test_driver::Driver,
    };
    use cpui::accesskit::Role;
    use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
    use wry::WebViewExtWindows;
    struct Surface(Browser);
    impl cpui::App for Surface {
        fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
            self.0.control_bar(ui, true);
            self.0.sync_target(ui, true);
            self.0.tabs[self.0.active].sync_control(ui, true);
        }
    }
    let hwnd = view.hwnd();
    // SAFETY: the child is owned by the test fixture for this whole check.
    let enabled = || unsafe { IsWindowEnabled(hwnd).as_bool() };
    let mut browser = Browser::new(true);
    browser.tabs.push(Tab {
        view: Some(view),
        grant: Some(grant),
        cdp,
        navigated: epoch.clone(),
        ..Default::default()
    });
    browser.target = Some(0);
    let mut d = Driver::with_size(Surface(browser), 360., 54.);
    d.frame();
    crate::render_tests::save(&d.r, "browser-ai-active");
    assert!(!enabled());
    d.app.0.add(None);
    d.frame();
    assert_eq!((d.app.0.active, d.app.0.target), (1, Some(0)));
    assert!(d.app.0.tabs[1].grant.is_none());
    tx.send(eval("document.title")).unwrap();
    let mut result = None;
    pump(|| {
        d.frame();
        result = results.try_recv().ok();
        result.is_some()
    });
    assert_eq!(result.unwrap().unwrap()["value"], "typed");
    crate::render_tests::save(&d.r, "browser-ai-background");
    d.click(Role::Button, "接管");
    d.frame();
    assert_eq!(d.app.0.active, 0);
    d.app.0.tabs[0].restore_visibility().unwrap();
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
    let tab = &mut d.app.0.tabs[0];
    let view = tab.view.take().unwrap();
    let mut grant = tab.grant.take().unwrap();
    // Empty polls do not query the URL. A request must still check it.
    let mut other = Grant::start(
        "https://different.invalid/".into(),
        Waker::new(|| {}),
        Arc::default(),
    )
    .unwrap();
    assert!(other.poll(&view, &mut tab.cdp, None, || panic!(
        "idle poll requested paint"
    )));
    let (queue, requests) = mpsc::channel();
    other.queue = requests;
    let (reply, _response) = oneshot::channel();
    queue
        .send(Request {
            turn: 0,
            action: Action::Snapshot {},
            reply,
        })
        .unwrap();
    assert!(!other.poll(&view, &mut tab.cdp, None, || {}));
    let generation = grant.generation;
    view.load_url("data:text/html,%3Ctitle%3ENext%3C/title%3E")
        .unwrap();
    pump(|| epoch.load(Ordering::Acquire) != generation);
    assert!(!grant.poll(&view, &mut tab.cdp, None, || {}));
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
