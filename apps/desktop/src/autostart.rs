use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows_registry::{CURRENT_USER, OpenOptions, Transaction, Type};

/// Passed by the login entry so a login launch starts in the tray instead of opening the window.
pub(crate) const LOGIN_ARG: &str = "--autostart";

/// Must stay the bundle's product name: the NSIS uninstaller deletes the Run value by that name.
const ENTRY_NAME: &str = "Arco";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

pub(crate) fn launched_at_login() -> bool {
    std::env::args_os().skip(1).any(|arg| arg == LOGIN_ARG)
}

pub(crate) fn is_enabled() -> Result<bool, String> {
    login_item(CURRENT_USER.options().read(), &command()?, None).map_err(|error| error.to_string())
}

pub(crate) fn set_enabled(enabled: bool) -> Result<bool, String> {
    // A refused change must leave both the Run command and Task Manager's override intact.
    let tx = Transaction::new().map_err(|error| error.to_string())?;
    let result = login_item(
        CURRENT_USER.options().read().write().transaction(&tx),
        &command()?,
        Some(enabled),
    )
    .map_err(|error| error.to_string())?;
    tx.commit().map_err(|error| error.to_string())?;
    Ok(result)
}

fn command() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let path = exe
        .to_str()
        .ok_or("Invalid Unicode in the executable path")?;
    Ok(format!(r#""{path}" {LOGIN_ARG}"#))
}

fn optional<T>(result: windows_registry::Result<T>) -> windows_registry::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == ERROR_FILE_NOT_FOUND.to_hresult() => Ok(None),
        Err(error) => Err(error),
    }
}

// auto-launch's CurrentUser mode still checks and removes machine-wide entries.
fn login_item(
    keys: &mut OpenOptions<'_>,
    command: &str,
    change: Option<bool>,
) -> windows_registry::Result<bool> {
    if change == Some(true) {
        if let Some(approval) = optional(keys.open(APPROVED))? {
            let mut enabled = [0; 12];
            enabled[0] = 2;
            approval.set_bytes(ENTRY_NAME, Type::Bytes, &enabled)?;
        }
        keys.create().open(RUN)?.set_string(ENTRY_NAME, command)?;
        return Ok(true);
    }

    // Another copy can replace the entry while Settings is open. Match the NSIS uninstaller.
    let Some(run) = optional(keys.open(RUN))? else {
        return Ok(false);
    };
    if optional(run.get_string(ENTRY_NAME))?
        .is_none_or(|value| !value.ends_with(LOGIN_ARG) || !value.eq_ignore_ascii_case(command))
    {
        return Ok(false);
    }
    if change == Some(false) {
        run.remove_value(ENTRY_NAME)?;
        // A stale override alone cannot launch anything.
        if let Ok(approval) = keys.open(APPROVED) {
            let _ = approval.remove_value(ENTRY_NAME);
        }
        return Ok(false);
    }
    // Task Manager records the time of disablement in the last eight bytes.
    let Some(approval) = optional(keys.open(APPROVED))? else {
        return Ok(true);
    };
    Ok(optional(approval.get_value(ENTRY_NAME))?
        .as_deref()
        .and_then(|bytes| bytes.last_chunk::<8>())
        .is_none_or(|time| *time == [0; 8]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_item_respects_task_manager_and_other_copies() -> windows_registry::Result<()> {
        // All fixture keys live under an unrelated root in a transaction that never commits.
        let tx = Transaction::new()?;
        let root = CURRENT_USER
            .options()
            .read()
            .write()
            .transaction(&tx)
            .create()
            .open(format!(r"Software\Arco-Login-Test-{}", std::process::id()))?;
        let item = |cmd: &str, change| {
            login_item(root.options().read().write().transaction(&tx), cmd, change)
        };
        let current = r#""C:\Program Files\Arco\arco-desktop.exe" --autostart"#;
        let other = r#""D:\Portable\arco-desktop.exe" --autostart"#;
        assert!(!item(current, None)?);
        assert!(item(current, Some(true))?);
        assert!(item(current, None)?);
        let approval = root
            .options()
            .read()
            .write()
            .transaction(&tx)
            .create()
            .open(APPROVED)?;
        let disabled = [3, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0];
        approval.set_bytes(ENTRY_NAME, Type::Bytes, &disabled)?;
        assert!(!item(current, None)?);
        assert!(item(current, Some(true))?);
        assert!(!item(other, None)?);
        assert!(!item(other, Some(false))?);
        assert!(item(current, None)?);
        assert!(!item(current, Some(false))?);
        assert!(optional(approval.get_value(ENTRY_NAME))?.is_none());
        assert!(!item(current, None)?);
        Ok(())
    }
}
