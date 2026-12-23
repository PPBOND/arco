//! Runs a program in a terminal window that the user sees, for a sign-in or an installation that
//! asks questions.

use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

use crate::process::SpawnSpec;

/// The script that the window runs. It goes when the window is no longer watched.
struct Script(PathBuf);

impl Drop for Script {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_file(status_file(&self.0));
    }
}

fn status_file(script: &Path) -> PathBuf {
    script.with_extension("status")
}

/// Runs `spec` in a window of its own and waits for its end. The answer is whether it succeeded.
/// A failure keeps the window open until the user has read it. Dropping the future closes the
/// window on Windows; elsewhere the user closes it.
pub async fn run(mut spec: SpawnSpec, title: &str) -> io::Result<bool> {
    if let Some((node, npm)) = crate::detection::npm_script(&spec.program) {
        spec.program = node;
        spec.args.insert(0, npm.into());
    }
    let script = write(&spec, title)?;
    window(&spec, &script.0).await
}

fn write(spec: &SpawnSpec, title: &str) -> io::Result<Script> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let extension = if cfg!(windows) { "cmd" } else { "command" };
    let name = format!(
        "arco-{}-{}.{extension}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let path = std::env::temp_dir().join(name);
    let text = text(spec, title, &status_file(&path))?;
    let script = Script(path);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o700);
    }
    let _ = std::fs::remove_file(&script.0);
    io::Write::write_all(&mut options.open(&script.0)?, text.as_bytes())?;
    Ok(script)
}

fn plain(text: &OsStr) -> io::Result<&str> {
    let text = text
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not Unicode"))?;
    if text.contains(['\0', '\r', '\n']) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a line break in a command",
        ));
    }
    Ok(text)
}

#[cfg(windows)]
fn text(spec: &SpawnSpec, title: &str, _status: &Path) -> io::Result<String> {
    // Within quotes a batch file still expands percent signs.
    let quoted = |text: &OsStr| -> io::Result<String> {
        let text = plain(text)?;
        if text.contains('"') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a quote in a command",
            ));
        }
        Ok(format!("\"{}\"", text.replace('%', "%%")))
    };
    let mut command = String::new();
    if spec.program.extension().is_some_and(|extension| {
        ["cmd", "bat"]
            .iter()
            .any(|batch| extension.eq_ignore_ascii_case(batch))
    }) {
        // A batch file reads its arguments once more, so only plain words may go there. Without
        // `call` it would not come back to this one.
        let word = |arg: &std::ffi::OsString| {
            plain(arg).is_ok_and(|arg| {
                arg.chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || "-_=.:/@".contains(ch))
            })
        };
        if !spec.args.iter().all(word) || spec.program.to_string_lossy().contains(['%', '^']) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a batch file cannot take this command",
            ));
        }
        command.push_str("call ");
    }
    command.push_str(&quoted(spec.program.as_os_str())?);
    for arg in &spec.args {
        command.push(' ');
        command.push_str(&quoted(arg)?);
    }
    let folder = match &spec.cwd {
        Some(cwd) => format!("cd /d {}\r\n", quoted(cwd.as_os_str())?),
        None => String::new(),
    };
    let title: String = title
        .chars()
        .filter(|ch| ch.is_alphanumeric() || matches!(ch, ' ' | '.' | '-'))
        .collect();
    // Started without an argument the file opens a window that runs it again, and hands the exit
    // code of that one on.
    Ok(format!(
        "@echo off\r\n\
         if not \"%~1\"==\"run\" (\r\n  start \"\" /wait cmd.exe /d /c \"\"%~f0\" run\"\r\n  exit /b\r\n)\r\n\
         chcp 65001 >nul\r\ntitle {title}\r\n{folder}{command}\r\n\
         if not \"%errorlevel%\"==\"0\" (\r\n  echo.\r\n  pause\r\n  exit /b 1\r\n)\r\n"
    ))
}

#[cfg(unix)]
fn text(spec: &SpawnSpec, _title: &str, status: &Path) -> io::Result<String> {
    let quoted = |text: &OsStr| -> io::Result<String> {
        Ok(format!("'{}'", plain(text)?.replace('\'', r"'\''")))
    };
    let mut script = "#!/bin/sh\n".to_owned();
    for (key, value) in &spec.env {
        let key = plain(key)?;
        if key
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        {
            script.push_str(&format!("export {key}={}\n", quoted(value)?));
        }
    }
    if let Some(cwd) = &spec.cwd {
        script.push_str(&format!("cd {}\n", quoted(cwd.as_os_str())?));
    }
    script.push_str(&quoted(spec.program.as_os_str())?);
    for arg in &spec.args {
        script.push(' ');
        script.push_str(&quoted(arg)?);
    }
    script.push_str(&format!(
        "\ncode=$?\necho $code > {}\n\
         if [ $code -ne 0 ]; then printf '\\n'; read -r _; fi\n",
        quoted(status.as_os_str())?
    ));
    Ok(script)
}

