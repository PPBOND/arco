use std::{
    future::Future,
    io::{self, PipeWriter},
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    process::{ExitStatus, Stdio},
    sync::Mutex,
};

use tokio::process::{ChildStderr, ChildStdin, ChildStdout, Command};

use super::SpawnSpec;

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod descendants;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn relay_image(pid: u32) -> Option<(std::path::PathBuf, u64)> {
    let birth = descendants::birth(pid)?;
    #[cfg(target_os = "linux")]
    let path = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    #[cfg(target_os = "macos")]
    let path = {
        use std::os::unix::ffi::OsStrExt;
        let mut buf = [0u8; 4096];
        let size = unsafe { libc::proc_pidpath(pid as _, buf.as_mut_ptr().cast(), buf.len() as _) };
        if size <= 0 {
            return None;
        }
        std::path::PathBuf::from(std::ffi::OsStr::from_bytes(&buf[..size as usize]))
    };
    Some((path, birth))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn relay_image(_: u32) -> Option<(std::path::PathBuf, u64)> {
    None
}

pub(super) struct Tree(Mutex<Option<PipeWriter>>);

#[cfg(target_os = "linux")]
pub(super) fn launch(pid: u32, birth: u64) -> Option<(String, i64)> {
    use std::sync::OnceLock;
    static CLOCK: OnceLock<(u64, u64)> = OnceLock::new();
    if CLOCK.get().is_none() {
        let stat = std::fs::read_to_string("/proc/stat").ok()?;
        let boot = stat
            .lines()
            .find_map(|l| l.strip_prefix("btime "))?
            .parse::<u64>()
            .ok()?;
        // SAFETY: sysconf only queries a constant clock rate.
        let ticks = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).ok()?;
        CLOCK.set((boot, ticks)).ok();
    }
    let &(boot, ticks) = CLOCK.get()?;
    let path = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    if stat
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(19)?
        .parse::<u64>()
        .ok()?
        != birth
    {
        return None;
    }
    let ms = boot
        .checked_mul(1000)?
        .checked_add(birth.checked_mul(1000)?.checked_div(ticks)?)?;
    Some((
        path.file_name()?.to_str()?.to_ascii_lowercase(),
        ms.try_into().ok()?,
    ))
}

#[cfg(target_os = "macos")]
pub(super) fn launch(pid: u32, birth: u64) -> Option<(String, i64)> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: proc_pidinfo fills the BSD record only on an exact size match.
    let info = unsafe {
        if libc::proc_pidinfo(
            pid as _,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        ) != size
        {
            return None;
        }
        info.assume_init()
    };
    if info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec != birth {
        return None;
    }
    let name: Vec<u8> = info
        .pbi_name
        .into_iter()
        .take_while(|&n| n != 0)
        .map(|n| n as u8)
        .collect();
    Some((
        String::from_utf8(name).ok()?.to_ascii_lowercase(),
        (birth / 1000).try_into().ok()?,
    ))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn launch(_: u32, _: u64) -> Option<(String, i64)> {
    None
}

