use std::{
    io::{BufRead, Write},
    os::windows::io::{FromRawHandle, OwnedHandle},
    process::Command,
    time::Duration,
};

use serde_json::Value;
use windows_sys::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::{
        Console::{
            ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetStdHandle, STD_OUTPUT_HANDLE,
            SetConsoleMode,
        },
        Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    },
};

use super::*;

const TEST_BG: u32 = 0x111318;

#[test]
fn exit_notification_follows_an_already_consumed_output_finish() {
    let (input, _) = mpsc::sync_channel(1);
    let size = Size::new(80, 12);
    let grid = Arc::new(Mutex::new(Screen::new(size, TEST_BG, input)));
    let observed = Arc::new(Mutex::new(Vec::new()));
    let read = Arc::clone(&grid);
    let values = Arc::clone(&observed);
    let callback: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        // Reading a frame in the callback also proves the publisher released its lock.
        values
            .lock()
            .unwrap()
            .push(read.lock().unwrap().frame(None, 0).unwrap().exit_code);
    });
    let notify = Mutex::new(Some(callback));
    let (output, chunks) = mpsc::channel();
    drop(output);
    parse_output(&grid, chunks, &notify);
    assert_eq!(*observed.lock().unwrap(), vec![None]);
    publish_exit(&grid, &notify, 7);
    assert_eq!(*observed.lock().unwrap(), vec![None, Some(7)]);
}

#[test]
fn a_failed_resize_keeps_the_grid_and_the_same_size_tries_again() {
    let (input, _) = mpsc::sync_channel(1);
    let (old, new) = (Size::new(80, 12), Size::new(96, 18));
    let screen = Mutex::new(Screen::new(old, TEST_BG, input));
    let console = Mutex::new(Some(()));
    let mut calls = 0;
    let mut submit = |fails: bool| {
        resize_grid(&console, &screen, new, |(), size| {
            calls += 1;
            assert!(size == new);
            assert!(screen.try_lock().is_ok(), "the parser can drain output");
            if fails {
                return Err(io::Error::other("injected"));
            }
            Ok(())
        })
    };
    assert!(submit(true).is_err());
    assert!(screen.lock().unwrap().size() == old);
    submit(false).unwrap();
    assert!(screen.lock().unwrap().size() == new);
    // The console has the size now, so it is not asked again.
    submit(true).unwrap();
    assert_eq!(calls, 2);
    // Without a console the grid alone follows the window.
    let gone: Mutex<Option<()>> = Mutex::new(None);
    resize_grid(&gone, &screen, old, |(), _| unreachable!()).unwrap();
    assert!(screen.lock().unwrap().size() == old);
}

#[test]
fn ssh_destination_is_one_argument() {
    let private_key = Authentication::PrivateKey;
    assert!(
        ssh_args("me@dev-box", None, private_key)
            .unwrap()
            .ends_with(&["--", "me@dev-box"])
    );
    assert!(ssh_args("me@[::1]", None, private_key).is_ok());
    for target in [
        "",
        "-oProxyCommand=x",
        "host command",
        "host\n",
        "a\"",
        "a%PATH%",
        "a\\b",
    ] {
        assert!(ssh_args(target, None, private_key).is_err(), "{target:?}");
    }
}

#[test]
fn ssh_identity_stays_one_argument_with_spaces() {
    let key = r"C:\My keys\开发-ed25519";
    let args = ssh_args("dev-box", Some(key), Authentication::PrivateKey).unwrap();
    assert_eq!(
        &args[5..],
        &[
            "-o",
            "PreferredAuthentications=publickey",
            "-o",
            "IdentitiesOnly=yes",
            "-i",
            key,
            "--",
            "dev-box"
        ]
    );
    let mut command = Vec::new();
    for arg in &args[9..] {
        conpty::append_argument(&mut command, arg).unwrap();
    }
    assert_eq!(
        String::from_utf16(&command).unwrap(),
        r#" -i "C:\My keys\开发-ed25519" -- dev-box"#,
    );
    for invalid in ["relative.key", "-F", "C:\\key\0", "C:\\key\""] {
        assert!(ssh_args("dev-box", Some(invalid), Authentication::PrivateKey).is_err());
    }
    let password = ssh_args("dev-box", None, Authentication::Password).unwrap();
    assert_eq!(
        &password[5..],
        &[
            "-o",
            "PreferredAuthentications=password,keyboard-interactive",
            "-o",
            "NumberOfPasswordPrompts=3",
            "--",
            "dev-box"
        ]
    );
}

