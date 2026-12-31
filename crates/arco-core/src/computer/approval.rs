use super::*;

// DeskDive evaluates these boundaries at every step, including workflows.
// Protect the host even when the portable executable carries a version suffix.
pub(super) fn policy(review: Review) -> String {
    if review == Review::Unattended {
        // Leave scope and input checks to the local driver in full access.
        return "version = 1\n[control]\nexecution_mode = \"standard\"\n".into();
    }
    let policy = r#"version = 1
[control]
execution_mode = "standard"
[policy]
denied_actions = ["hold", "launch_app", "open_url", "still_export"]
denied_apps = ["arco", "arco-desktop", "Arco.exe", "arco-desktop.exe", "Kettu", "Kettu.exe", "cmd.exe", "powershell.exe", "pwsh.exe", "WindowsTerminal.exe", "wt.exe", "conhost.exe", "OpenConsole.exe", "regedit.exe", "SystemSettings.exe", "control.exe", "consent.exe", "Taskmgr.exe", "mmc.exe", "explorer.exe", "Terminal", "com.apple.Terminal", "com.googlecode.iterm2", "com.apple.systempreferences", "com.apple.loginwindow", "com.apple.SecurityAgent", "gnome-terminal", "gnome-terminal-server", "org.gnome.Console", "gnome-control-center", "xterm", "kitty", "konsole", "Alacritty", "wezterm-gui", "foot", "Hyper", "Ghostty", "com.mitchellh.ghostty", "zenity", "osascript"]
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