impl Tree {
    pub(super) fn terminate(&self) -> io::Result<()> {
        self.0.lock().unwrap().take();
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) fn members(&self, leader: u32) -> io::Result<Vec<(u32, u64)>> {
        Ok(unsafe { descendants::snapshot(leader as libc::pid_t) })
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(super) fn members(&self, _leader: u32) -> io::Result<Vec<(u32, u64)>> {
        Ok(Vec::new())
    }
}

pub(super) struct Spawned<Wait> {
    pub pid: u32,
    pub tree: Tree,
    pub stdin: ChildStdin,
    pub stdout: ChildStdout,
    pub stderr: ChildStderr,
    pub wait: Wait,
}

pub(super) fn spawn(
    spec: SpawnSpec,
    isolated: bool,
) -> io::Result<Spawned<impl Future<Output = io::Result<ExitStatus>>>> {
    let (watchdog, lifetime) = io::pipe()?;
    let watchdog_fd = unsafe { libc::fcntl(watchdog.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 3) };
    if watchdog_fd == -1 {
        return Err(io::Error::last_os_error());
    }
    let watchdog_fd = unsafe { OwnedFd::from_raw_fd(watchdog_fd) };
    let max_fd = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) };
    if max_fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut command = Command::new(spec.program);
    // When launched from Finder, Arco can locate an npm launcher outside
    // PATH, but its /usr/bin/env node shebang only sees the child's PATH.
    #[cfg(target_os = "macos")]
    if !spec.env.contains_key(std::ffi::OsStr::new("PATH"))
        && let Some(path) = std::env::var_os("PATH")
        && let Some(node) = crate::detection::path_index().find(&["node".into()])
        && let Some(extended) = path_with_node(&path, &node)
    {
        command.env("PATH", extended);
    }
    if isolated {
        command.env_clear();
    }
    command
        .args(spec.args)
        .envs(spec.env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .process_group(0);
    #[cfg(target_os = "linux")]
    super::remove_appimage_environment(command.as_std_mut());
    if let Some(cwd) = spec.cwd {
        command.current_dir(cwd);
    }
    unsafe {
        command.pre_exec(move || {
            let leader = libc::getpid();
            match libc::fork() {
                -1 => Err(io::Error::last_os_error()),
                0 => watch_parent(watchdog_fd.as_raw_fd(), max_fd as libc::c_int, leader),
                _ => Ok(()),
            }
        });
    }
    let mut child = command.spawn()?;
    Ok(Spawned {
        pid: child.id().unwrap(),
        tree: Tree(Mutex::new(Some(lifetime))),
        stdin: child.stdin.take().unwrap(),
        stdout: child.stdout.take().unwrap(),
        stderr: child.stderr.take().unwrap(),
        wait: async move { child.wait().await },
    })
}

#[cfg(target_os = "macos")]
fn path_with_node(path: &std::ffi::OsStr, node: &std::path::Path) -> Option<std::ffi::OsString> {
    let directory = node.parent()?;
    if !directory.is_absolute() || std::env::split_paths(path).any(|dir| dir == directory) {
        return None;
    }
    std::env::join_paths(std::env::split_paths(path).chain([directory.to_owned()])).ok()
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn finder_path_keeps_existing_tools_ahead_of_node() {
    use std::{ffi::OsStr, path::Path};
    let node = Path::new("/usr/local/bin/node");
    let path = path_with_node(OsStr::new("/usr/bin:/bin"), node).unwrap();
    assert_eq!(path, "/usr/bin:/bin:/usr/local/bin");
    assert!(path_with_node(&path, node).is_none());
    assert!(path_with_node(&path, Path::new("relative/node")).is_none());
}

/// The pre-exec watchdog stays in the child group. EOF also detects SIGKILL of Arco.
unsafe fn watch_parent(watchdog_fd: libc::c_int, max_fd: libc::c_int, _leader: libc::pid_t) -> ! {
    unsafe {
        if libc::dup2(watchdog_fd, libc::STDIN_FILENO) == -1 {
            libc::kill(0, libc::SIGKILL);
            libc::_exit(1);
        }
        close_other_fds(max_fd);
        let mut signals = std::mem::zeroed();
        libc::sigfillset(&mut signals);
        libc::sigprocmask(libc::SIG_SETMASK, &signals, std::ptr::null_mut());
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let mut descendants = descendants::Tracker::new(_leader);
        let mut lifetime = libc::pollfd {
            fd: libc::STDIN_FILENO,
            events: libc::POLLIN,
            revents: 0,
        };
        loop {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            descendants.refresh();
            let ready = libc::poll(&mut lifetime, 1, 50);
            if ready > 0
                || (ready < 0 && io::Error::last_os_error().raw_os_error() != Some(libc::EINTR))
            {
                break;
            }
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        descendants.terminate();
        libc::kill(0, libc::SIGKILL);
        libc::_exit(1);
    }
}

unsafe fn close_other_fds(max_fd: libc::c_int) {
    unsafe {
        #[cfg(target_os = "linux")]
        if libc::syscall(libc::SYS_close_range, 1u32, u32::MAX, 0u32) == 0 {
            return;
        }
        for fd in 1..max_fd {
            libc::close(fd);
        }
    }
}