#[test]
fn config_hosts_lists_concrete_aliases() {
    let config = "\
User global
Host dev box-2 *.corp !bad
    HostName 10.0.0.5
    User me
    Port 2200
    User other
Host=\"quoted\"
  hostname=q.example
  port 22
Match host dev
    User ignored
Host * ?
    User any
Host -oProxyCommand=x
Host plain dev
";
    let hosts: Vec<_> = hosts::parse(config)
        .into_iter()
        .map(|host| (host.alias, host.detail))
        .collect();
    assert_eq!(
        hosts,
        [
            ("dev".into(), "me@10.0.0.5:2200".into()),
            ("box-2".into(), "me@10.0.0.5:2200".into()),
            ("quoted".into(), "q.example".into()),
            ("plain".into(), String::new()),
        ]
    );
}

#[test]
fn screen_tracks_sync_updates_wide_text_and_history() {
    let size = Size::new(32, 4);
    let (input, replies) = mpsc::sync_channel(16);
    let mut screen = Screen::new(size, TEST_BG, input);
    let mut parser = Parser::new();
    let initial = json(screen.frame(None, 0).unwrap());
    let revision = initial["revision"].as_u64().unwrap() as u32;
    let wide = "界🙂".as_bytes();
    screen.advance(&mut parser, b"\x1b[?2026h");
    screen.advance(&mut parser, &wide[..2]);
    screen.advance(&mut parser, &wide[2..]);
    assert!(screen.frame(Some(revision), 0).is_none());
    screen.advance(&mut parser, b"\x1b[?2026l\x1b[6n");
    let frame = json(screen.frame(Some(revision), 0).unwrap());
    assert!(!frame["full"].as_bool().unwrap());
    assert_eq!(frame["lines"][0][1][0][1], 2);
    assert!(frame.to_string().contains("界"));
    assert!(frame.to_string().contains("🙂"));
    assert_eq!(replies.try_recv().unwrap().unwrap(), b"\x1b[1;5R");

    screen.advance(&mut parser, b"\x1b[?1049h\x1b[?2004hFULLSCREEN");
    assert!(
        json(screen.frame(None, 0).unwrap())["altScreen"]
            .as_bool()
            .unwrap()
    );
    assert_eq!(
        screen.input("A\nB".into(), true).0,
        b"\x1b[200~A\rB\x1b[201~"
    );
    screen.advance(&mut parser, b"\x1b[?1049l");
    assert!(
        json(screen.frame(None, 0).unwrap())
            .to_string()
            .contains("界")
    );

    for _ in 0..100 {
        screen.advance(
            &mut parser,
            "彩色\x1b[32m output\x1b[0m\r\n".repeat(500).as_bytes(),
        );
    }
    let scrolled = json(screen.frame(None, 5_000).unwrap());
    assert_eq!(scrolled["history"], 5_000);
    assert_eq!(scrolled["offset"], 5_000);
    assert_eq!(scrolled["lines"].as_array().unwrap().len(), 4);
    assert_eq!(json(screen.frame(None, -5_000).unwrap())["offset"], 0);
    assert!(screen.set_background(0xf5edd8));
    let light = json(screen.frame(None, 0).unwrap());
    assert_eq!(light["background"], 0xf5edd8);
    assert_ne!(light["lines"][0][1][0][2], scrolled["lines"][0][1][0][2]);
}