#[cfg(windows)]
async fn window(spec: &SpawnSpec, script: &Path) -> io::Result<bool> {
    use crate::{WireLog, process::Process};

    let mut start = SpawnSpec::new(script);
    start.env.clone_from(&spec.env);
    start.cwd = Some(std::env::temp_dir());
    // The job of `Process` holds the window as well, so dropping it closes that.
    let (process, _output) = Process::start(start, std::sync::Arc::new(WireLog::new(0))).await?;
    process.close_stdin();
    Ok(process.wait().await?.success())
}

#[cfg(unix)]
async fn window(_spec: &SpawnSpec, script: &Path) -> io::Result<bool> {
    open(script)?;
    let status = status_file(script);
    loop {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        if let Ok(code) = tokio::fs::read_to_string(&status).await
            && let Ok(code) = code.trim().parse::<i32>()
        {
            return Ok(code == 0);
        }
    }
}

#[cfg(unix)]
fn open(script: &Path) -> io::Result<()> {
    use std::process::{Command, Stdio};

    let terminals: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("open", &["-a", "Terminal"])]
    } else {
        &[
            ("x-terminal-emulator", &["-e"]),
            ("gnome-terminal", &["--"]),
            ("konsole", &["-e"]),
            ("alacritty", &["-e"]),
            ("kitty", &[]),
            ("xterm", &["-e"]),
        ]
    };
    for (program, args) in terminals {
        let mut command = Command::new(program);
        #[cfg(target_os = "linux")]
        crate::process::remove_appimage_environment(&mut command);
        let child = command
            .args(*args)
            .arg(script)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match child {
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
                return Ok(());
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "No terminal application found",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_batch_file_keeps_quotes_and_percent_signs_apart() {
        let mut spec = SpawnSpec::new(r"C:\A & B\100%\pi.exe");
        spec.args = vec!["auth".into(), "login".into(), "a b & 5%".into()];
        spec.cwd = Some(r"C:\work".into());
        let script = text(&spec, "Pi & \"x\"", Path::new("s")).unwrap();
        assert!(script.contains("title Pi  x\r\n"), "{script}");
        assert!(script.contains("cd /d \"C:\\work\"\r\n"));
        let line = r#""C:\A & B\100%%\pi.exe" "auth" "login" "a b & 5%%""#;
        assert!(script.contains(&format!("\r\n{line}\r\n")), "{script}");
        for arg in ["a\"b", "a\nb"] {
            spec.args = vec![arg.into()];
            assert!(text(&spec, "Pi", Path::new("s")).is_err());
        }

        let mut batch = SpawnSpec::new(r"C:\tools\pi.cmd");
        batch.args = vec!["login".into(), "--to=a.b".into()];
        let script = text(&batch, "Pi", Path::new("s")).unwrap();
        let line = r#"call "C:\tools\pi.cmd" "login" "--to=a.b""#;
        assert!(script.contains(&format!("\r\n{line}\r\n")), "{script}");
        batch.args = vec!["a&b".into()];
        assert!(text(&batch, "Pi", Path::new("s")).is_err());
    }

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "opens terminal windows for a moment"]
    async fn a_window_ends_with_its_program_and_closes_when_nobody_waits() {
        let folder = tempfile::tempdir().unwrap();
        let place = folder.path().join("a & b 100%");
        std::fs::create_dir(&place).unwrap();
        let mut spec = SpawnSpec::new("powershell.exe");
        let write = "Set-Content -Path $env:MARK -Value (Get-Location).Path";
        spec.args = vec!["-NoProfile".into(), "-Command".into(), write.into()];
        spec.cwd = Some(place.clone());
        let mark = folder.path().join("mark.txt");
        spec.env.insert("MARK".into(), mark.clone().into());
        assert!(run(spec.clone(), "Arco test").await.unwrap());
        let written = std::fs::read_to_string(&mark).unwrap();
        assert!(written.trim().ends_with("a & b 100%"), "{written}");

        // It waits for the user after a failure, so only giving up ends it.
        let mark = folder.path().join("pid.txt");
        spec.env.insert("MARK".into(), mark.clone().into());
        let fail = "Set-Content -Path $env:MARK -Value $PID; exit 3";
        spec.args = vec!["-NoProfile".into(), "-Command".into(), fail.into()];
        let waiting = tokio::time::timeout(std::time::Duration::from_secs(4), run(spec, "Test"));
        assert!(waiting.await.is_err());
        assert!(mark.is_file());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_script_reports_how_the_program_ended() {
        let mut spec = SpawnSpec::new("/bin/sh");
        spec.args = vec!["-c".into(), "test \"$WORD\" = \"it's\"".into()];
        spec.env.insert("WORD".into(), "it's".into());
        let script = write(&spec, "x").unwrap();
        let done = std::process::Command::new(&script.0).status().unwrap();
        assert!(done.success());
        let status = std::fs::read_to_string(status_file(&script.0)).unwrap();
        assert_eq!(status.trim(), "0");
    }
}
