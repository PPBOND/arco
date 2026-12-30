use std::{
    cmp::Ordering,
    env,
    ffi::{OsStr, OsString},
    fs::File,
    future::Future,
    io,
    mem::{size_of, size_of_val},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::ExitStatusExt,
    },
    path::Path,
    process::ExitStatus,
    ptr::{null, null_mut},
    sync::OnceLock,
};

use windows_sys::Win32::{
    Foundation::{FILETIME, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0},
    Globalization::{CSTR_EQUAL, CSTR_GREATER_THAN, CSTR_LESS_THAN, CompareStringOrdinal},
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation,
            QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
        },
        Threading::{
            CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
            DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess,
            GetProcessTimes, INFINITE, InitializeProcThreadAttributeList,
            LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcess, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            PROC_THREAD_ATTRIBUTE_JOB_LIST, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW,
            TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
        },
    },
};

use super::SpawnSpec;

#[path = "windows/packaged.rs"]
mod packaged;
pub use packaged::handle_packaged_launch;

static ROOT_JOB: OnceLock<Result<OwnedHandle, i32>> = OnceLock::new();

pub(super) struct Tree(OwnedHandle);

impl Tree {
    pub(super) fn terminate(&self) -> io::Result<()> {
        checked(unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) })
    }

    /// The job's processes with their creation times, so a reused id is a different process.
    /// The list grows to the job's size, up to the 8,192 processes tracked on Unix.
    pub(super) fn members(&self, _leader: u32) -> io::Result<Vec<(u32, u64)>> {
        const LIMIT: usize = 8192;
        const ERROR_MORE_DATA: i32 = 234;
        let header = size_of::<JOBOBJECT_BASIC_PROCESS_ID_LIST>() - size_of::<usize>();
        let mut capacity = 64;
        loop {
            let mut buffer = vec![0usize; header.div_ceil(size_of::<usize>()) + capacity];
            let queried = unsafe {
                QueryInformationJobObject(
                    self.0.as_raw_handle(),
                    JobObjectBasicProcessIdList,
                    buffer.as_mut_ptr().cast(),
                    (buffer.len() * size_of::<usize>()) as u32,
                    null_mut(),
                )
            };
            let list = unsafe { &*buffer.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>() };
            if queried == 0 {
                let error = io::Error::last_os_error();
                let assigned = list.NumberOfAssignedProcesses as usize;
                if error.raw_os_error() == Some(ERROR_MORE_DATA) && capacity < LIMIT {
                    capacity = assigned.max(capacity * 2).min(LIMIT);
                    continue;
                }
                return Err(error);
            }
            let count = (list.NumberOfProcessIdsInList as usize).min(capacity);
            let ids = unsafe { std::slice::from_raw_parts(list.ProcessIdList.as_ptr(), count) };
            return Ok(ids
                .iter()
                .filter_map(|&pid| {
                    let pid = pid as u32;
                    // Job membership can briefly outlive process termination. An access
                    // failure is not evidence of exit, so keep unknown identities.
                    live_start(pid).unwrap_or(Some(0)).map(|time| (pid, time))
                })
                .collect());
        }
    }
}

fn open_process(pid: u32) -> io::Result<OwnedHandle> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(process) })
}