#[test]
fn conpty_round_trip_resize_and_disconnect() {
    let size = Size::new(80, 12);
    let resized = Size::new(96, 18);
    for _ in 0..3 {
        let session = Session::spawn(
            &std::env::current_exe().unwrap(),
            &[
                "--ignored",
                "--exact",
                "tests::fixture_child",
                "--nocapture",
            ],
            size,
            TEST_BG,
            None,
        )
        .unwrap();
        let ready = until(&session, size, |frame| frame.to_string().contains("child="));
        let text = ready.to_string();
        let pid = text
            .split("child=")
            .nth(1)
            .unwrap()
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse::<u32>()
            .unwrap();
        let child = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        assert!(!child.is_null());
        let child = unsafe { OwnedHandle::from_raw_handle(child) };

        session.input("local check\r".to_owned(), false).unwrap();
        let echo = until(&session, resized, |frame| {
            frame.to_string().contains("ECHO=local check")
        });
        assert_eq!(echo["cols"], 96);
        assert_eq!(echo["rows"], 18);
        session.disconnect();
        let exited = until(&session, resized, |frame| !frame["exitCode"].is_null());
        assert_ne!(exited["exitCode"], 0);
        use std::os::windows::io::AsRawHandle;
        assert_eq!(
            unsafe { WaitForSingleObject(child.as_raw_handle(), 1_000) },
            WAIT_OBJECT_0
        );
    }
}

#[test]
fn conpty_drains_output_before_reporting_exit() {
    let size = Size::new(80, 12);
    let session = Session::spawn(
        &std::env::current_exe().unwrap(),
        &[
            "--ignored",
            "--exact",
            "tests::fixture_short",
            "--nocapture",
        ],
        size,
        TEST_BG,
        None,
    )
    .unwrap();
    let frame = until(&session, size, |frame| frame["exitCode"] == 0);
    assert!(
        frame["lines"].as_array().unwrap().iter().any(|row| {
            let text: String = row[1]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|span| span[5].as_str())
                .collect();
            text.contains("LAST=窗口🙂")
        }),
        "{frame}"
    );
}

#[test]
fn conpty_concurrent_sessions_are_independent() {
    use std::os::windows::io::AsRawHandle;
    let size = Size::new(80, 12);
    let exe = std::env::current_exe().unwrap();
    let args = [
        "--ignored",
        "--exact",
        "tests::fixture_child",
        "--nocapture",
    ];
    let first = Session::spawn(&exe, &args, size, TEST_BG, None).unwrap();
    let second = Session::spawn(&exe, &args, size, TEST_BG, None).unwrap();

    let spawn_child = |session: &Session| {
        let ready = until(session, size, |frame| frame.to_string().contains("child="));
        let pid = ready
            .to_string()
            .split("child=")
            .nth(1)
            .unwrap()
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse::<u32>()
            .unwrap();
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        assert!(!handle.is_null());
        unsafe { OwnedHandle::from_raw_handle(handle) }
    };
    let child_a = spawn_child(&first);
    let child_b = spawn_child(&second);

    first.disconnect();
    let exited_a = until(&first, size, |frame| !frame["exitCode"].is_null());
    assert_ne!(exited_a["exitCode"], 0);
    assert_eq!(
        unsafe { WaitForSingleObject(child_a.as_raw_handle(), 1_000) },
        WAIT_OBJECT_0
    );

    second.input("still-alive\r".to_owned(), false).unwrap();
    let echo_b = until(&second, size, |frame| {
        frame.to_string().contains("ECHO=still-alive")
    });
    assert!(echo_b["exitCode"].is_null());

    second.disconnect();
    let exited_b = until(&second, size, |frame| !frame["exitCode"].is_null());
    assert_ne!(exited_b["exitCode"], 0);
    assert_eq!(
        unsafe { WaitForSingleObject(child_b.as_raw_handle(), 1_000) },
        WAIT_OBJECT_0
    );
}

