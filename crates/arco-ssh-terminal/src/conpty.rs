use std::{
    ffi::OsString,
    io::{self, PipeReader, PipeWriter},
    mem::{size_of, size_of_val},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};

use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
    System::{
        Console::{COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole},
        JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject, TerminateJobObject,
        },
        SystemInformation::{GetSystemDirectoryW, OSVERSIONINFOW},
        Threading::{
            CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
            EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, GetProcessId, INFINITE,
            InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
            PROC_THREAD_ATTRIBUTE_JOB_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
            PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute,
            WaitForSingleObject,
        },
    },
};

use crate::{Askpass, Size};

pub(crate) struct Console(HPCON);

impl Console {
    pub(crate) fn new(size: Size) -> io::Result<(Self, PipeReader, PipeWriter)> {
        let (input, writer) = io::pipe()?;
        let (reader, output) = io::pipe()?;
        let mut console = 0;
        check_hresult(unsafe {
            CreatePseudoConsole(
                coord(size),
                input.as_raw_handle(),
                output.as_raw_handle(),
                0,
                &mut console,
            )
        })?;
        Ok((Self(console), reader, writer))
    }

    pub(crate) fn resize(&self, size: Size) -> io::Result<()> {
        check_hresult(unsafe { ResizePseudoConsole(self.0, coord(size)) })
    }

    pub(crate) fn spawn(
        &self,
        program: &Path,
        args: &[&str],
        job: &Job,
        askpass: Option<&Askpass>,
    ) -> io::Result<OwnedHandle> {
        let exe: Vec<u16> = program.as_os_str().encode_wide().chain([0]).collect();
        let mut command = Vec::new();
        command.push(b'"' as u16);
        command.extend(&exe[..exe.len() - 1]);
        command.push(b'"' as u16);
        for arg in args {
            append_argument(&mut command, arg)?;
        }
        command.push(0);

        let jobs = [job.0.as_raw_handle()];
        let mut attrs = Attributes::new()?;
        attrs.set(
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
            self.0 as _,
            size_of::<HPCON>(),
        )?;
        attrs.set(
            PROC_THREAD_ATTRIBUTE_JOB_LIST,
            jobs.as_ptr().cast(),
            size_of_val(&jobs),
        )?;

        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        // Null standard handles let ConPTY set them even when Arco's own output is redirected.
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.lpAttributeList = attrs.as_ptr();
        let mut info = PROCESS_INFORMATION::default();
        let mut flags = EXTENDED_STARTUPINFO_PRESENT;
        let environment = askpass.map_or(null(), |askpass| {
            flags |= CREATE_UNICODE_ENVIRONMENT;
            askpass.environment().as_ptr().cast()
        });
        checked(unsafe {
            CreateProcessW(
                exe.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                0,
                flags,
                environment,
                null(),
                &startup.StartupInfo,
                &mut info,
            )
        })?;
        drop(unsafe { OwnedHandle::from_raw_handle(info.hThread) });
        Ok(unsafe { OwnedHandle::from_raw_handle(info.hProcess) })
    }
}

pub(crate) fn append_argument(command: &mut Vec<u16>, arg: &str) -> io::Result<()> {
    if arg.contains(['\0', '"']) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid terminal process argument",
        ));
    }
    command.push(b' ' as u16);
    let quoted = arg.is_empty() || arg.bytes().any(|b| b.is_ascii_whitespace());
    if quoted {
        command.push(b'"' as u16);
    }
    command.extend(arg.encode_utf16());
    if quoted {
        // The Windows parser consumes half the backslashes before a closing quote.
        let trailing = arg.bytes().rev().take_while(|&b| b == b'\\').count();
        command.extend(std::iter::repeat_n(b'\\' as u16, trailing));
        command.push(b'"' as u16);
    }
    Ok(())
}

impl Drop for Console {
    fn drop(&mut self) {
        let conhost = unclosed_conhost(self.0);
        // The output reader remains live while older Windows versions flush on close.
        unsafe { ClosePseudoConsole(self.0) };
        if let Some(process) = conhost {
            unsafe { CloseHandle(process) };
        }
    }
}

// Before Windows 11 24H2 (build 26100), ClosePseudoConsole leaves its conhost process handle
// open, leaking one handle per terminal: https://github.com/microsoft/terminal/issues/17903.
// Those builds store it as the third field of HPCON (write pipe, ConDrv reference, process).
fn unclosed_conhost(console: HPCON) -> Option<HANDLE> {
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    if unsafe { RtlGetVersion(&mut version) } != 0 || version.dwBuildNumber >= 26_100 {
        return None;
    }
    let process = unsafe { *(console as *const HANDLE).add(2) };
    (unsafe { GetProcessId(process) } != 0).then_some(process)
}

pub(crate) struct Job(OwnedHandle);

impl Job {
    pub(crate) fn new() -> io::Result<Self> {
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
        Ok(Self(job))
    }

    pub(crate) fn terminate(&self) {
        // Closing the last job handle also terminates any remaining processes.
        unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) };
    }
}

pub(crate) fn wait(process: OwnedHandle) -> io::Result<u32> {
    let process = process.as_raw_handle();
    if unsafe { WaitForSingleObject(process, INFINITE) } != WAIT_OBJECT_0 {
        return Err(io::Error::last_os_error());
    }
    let mut code = 0;
    checked(unsafe { GetExitCodeProcess(process, &mut code) })?;
    Ok(code)
}

pub(crate) fn system_directory() -> io::Result<PathBuf> {
    let mut buffer = [0; 260];
    let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if len == 0 || len >= buffer.len() {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(OsString::from_wide(&buffer[..len])))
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

    fn set(
        &mut self,
        attribute: u32,
        value: *const std::ffi::c_void,
        size: usize,
    ) -> io::Result<()> {
        checked(unsafe {
            UpdateProcThreadAttribute(
                self.as_ptr(),
                0,
                attribute as usize,
                value,
                size,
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

fn coord(size: Size) -> COORD {
    COORD {
        X: size.cols() as i16,
        Y: size.rows() as i16,
    }
}

fn checked(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn check_hresult(result: i32) -> io::Result<()> {
    if result >= 0 {
        return Ok(());
    }
    let code = result as u32;
    if code >> 16 == 0x8007 {
        return Err(io::Error::from_raw_os_error((code & 0xffff) as i32));
    }
    Err(io::Error::other(format!(
        "Windows pseudoconsole error 0x{code:08x}"
    )))
}
