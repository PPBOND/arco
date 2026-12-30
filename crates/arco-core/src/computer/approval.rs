use super::*;

// DeskDive evaluates these boundaries at every step, including workflows.
// Protect the host even when the portable executable carries a version suffix.
pub(super) fn policy() -> String {
    let policy = r#"version = 1
[control]
execution_mode = "standard"
review_policy = "standard"
[policy]
denied_actions = ["hold", "launch_app", "open_url", "still_export"]
denied_apps = ["arco", "arco-desktop", "Arco.exe", "arco-desktop.exe", "Kettu", "Kettu.exe", "cmd.exe", "powershell.exe", "pwsh.exe", "WindowsTerminal.exe", "wt.exe", "conhost.exe", "OpenConsole.exe", "regedit.exe", "SystemSettings.exe", "control.exe", "consent.exe", "Taskmgr.exe", "mmc.exe", "explorer.exe", "Terminal", "com.apple.Terminal", "com.googlecode.iterm2", "com.apple.systempreferences", "com.apple.loginwindow", "com.apple.SecurityAgent", "gnome-terminal", "gnome-terminal-server", "org.gnome.Console", "gnome-control-center", "xterm", "kitty", "konsole", "Alacritty", "wezterm-gui", "foot", "Hyper", "Ghostty", "com.mitchellh.ghostty", "chrome.exe", "msedge.exe", "firefox.exe", "brave.exe", "opera.exe", "vivaldi.exe", "iexplore.exe", "Google-chrome", "chromium", "Firefox", "Brave-browser", "com.apple.Safari", "org.mozilla.firefox", "com.google.Chrome", "com.microsoft.edgemac", "com.brave.Browser", "zenity", "osascript"]
[privacy]
excluded_apps = ["1Password", "1Password.exe", "com.1password.1password", "com.agilebits.onepassword7", "KeePass.exe", "KeePassXC.exe", "KeePassXC", "org.keepassxc.keepassxc", "Bitwarden", "Bitwarden.exe", "com.bitwarden.desktop", "Dashlane", "Dashlane.exe", "Enpass", "Enpass.exe", "RoboForm.exe", "NordPass.exe", "Proton Pass.exe", "seahorse", "com.apple.keychainaccess", "com.apple.Passwords", "com.apple.SecurityAgent", "consent.exe"]"#;
    let Some(name) = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_owned))
    else {
        return policy.to_owned();
    };
    policy.replacen(
        "denied_apps = [",
        &format!("denied_apps = [{}, ", json!(name)),
        1,
    )
}

fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .take(180)
        .collect()
}

pub(super) async fn ask(agent: &str) -> Result<()> {
    let agent = clean(agent);
    let stop = if cfg!(windows) {
        "Ctrl+Alt+Shift+. 停止 / Stop"
    } else {
        "使用 DeskDive 面板停止 / Stop in the DeskDive HUD"
    };
    let message = format!(
        "{agent} · DeskDive\n\n允许本回合查看整个屏幕并控制前台应用吗？屏幕上的内容可能发送给模型。DeskDive 已随应用提供。\n\nAllow this turn to view the entire screen and control foreground apps? Visible content may reach the model. DeskDive is included with Arco.\n\n{stop}"
    );
    ensure!(
        confirm(message).await,
        "DeskDive access declined or local confirmation unavailable"
    );
    Ok(())
}

#[cfg(windows)]
async fn confirm(message: String) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let (send, answer) = tokio::sync::oneshot::channel();
    let (cancel, cancelled) = tokio::sync::oneshot::channel::<()>();
    // A dropped future must also dismiss the native prompt.
    let _cancel = cancel;
    std::thread::spawn(move || {
        let text: Vec<_> = message.encode_utf16().chain([0]).collect();
        let title: Vec<_> = "Arco · 电脑操作 / Computer Use"
            .encode_utf16()
            .chain([0])
            .collect();
        // The default button denies. Never run a modal loop on the transport thread.
        let thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
        let finished = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done = finished.clone();
        std::thread::spawn(move || {
            let _ = cancelled.blocking_recv();
            unsafe extern "system" fn close(
                hwnd: windows_sys::Win32::Foundation::HWND,
                _: isize,
            ) -> i32 {
                unsafe {
                    PostMessageW(hwnd, WM_CLOSE, 0, 0);
                }
                1
            }
            while !done.load(std::sync::atomic::Ordering::Acquire) {
                unsafe {
                    EnumThreadWindows(thread, Some(close), 0);
                }
                std::thread::sleep(Duration::from_millis(30));
            }
        });
        let result = unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                title.as_ptr(),
                MB_YESNOCANCEL | MB_DEFBUTTON2 | MB_ICONWARNING | MB_TOPMOST,
            )
        };
        finished.store(true, std::sync::atomic::Ordering::Release);
        let _ = send.send(result == IDYES);
    });
    answer.await.unwrap_or(false)
}

#[cfg(not(windows))]
async fn confirm(message: String) -> bool {
    use tokio::process::Command;
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut c = Command::new("/usr/bin/osascript");
        c.args(["-e","on run argv","-e",r#"display dialog (item 1 of argv) with title "Arco · Computer Use" buttons {"Deny","Allow"} default button "Deny" cancel button "Deny" giving up after 45"#,"-e","if gave up of result then error number -128","-e","end run","--",&message]);
        c
    };
    #[cfg(not(target_os = "macos"))]
    let mut command = {
        let mut c = Command::new("/usr/bin/zenity");
        c.args([
            "--question",
            "--default-cancel",
            "--no-markup",
            "--timeout=45",
            "--title=Arco · Computer Use",
            "--text",
            &message,
        ]);
        c
    };
    // The dialog only needs the user's display session, never API keys.
    command.env_clear();
    for key in [
        "HOME",
        "LANG",
        "LC_ALL",
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "XAUTHORITY",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
        "TMPDIR",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .status()
        .await
        .is_ok_and(|s| s.success())
}

#[cfg(windows)]
pub(super) struct Stop(u32, Option<std::thread::JoinHandle<()>>);

#[cfg(windows)]
impl Stop {
    pub fn listen(stop: tokio::sync::watch::Sender<()>) -> Result<Self> {
        use windows_sys::Win32::UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*};
        let (ready, started) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || unsafe {
            let hwnd = std::ptr::null_mut();
            let ok = RegisterHotKey(
                hwnd,
                1,
                MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT,
                VK_OEM_PERIOD.into(),
            ) != 0;
            let _ = ready.send((
                ok,
                windows_sys::Win32::System::Threading::GetCurrentThreadId(),
            ));
            if !ok {
                return;
            }
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, hwnd, 0, 0) > 0 {
                if msg.message == WM_HOTKEY {
                    stop.send_replace(());
                    break;
                }
            }
            UnregisterHotKey(hwnd, 1);
        });
        let (ok, id) = started.recv()?;
        ensure!(ok, "Computer Use stop shortcut is busy");
        Ok(Self(id, Some(thread)))
    }
}
#[cfg(windows)]
impl Drop for Stop {
    fn drop(&mut self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
        if unsafe { PostThreadMessageW(self.0, WM_QUIT, 0, 0) } == 0 {
            return;
        }
        if let Some(thread) = self.1.take() {
            let _ = thread.join();
        }
    }
}