pub(super) fn live_start(pid: u32) -> io::Result<Option<u64>> {
    let process = match open_process(pid) {
        Err(e) if e.raw_os_error() == Some(87) => return Ok(None), // ERROR_INVALID_PARAMETER: PID no longer exists
        other => other?,
    };
    let mut created = FILETIME::default();
    let mut exited = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    checked(unsafe {
        GetProcessTimes(
            process.as_raw_handle(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    })?;
    if exited.dwHighDateTime != 0 || exited.dwLowDateTime != 0 {
        return Ok(None);
    }
    Ok(Some(
        (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime),
    ))
}

pub(super) fn launch(pid: u32, birth: u64) -> Option<(String, i64)> {
    let path = image_path(pid)?;
    if live_start(pid).ok()?? != birth {
        return None;
    }
    let ms = (birth / 10_000).checked_sub(11_644_473_600_000)?;
    Some((
        path.file_stem()?.to_str()?.to_ascii_lowercase(),
        ms.try_into().ok()?,
    ))
}

pub(super) fn image_path(pid: u32) -> Option<std::path::PathBuf> {
    let handle = open_process(pid).ok()?;
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    checked(unsafe {
        QueryFullProcessImageNameW(handle.as_raw_handle(), 0, path.as_mut_ptr(), &mut len)
    })
    .ok()?;
    Some(OsString::from_wide(&path[..len as usize]).into())
}

// Only the bundled host next to a live Codex executable in this job is
// infrastructure. Its children (shells, servers, etc.) are counted independently.
fn bundled_hosts(paths: &[(u32, std::path::PathBuf)]) -> std::collections::HashSet<u32> {
    let directories: std::collections::HashSet<_> = paths
        .iter()
        .filter(|(_, p)| {
            p.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("codex.exe"))
        })
        .filter_map(|(_, p)| p.parent())
        .collect();
    paths
        .iter()
        .filter(|(_, p)| {
            p.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("codex-code-mode-host.exe"))
                && p.parent().is_some_and(|dir| directories.contains(dir))
        })
        .map(|(pid, _)| *pid)
        .collect()
}

pub(super) fn exclude_codex_hosts(leader: u32, members: &mut Vec<super::ProcessIdentity>) {
    let paths: Vec<_> = std::iter::once(leader)
        .chain(members.iter().map(|m| m.0))
        .filter_map(|pid| image_path(pid).map(|path| (pid, path)))
        .collect();
    let hosts = bundled_hosts(&paths);
    members.retain(|(pid, _)| !hosts.contains(pid));
}

#[test]
fn only_bundled_codex_hosts_are_exempt() {
    let paths = [
        (1, "C:/vendor/bin/codex.exe".into()),
        (2, "C:/vendor/bin/codex-code-mode-host.exe".into()),
        (3, "C:/work/codex-code-mode-host.exe".into()),
        (4, "C:/vendor/bin/node.exe".into()),
        (5, "C:/vendor/bin/pwsh.exe".into()),
    ];
    assert_eq!(bundled_hosts(&paths), std::collections::HashSet::from([2]));
    assert!(bundled_hosts(&paths[1..]).is_empty());
}

pub(super) struct Spawned<Wait> {
    pub pid: u32,
    pub tree: Tree,
    pub stdin: tokio::fs::File,
    pub stdout: tokio::fs::File,
    pub stderr: tokio::fs::File,
    pub wait: Wait,
}

pub(super) fn spawn(
    spec: SpawnSpec,
    isolated: bool,
) -> io::Result<Spawned<impl Future<Output = io::Result<ExitStatus>>>> {
    let job = create_job()?;
    let (child_stdin, mut stdin) = io::pipe()?;
    let (mut stdout, child_stdout) = io::pipe()?;
    let (stderr, child_stderr) = io::pipe()?;
    let (pid, process) = if !isolated && packaged::is_packaged(&spec.program) {
        packaged::launch(
            spec,
            &job,
            child_stdin,
            child_stdout,
            child_stderr,
            &mut stdin,
            &mut stdout,
        )?
    } else {
        let handles = [
            child_stdin.as_raw_handle(),
            child_stdout.as_raw_handle(),
            child_stderr.as_raw_handle(),
        ];
        let (pid, process, _thread) = create(spec, handles, Some(&job), isolated)?;
        (pid, process)
    };
    Ok(Spawned {
        pid,
        tree: Tree(job),
        stdin: tokio::fs::File::from_std(File::from(OwnedHandle::from(stdin))),
        stdout: tokio::fs::File::from_std(File::from(OwnedHandle::from(stdout))),
        stderr: tokio::fs::File::from_std(File::from(OwnedHandle::from(stderr))),
        wait: wait_for_exit(process),
    })
}

