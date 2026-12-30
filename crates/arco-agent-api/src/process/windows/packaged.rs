//! AppX requires its container before the agent job. A short-lived launcher
//! holds the suspended child until the desktop confirms job ownership.
use super::*;
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use windows_sys::Win32::System::Threading::{
    PROCESS_SET_QUOTA, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};

const LAUNCH: &str = "--arco-packaged-launch";

pub(super) fn is_packaged(path: &Path) -> bool {
    path.is_absolute()
        && !is_batch_script(path)
        && path.components().any(|p| {
            p.as_os_str()
                .eq_ignore_ascii_case(OsStr::new("WindowsApps"))
        })
}

pub(super) fn launch(
    spec: SpawnSpec,
    job: &OwnedHandle,
    input: io::PipeReader,
    output: io::PipeWriter,
    error: io::PipeWriter,
    tx: &mut io::PipeWriter,
    rx: &mut io::PipeReader,
) -> io::Result<(u32, OwnedHandle)> {
    let mut command = std::process::Command::new(env::current_exe()?);
    if let Some(cwd) = spec.cwd {
        command.current_dir(cwd);
    }
    let mut launcher = command
        .arg(LAUNCH)
        .arg(&spec.program)
        .args(spec.args)
        .envs(spec.env)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(input)
        .stdout(output)
        .stderr(error)
        .spawn()?;
    drop(command);
    // Only the launcher can write the PID. The agent cannot run until the ack.
    let mut bytes = [0; 4];
    // The suspended child shares stdout, so EOF alone cannot signal launcher loss.
    let started = std::time::Instant::now();
    let deadline = std::time::Duration::from_secs(15);
    loop {
        if let Some(status) = launcher.try_wait()? {
            cleanup_unreported(&launcher, &spec.program);
            return Err(io::Error::from_raw_os_error(status.code().unwrap_or(1)));
        }
        let mut available = 0;
        if unsafe {
            windows_sys::Win32::System::Pipes::PeekNamedPipe(
                rx.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        } != 0
            && available >= 4
        {
            rx.read_exact(&mut bytes)?;
            break;
        }
        if started.elapsed() >= deadline {
            if launcher.kill().is_ok() && launcher.wait().is_ok() {
                cleanup_unreported(&launcher, &spec.program);
            }
            return Err(io::ErrorKind::TimedOut.into());
        }
        unsafe { WaitForSingleObject(launcher.as_raw_handle(), 5) };
    }
    let pid = u32::from_le_bytes(bytes);
    let rights = PROCESS_SET_QUOTA
        | PROCESS_TERMINATE
        | PROCESS_QUERY_LIMITED_INFORMATION
        | PROCESS_SYNCHRONIZE;
    let handle = unsafe { OpenProcess(rights, 0, pid) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let process = unsafe { OwnedHandle::from_raw_handle(handle) };
    checked(unsafe { AssignProcessToJobObject(job.as_raw_handle(), handle) })?;
    tx.write_all(&[1])?;
    let remaining = deadline.saturating_sub(started.elapsed()).as_millis() as u32;
    if unsafe { WaitForSingleObject(launcher.as_raw_handle(), remaining) } != WAIT_OBJECT_0 {
        // At this point dropping the job also closes the suspended agent.
        let _ = launcher.kill();
        return Err(io::ErrorKind::TimedOut.into());
    }
    let status = launcher.wait()?;
    if !status.success() {
        return Err(io::Error::from_raw_os_error(status.code().unwrap_or(1)));
    }
    Ok((pid, process))
}

// An abnormal launcher exit can predate its first pipe write. Match the direct
// child, image and lifetime while holding both handles, never just a recycled PID.
fn cleanup_unreported(launcher: &std::process::Child, program: &Path) {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    let mut start = FILETIME::default();
    let mut end = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    if unsafe {
        GetProcessTimes(
            launcher.as_raw_handle(),
            &mut start,
            &mut end,
            &mut kernel,
            &mut user,
        )
    } == 0
    {
        return;
    }
    let stamp = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    let range = stamp(start)..=stamp(end);
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return;
    }
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    while found != 0 {
        let pid = entry.th32ProcessID;
        if entry.th32ParentProcessID == launcher.id() {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let image = OsString::from_wide(&entry.szExeFile[..len]);
            let h = unsafe {
                OpenProcess(
                    PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
                    0,
                    pid,
                )
            };
            if !h.is_null() {
                let child = unsafe { OwnedHandle::from_raw_handle(h) };
                if live_start(pid)
                    .ok()
                    .flatten()
                    .is_some_and(|t| range.contains(&t))
                    && program
                        .file_name()
                        .is_some_and(|name| image.eq_ignore_ascii_case(name))
                {
                    unsafe { TerminateProcess(child.as_raw_handle(), 1) };
                }
            }
        }
        found = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
}

/// Called before desktop/CLI initialization. This process exits before ACP starts.
pub fn handle_packaged_launch() {
    let mut args = env::args_os().skip(1);
    if args.next().as_deref() != Some(OsStr::new(LAUNCH)) {
        return;
    }
    let result = hand_off(args);
    std::process::exit(result.err().map_or(0, |e| e.raw_os_error().unwrap_or(1)));
}

fn hand_off(mut args: impl Iterator<Item = OsString>) -> io::Result<()> {
    let mut spec = SpawnSpec::new(args.next().ok_or(io::ErrorKind::InvalidInput)?);
    if !is_packaged(&spec.program) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    spec.args.extend(args);
    let handles = [
        io::stdin().as_raw_handle(),
        io::stdout().as_raw_handle(),
        io::stderr().as_raw_handle(),
    ];
    let (pid, process, thread) = create(spec, handles, None, false)?;
    let start = || -> io::Result<()> {
        let mut out = io::stdout().lock();
        out.write_all(&pid.to_le_bytes())?;
        out.flush()?;
        let mut ack = [0];
        io::stdin().read_exact(&mut ack)?;
        if ack != [1] {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    };
    // EOF before the ack means the launcher still owns cleanup, even on host death.
    if let Err(e) = start() {
        unsafe { TerminateProcess(process.as_raw_handle(), 1) };
        return Err(e);
    }
    Ok(())
}