#[test]
fn dropping_a_late_successful_connection_result_ends_its_job() {
    let size = Size::new(80, 12);
    let session = Session::spawn(
        &std::env::current_exe().unwrap(),
        &[
            "--ignored",
            "--exact",
            "tests::fixture_child",
            "--nocapture",
        ],
        size,
        TEST_BG,
        None,
    )
    .unwrap();
    let ready = until(&session, size, |frame| frame.to_string().contains("child="));
    let pid = ready
        .to_string()
        .split("child=")
        .nth(1)
        .unwrap()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse::<u32>()
        .unwrap();
    let child = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    assert!(!child.is_null());
    let child = unsafe { OwnedHandle::from_raw_handle(child) };
    let (tx, rx) = mpsc::channel::<(u64, Result<Session, String>)>();
    tx.send((42, Ok(session))).unwrap();
    // The native controller discards successful results without a remaining tab.
    let (owner, result) = rx.try_recv().unwrap();
    assert_eq!(owner, 42);
    drop(result);
    use std::os::windows::io::AsRawHandle;
    assert_eq!(
        unsafe { WaitForSingleObject(child.as_raw_handle(), 1000) },
        WAIT_OBJECT_0
    );
}

#[test]
fn askpass_answers_once_then_asks_in_the_terminal() {
    let size = Size::new(80, 12);
    let login = askpass::Login {
        name: "arco-test@host".into(),
        prompt: ASKPASS_PROMPT.into(),
        credential: String::new(),
    };
    let password = Zeroizing::new("synthetic-saved".to_owned());
    let askpass = Askpass::with_login(login, false, Some(password)).unwrap();
    let session = Session::spawn(
        &std::env::current_exe().unwrap(),
        &["--ignored", "--exact", "tests::fixture_ssh", "--nocapture"],
        size,
        TEST_BG,
        Some(askpass),
    )
    .unwrap();
    until(&session, size, |frame| {
        let text = frame.to_string();
        text.contains("FIRST=synthetic-saved") && text.contains("host's password:")
    });
    session.input("typed-secret\r".to_owned(), false).unwrap();
    let done = until(&session, size, |frame| {
        frame.to_string().contains("SECOND=typed-secret")
    });
    // Typed without echo: the only copy on screen is the fixture's report.
    assert_eq!(
        done.to_string().matches("typed-secret").count(),
        1,
        "{done}"
    );
}

const ASKPASS_PROMPT: &str = "arco-test@host's password: ";

/// Stands in for ssh: asks the askpass program twice, like a rejected first password.
#[test]
#[ignore = "launched by the askpass test"]
fn fixture_ssh() {
    for label in ["FIRST", "SECOND"] {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "tests::fixture_askpass",
                "--nocapture",
            ])
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let answer = stdout
            .lines()
            .find_map(|line| line.strip_prefix("ANSWER="))
            .unwrap_or("");
        println!("{label}={answer}");
        io::stdout().flush().unwrap();
    }
}

#[test]
#[ignore = "launched by the askpass test"]
fn fixture_askpass() {
    let session = std::env::var(askpass::SESSION).unwrap();
    print!("ANSWER=");
    io::stdout().flush().unwrap();
    askpass::respond(&session, ASKPASS_PROMPT, None);
}

fn until(session: &Session, size: Size, matches: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        session.resize(size).unwrap();
        let frame = json(session.frame(None, 0, TEST_BG).unwrap());
        if matches(&frame) {
            return frame;
        }
        assert!(
            Instant::now() < deadline,
            "ConPTY fixture timed out: {frame}"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

fn json(frame: Frame) -> Value {
    serde_json::to_value(frame).unwrap()
}

#[test]
#[ignore = "launched by the ConPTY test"]
fn fixture_child() {
    let stdout = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    let mut mode = 0;
    assert_ne!(unsafe { GetConsoleMode(stdout, &mut mode) }, 0);
    assert_ne!(
        unsafe { SetConsoleMode(stdout, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) },
        0
    );
    let mut descendant = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "tests::fixture_descendant"])
        .spawn()
        .unwrap();
    println!("child={}", descendant.id());
    io::stdout().flush().unwrap();
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line).unwrap();
    println!("ECHO={}", line.trim_end());
    io::stdout().flush().unwrap();
    thread::sleep(Duration::from_secs(30));
    descendant.wait().unwrap();
}

#[test]
#[ignore = "launched by the ConPTY test"]
fn fixture_descendant() {
    thread::sleep(Duration::from_secs(30));
}

#[test]
#[ignore = "launched by the ConPTY test"]
fn fixture_short() {
    println!("LAST=窗口🙂");
    io::stdout().flush().unwrap();
}

#[path = "tests/selection.rs"]
mod selection;