fn create(
    spec: SpawnSpec,
    handles: [HANDLE; 3],
    job: Option<&OwnedHandle>,
    isolated: bool,
) -> io::Result<(u32, OwnedHandle, OwnedHandle)> {
    let root = ROOT_JOB
        .get_or_init(|| create_job().map_err(|error| error.raw_os_error().unwrap()))
        .as_ref()
        .map_err(|code| io::Error::from_raw_os_error(*code))?;
    let (application, mut command) = launch_command(&spec)?;
    let cwd = spec
        .cwd
        .map(|path| terminated(path.as_os_str()))
        .transpose()?;
    let env = environment(spec.env.into_iter().collect(), isolated)?;
    let jobs = job.map(|job| [root.as_raw_handle(), job.as_raw_handle()]);
    let mut attrs = inherit_handles(&handles, jobs.as_ref())?;
    let startup = startup_info(handles, &mut attrs);
    let mut info = PROCESS_INFORMATION::default();
    let flags = EXTENDED_STARTUPINFO_PRESENT
        | CREATE_NO_WINDOW
        | CREATE_UNICODE_ENVIRONMENT
        | if job.is_none() { CREATE_SUSPENDED } else { 0 };
    checked(unsafe {
        CreateProcessW(
            application.as_ref().map_or(null(), |app| app.as_ptr()),
            command.as_mut_ptr(),
            null(),
            null(),
            1,
            flags,
            env.as_ref().map_or(null(), |env| env.as_ptr().cast()),
            cwd.as_ref().map_or(null(), |cwd| cwd.as_ptr()),
            &startup.StartupInfo,
            &mut info,
        )
    })?;
    let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
    let thread = unsafe { OwnedHandle::from_raw_handle(info.hThread) };
    Ok((info.dwProcessId, process, thread))
}

fn launch_command(spec: &SpawnSpec) -> io::Result<(Option<Vec<u16>>, Vec<u16>)> {
    Ok(if is_batch_script(spec.program.as_ref()) {
        let comspec = resolve_comspec();
        (
            Some(terminated(&comspec)?),
            batch_command_line(&comspec, spec.program.as_os_str(), &spec.args)?,
        )
    } else {
        (None, command_line(spec.program.as_os_str(), &spec.args)?)
    })
}

fn inherit_handles(handles: &[HANDLE; 3], jobs: Option<&[HANDLE; 2]>) -> io::Result<Attributes> {
    let mut attrs = Attributes::new()?;
    for &handle in handles {
        checked(unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) })?;
    }
    attrs.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, handles)?;
    if let Some(jobs) = jobs {
        attrs.set(PROC_THREAD_ATTRIBUTE_JOB_LIST, jobs)?;
    }
    Ok(attrs)
}

fn startup_info(handles: [HANDLE; 3], attrs: &mut Attributes) -> STARTUPINFOEXW {
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    [
        startup.StartupInfo.hStdInput,
        startup.StartupInfo.hStdOutput,
        startup.StartupInfo.hStdError,
    ] = handles;
    startup.lpAttributeList = attrs.as_ptr();
    startup
}

fn checked(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn create_job() -> io::Result<OwnedHandle> {
    let job = unsafe { CreateJobObjectW(null(), null()) };
    if job.is_null() {
        return Err(io::Error::last_os_error());
    }
    let job = unsafe { OwnedHandle::from_raw_handle(job) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    checked(unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of_val(&limits) as u32,
        )
    })?;
    Ok(job)
}

/// One Windows thread-pool wait per handle. The callback only publishes a permit;
/// no Tokio blocking worker is occupied for the lifetime of an idle provider.
struct ExitWait {
    registration: windows_sys::Win32::System::Threading::PTP_WAIT,
    ready: Box<tokio::sync::Notify>,
    process: OwnedHandle,
}

impl Drop for ExitWait {
    fn drop(&mut self) {
        use windows_sys::Win32::System::Threading::{
            CloseThreadpoolWait, SetThreadpoolWait, WaitForThreadpoolWaitCallbacks,
        };
        // Disarm before joining the callback. Both its context and the watched handle
        // remain live until this completes, including when the async task is cancelled.
        unsafe {
            SetThreadpoolWait(self.registration, null_mut(), null());
            WaitForThreadpoolWaitCallbacks(self.registration, 1);
            CloseThreadpoolWait(self.registration);
        }
    }
}

async fn wait_for_exit(process: OwnedHandle) -> io::Result<ExitStatus> {
    use windows_sys::Win32::System::Threading::{CreateThreadpoolWait, SetThreadpoolWait};
    unsafe extern "system" fn wake(_: isize, context: *mut std::ffi::c_void, _: isize, _: u32) {
        unsafe { &*context.cast::<tokio::sync::Notify>() }.notify_one();
    }
    let ready = Box::new(tokio::sync::Notify::new());
    let registration = unsafe {
        CreateThreadpoolWait(
            Some(wake),
            std::ptr::from_ref(&*ready).cast_mut().cast(),
            null(),
        )
    };
    if registration == 0 {
        return tokio::task::spawn_blocking(move || {
            if unsafe { WaitForSingleObject(process.as_raw_handle(), INFINITE) } != WAIT_OBJECT_0 {
                return Err(io::Error::last_os_error());
            }
            exit_status(&process)
        })
        .await
        .map_err(io::Error::other)?;
    }
    let wait = ExitWait {
        registration,
        ready,
        process,
    };
    unsafe { SetThreadpoolWait(registration, wait.process.as_raw_handle(), null()) };
    wait.ready.notified().await;
    exit_status(&wait.process)
}

fn exit_status(process: &OwnedHandle) -> io::Result<ExitStatus> {
    let mut code = 0;
    checked(unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) })?;
    Ok(ExitStatus::from_raw(code))
}

struct Attributes(Vec<usize>);

impl Attributes {
    fn new() -> io::Result<Self> {
        let mut bytes = 0;
        unsafe { InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut bytes) };
        let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        checked(unsafe {
            InitializeProcThreadAttributeList(storage.as_mut_ptr().cast(), 2, 0, &mut bytes)
        })?;
        Ok(Self(storage))
    }

    fn as_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }

    fn set(&mut self, attribute: u32, handles: &[HANDLE]) -> io::Result<()> {
        checked(unsafe {
            UpdateProcThreadAttribute(
                self.as_ptr(),
                0,
                attribute as usize,
                handles.as_ptr().cast(),
                size_of_val(handles),
                null_mut(),
                null(),
            )
        })
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.as_ptr()) };
    }
}

fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let value = value.encode_wide().collect::<Vec<_>>();
    if value.contains(&0) {
        Err(io::Error::new(io::ErrorKind::InvalidInput, "embedded NUL"))
    } else {
        Ok(value)
    }
}

fn terminated(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut value = wide(value)?;
    value.push(0);
    Ok(value)
}

fn is_batch_script(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
}

fn resolve_comspec() -> OsString {
    env::var_os("ComSpec")
        .filter(|value| {
            !value.is_empty() && Path::new(value).is_absolute() && Path::new(value).is_file()
        })
        .unwrap_or_else(|| OsString::from(r"C:\Windows\System32\cmd.exe"))
}

fn batch_command_line(comspec: &OsStr, program: &OsStr, args: &[OsString]) -> io::Result<Vec<u16>> {
    let mut inner = Vec::new();
    push_batch_quoted(&mut inner, program, false)?;
    for arg in args {
        inner.push(b' ' as u16);
        push_batch_quoted(&mut inner, arg, true)?;
    }

    let mut command = Vec::new();
    push_crt_quoted(&mut command, comspec, false)?;
    for unit in wide(OsStr::new(" /D /V:OFF /S /C "))? {
        command.push(unit);
    }
    command.push(b'"' as u16);
    command.extend(inner);
    command.push(b'"' as u16);
    command.push(0);
    Ok(command)
}

// `cmd.exe /S /C` still interprets `"`, `%`, and `!` even inside double quotes,
// so reject metacharacters that could break out of quoting or expand env vars.
fn push_batch_quoted(out: &mut Vec<u16>, value: &OsStr, allow_empty: bool) -> io::Result<()> {
    const QUOTE: u16 = b'"' as u16;
    const SLASH: u16 = b'\\' as u16;
    const PERCENT: u16 = b'%' as u16;
    const BANG: u16 = b'!' as u16;
    let units = wide(value)?;
    if (!allow_empty && units.is_empty())
        || units.contains(&QUOTE)
        || units.contains(&PERCENT)
        || units.contains(&BANG)
        || units.contains(&(b'\r' as u16))
        || units.contains(&(b'\n' as u16))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid batch command argument",
        ));
    }
    let trailing_slashes = units
        .iter()
        .rev()
        .take_while(|&&unit| unit == SLASH)
        .count();
    out.push(QUOTE);
    out.extend(units);
    out.extend(std::iter::repeat_n(SLASH, trailing_slashes));
    out.push(QUOTE);
    Ok(())
}

fn push_crt_quoted(out: &mut Vec<u16>, value: &OsStr, allow_empty: bool) -> io::Result<()> {
    const QUOTE: u16 = b'"' as u16;
    const SLASH: u16 = b'\\' as u16;
    let units = wide(value)?;
    if (!allow_empty && units.is_empty())
        || units.contains(&(b'\r' as u16))
        || units.contains(&(b'\n' as u16))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid command argument",
        ));
    }
    if !allow_empty && units.contains(&QUOTE) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid executable path",
        ));
    }
    out.push(QUOTE);
    let mut slashes = 0;
    for unit in units {
        if unit == SLASH {
            slashes += 1;
        } else {
            let count = if unit == QUOTE {
                slashes * 2 + 1
            } else {
                slashes
            };
            out.extend(std::iter::repeat_n(SLASH, count));
            out.push(unit);
            slashes = 0;
        }
    }
    out.extend(std::iter::repeat_n(SLASH, slashes * 2));
    out.push(QUOTE);
    Ok(())
}

fn command_line(program: &OsStr, args: &[OsString]) -> io::Result<Vec<u16>> {
    const QUOTE: u16 = b'"' as u16;
    const SLASH: u16 = b'\\' as u16;
    let program = wide(program)?;
    if program.is_empty() || program.contains(&QUOTE) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid executable path",
        ));
    }
    let mut command = vec![QUOTE];
    command.extend(program);
    command.push(QUOTE);
    for arg in args {
        command.extend([b' ' as u16, QUOTE]);
        let mut slashes = 0;
        for unit in wide(arg)? {
            if unit == SLASH {
                slashes += 1;
            } else {
                let count = if unit == QUOTE {
                    slashes * 2 + 1
                } else {
                    slashes
                };
                command.extend(std::iter::repeat_n(SLASH, count));
                command.push(unit);
                slashes = 0;
            }
        }
        command.extend(std::iter::repeat_n(SLASH, slashes * 2));
        command.push(QUOTE);
    }
    command.push(0);
    Ok(command)
}

fn environment(
    overrides: Vec<(OsString, OsString)>,
    isolated: bool,
) -> io::Result<Option<Vec<u16>>> {
    if !isolated && overrides.is_empty() {
        return Ok(None);
    }
    let mut vars = std::env::vars_os()
        .filter(|_| !isolated)
        .map(|(name, value)| Ok((wide(&name)?, wide(&value)?)))
        .collect::<io::Result<Vec<_>>>()?;
    for (name, value) in overrides {
        let name = wide(&name)?;
        if name.is_empty() || name.contains(&(b'=' as u16)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid environment key",
            ));
        }
        vars.retain(|(key, _)| compare_keys(key, &name) != Ordering::Equal);
        vars.push((name, wide(&value)?));
    }
    vars.sort_by(|(left, _), (right, _)| compare_keys(left, right));
    let mut block = Vec::new();
    for (key, value) in vars {
        block.extend(key);
        block.push(b'=' as u16);
        block.extend(value);
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Ok(Some(block))
}

fn compare_keys(left: &[u16], right: &[u16]) -> Ordering {
    match unsafe {
        CompareStringOrdinal(
            left.as_ptr(),
            left.len() as i32,
            right.as_ptr(),
            right.len() as i32,
            1,
        )
    } {
        CSTR_LESS_THAN => Ordering::Less,
        CSTR_EQUAL => Ordering::Equal,
        CSTR_GREATER_THAN => Ordering::Greater,
        _ => left.cmp(right),
    }
}
