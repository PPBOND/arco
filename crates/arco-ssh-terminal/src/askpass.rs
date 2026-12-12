use std::{
    env,
    ffi::{OsStr, OsString},
    fs::{File, OpenOptions},
    io::{self, Write},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::Path,
    process::{Command, Stdio},
    ptr::{null, null_mut},
    sync::atomic::{AtomicU64, Ordering},
};

use windows_sys::Win32::{
    Foundation::{GetLastError, ERROR_ALREADY_EXISTS, ERROR_NOT_FOUND, HANDLE, WAIT_OBJECT_0},
    Security::Credentials::{
        CredDeleteW, CredEnumerateW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST,
        CRED_PERSIST_LOCAL_MACHINE, CRED_PERSIST_SESSION, CRED_TYPE_GENERIC,
    },
    System::{
        Console::{
            AttachConsole, FreeConsole, GetConsoleMode, ReadConsoleW, SetConsoleCtrlHandler,
            SetConsoleMode, WriteConsoleW, ATTACH_PARENT_PROCESS, ENABLE_ECHO_INPUT,
            ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT,
        },
        Threading::{CreateEventW, OpenEventW, WaitForSingleObject, CREATE_NO_WINDOW},
    },
};
use zeroize::{Zeroize, Zeroizing};

pub(crate) const SESSION: &str = "ARCO_SSH_ASKPASS";
const EXPECTED: &str = "ARCO_SSH_LOGIN";
const CREDENTIAL: &str = "ARCO_SSH_CREDENTIAL";
const REMEMBER: &str = "ARCO_SSH_REMEMBER";
const MAX_PASSWORD: usize = 1023;
const MAX_LINE: usize = 4096;
static NEXT_SESSION: AtomicU64 = AtomicU64::new(0);

/// Answers the destination's password prompt once with the typed or remembered password.
/// Every other prompt, and a retry after a rejected password, is asked in the SSH terminal.
pub(crate) struct Askpass {
    environment: Vec<u16>,
    /// Auto-reset event, signaled once: the first destination prompt uses the stored password.
    _ticket: OwnedHandle,
    /// A password typed for this connection only; removed once the session is over.
    once: Option<String>,
}

impl Drop for Askpass {
    fn drop(&mut self) {
        if let Some(key) = &self.once {
            delete_password(key);
        }
    }
}

impl Askpass {
    /// `None` when Arco has no password to give, so ssh asks in the terminal by itself.
    pub(crate) fn new(
        ssh: &Path,
        args: &[&str],
        remember: bool,
        password: Option<Zeroizing<String>>,
    ) -> io::Result<Option<Self>> {
        if !remember && password.is_none() {
            return Ok(None);
        }
        Self::with_login(ssh_login(ssh, args)?, remember, password).map(Some)
    }

    pub(crate) fn with_login(
        login: Login,
        remember: bool,
        password: Option<Zeroizing<String>>,
    ) -> io::Result<Self> {
        let serial = format!(
            "{}.{}",
            std::process::id(),
            NEXT_SESSION.fetch_add(1, Ordering::Relaxed)
        );
        let name = format!("Local\\Arco.Ssh.{serial}");
        let ticket = create_ticket(&name)?;
        let credential = if remember {
            login.credential
        } else {
            format!("Arco SSH/once/{serial}")
        };
        if let Some(password) = password {
            if !valid_password(&password) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "The SSH password is too long or contains a line break",
                ));
            }
            let persist = if remember {
                CRED_PERSIST_LOCAL_MACHINE
            } else {
                CRED_PERSIST_SESSION
            };
            if !write_password(&credential, &login.name, &password, persist) {
                return Err(io::Error::last_os_error());
            }
        }
        let executable = env::current_exe()?;
        let mut settings = vec![
            ("SSH_ASKPASS", executable.into_os_string()),
            ("SSH_ASKPASS_REQUIRE", "force".into()),
            (SESSION, name.into()),
            (EXPECTED, login.prompt.into()),
            (CREDENTIAL, OsString::from(&credential)),
        ];
        if remember {
            settings.push((REMEMBER, "1".into()));
        }
        Ok(Self {
            environment: environment(settings),
            _ticket: ticket,
            once: (!remember).then_some(credential),
        })
    }

    pub(crate) fn environment(&self) -> &[u16] {
        &self.environment
    }
}

fn create_ticket(name: &str) -> io::Result<OwnedHandle> {
    let handle = unsafe { CreateEventW(null(), 0, 1, wide(name).as_ptr()) };
    let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    if existed {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "SSH sign-in ticket already exists",
        ));
    }
    Ok(handle)
}

/// Consumes the ticket; true only for the first caller.
fn take_ticket(name: &str) -> bool {
    const SYNCHRONIZE: u32 = 0x0010_0000;
    let handle = unsafe { OpenEventW(SYNCHRONIZE, 0, wide(name).as_ptr()) };
    if handle.is_null() {
        return false;
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) == WAIT_OBJECT_0 }
}

pub(crate) struct Login {
    pub(crate) name: String,
    pub(crate) prompt: String,
    pub(crate) credential: String,
}

fn ssh_login(ssh: &Path, args: &[&str]) -> io::Result<Login> {
    let output = Command::new(ssh)
        .arg("-G")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Unable to resolve SSH login settings",
        )
    };
    if !output.status.success() {
        return Err(invalid());
    }
    let config = String::from_utf8_lossy(&output.stdout);
    let value = |key: &str| {
        config.lines().find_map(|line| {
            let (name, value) = line.split_once(' ')?;
            (name == key && !value.is_empty() && !value.chars().any(char::is_control))
                .then_some(value)
        })
    };
    let user = value("user").ok_or_else(invalid)?;
    let host = value("hostname").ok_or_else(invalid)?;
    let port = value("port")
        .and_then(|port| port.parse::<u16>().ok())
        .ok_or_else(invalid)?;
    let target = args.last().ok_or_else(invalid)?;
    Ok(Login {
        name: format!("{user}@{host}"),
        prompt: format!("{user}@{host}'s password: "),
        credential: format!("Arco SSH/{target}/{user}@[{host}]:{port}"),
    })
}

fn environment(settings: Vec<(&str, OsString)>) -> Vec<u16> {
    let replaced = |key: &OsStr| {
        let key = key.as_encoded_bytes();
        settings
            .iter()
            .any(|(name, _)| key.eq_ignore_ascii_case(name.as_bytes()))
            || [REMEMBER, "SSH_ASKPASS_PROMPT"]
                .iter()
                .any(|name| key.eq_ignore_ascii_case(name.as_bytes()))
    };
    let mut vars: Vec<_> = env::vars_os().filter(|(key, _)| !replaced(key)).collect();
    vars.extend(settings.into_iter().map(|(key, value)| (key.into(), value)));
    vars.sort_by_cached_key(|(key, _)| key.to_string_lossy().to_uppercase());
    let mut block = Vec::new();
    for (key, value) in vars {
        block.extend(
            key.encode_wide()
                .chain([b'=' as u16])
                .chain(value.encode_wide())
                .chain([0]),
        );
    }
    block.push(0);
    block
}

pub fn handle_askpass() -> Option<i32> {
    let session = env::var(SESSION).ok()?;
    let mut args = env::args_os().skip(1);
    let prompt = args.next()?;
    if args.next().is_some() {
        return None;
    }
    let hint = env::var("SSH_ASKPASS_PROMPT").ok();
    Some(respond(
        &session,
        &prompt.to_string_lossy(),
        hint.as_deref(),
    ))
}

pub(crate) fn respond(session: &str, prompt: &str, hint: Option<&str>) -> i32 {
    let answer = match askpass_hint(prompt, hint) {
        Some("none") => {
            if let Some(terminal) = Terminal::attach() {
                terminal.write(prompt);
                terminal.write("\n");
            }
            return 0;
        }
        Some("confirm") => Terminal::attach().and_then(|terminal| terminal.read_line(prompt, true)),
        _ => password_answer(session, prompt),
    };
    let Some(answer) = answer else { return 1 };
    let mut stdout = io::stdout().lock();
    let result = writeln!(stdout, "{}", *answer).and_then(|()| stdout.flush());
    i32::from(result.is_err())
}

fn askpass_hint<'a>(prompt: &str, hint: Option<&'a str>) -> Option<&'a str> {
    // Windows OpenSSH can inherit the previous host-key confirmation hint.
    let password = prompt
        .trim_end()
        .to_ascii_lowercase()
        .ends_with("password:");
    if password || prompt.starts_with("Enter passphrase for key ") {
        return None;
    }
    hint
}

fn password_answer(session: &str, prompt: &str) -> Option<Zeroizing<String>> {
    let expected = env::var(EXPECTED).ok();
    let login = expected
        .as_deref()
        .and_then(|expected| destination_login(expected, prompt));
    let key = login.and_then(|_| env::var(CREDENTIAL).ok());
    let remember = env::var_os(REMEMBER).is_some();
    if let (Some(login), Some(key)) = (login, &key) {
        if take_ticket(session) {
            let saved = read_password(key, login);
            if !remember {
                delete_password(key);
            }
            if saved.is_some() {
                return saved;
            }
        }
    }
    let terminal = Terminal::attach()?;
    let password = terminal
        .read_line(prompt, false)
        .filter(|password| valid_password(password))?;
    if let (true, Some(login), Some(key)) = (remember, login, &key) {
        if !write_password(key, login, &password, CRED_PERSIST_LOCAL_MACHINE) {
            terminal.write("Arco could not save this password in Windows Credential Manager.\n");
        }
    }
    Some(password)
}

/// The account when the prompt is the destination's password prompt, in either the
/// `password` form or the keyboard-interactive form "(user@host) Password: ".
fn destination_login<'a>(expected: &'a str, prompt: &str) -> Option<&'a str> {
    let login = expected.strip_suffix("'s password: ")?;
    let interactive = prompt
        .strip_prefix('(')
        .and_then(|rest| rest.strip_prefix(login))
        .and_then(|rest| rest.strip_prefix(") "))
        .is_some_and(|text| text.trim_end().eq_ignore_ascii_case("password:"));
    (prompt == expected || interactive).then_some(login)
}

/// The console ssh runs in, so prompts appear in the SSH terminal just like ssh's own.
struct Terminal {
    input: File,
    output: File,
}

impl Terminal {
    fn attach() -> Option<Self> {
        unsafe {
            FreeConsole();
            if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
                return None;
            }
            // Ctrl+C reaches ssh; ignoring it here lets the console mode be restored.
            SetConsoleCtrlHandler(None, 1);
        }
        let open = |name| OpenOptions::new().read(true).write(true).open(name).ok();
        Some(Self {
            input: open("CONIN$")?,
            output: open("CONOUT$")?,
        })
    }

    fn write(&self, text: &str) {
        let text: Vec<u16> = text
            .replace("\r\n", "\n")
            .replace('\n', "\r\n")
            .encode_utf16()
            .collect();
        let mut written = 0;
        unsafe {
            WriteConsoleW(
                self.output.as_raw_handle(),
                text.as_ptr().cast(),
                text.len() as u32,
                &mut written,
                null(),
            );
        }
    }

    fn read_line(&self, prompt: &str, echo: bool) -> Option<Zeroizing<String>> {
        let input = self.input.as_raw_handle();
        let mut mode = 0;
        if unsafe { GetConsoleMode(input, &mut mode) } == 0 {
            return None;
        }
        let echo_mode = if echo { ENABLE_ECHO_INPUT } else { 0 };
        unsafe {
            SetConsoleMode(
                input,
                ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT | echo_mode,
            )
        };
        self.write(prompt);
        let line = read_console_line(input);
        unsafe { SetConsoleMode(input, mode) };
        if !echo {
            self.write("\n");
        }
        line
    }
}

fn read_console_line(input: HANDLE) -> Option<Zeroizing<String>> {
    let mut chunk = Zeroizing::new([0u16; 256]);
    let mut line = Zeroizing::new(Vec::with_capacity(MAX_LINE + chunk.len()));
    let mut overflow = false;
    loop {
        let mut read = 0;
        let ok = unsafe {
            ReadConsoleW(
                input,
                chunk.as_mut_ptr().cast(),
                chunk.len() as u32,
                &mut read,
                null(),
            )
        };
        if ok == 0 || read == 0 {
            return None;
        }
        let part = &chunk[..read as usize];
        let end = part.iter().position(|&unit| unit == u16::from(b'\n'));
        let part = &part[..end.unwrap_or(part.len())];
        overflow |= line.len() + part.len() > MAX_LINE;
        if !overflow {
            line.extend_from_slice(part);
        }
        if end.is_some() {
            break;
        }
    }
    if overflow {
        return None;
    }
    if line.last() == Some(&u16::from(b'\r')) {
        line.pop();
    }
    String::from_utf16(&line).ok().map(Zeroizing::new)
}

fn valid_password(password: &str) -> bool {
    password.len() <= MAX_PASSWORD && !password.contains(['\r', '\n', '\0'])
}

fn read_password(key: &str, login: &str) -> Option<Zeroizing<String>> {
    let mut record = null_mut();
    if unsafe { CredReadW(wide(key).as_ptr(), CRED_TYPE_GENERIC, 0, &mut record) } == 0 {
        return None;
    }
    let value = unsafe {
        let record = &*record;
        let size = record.CredentialBlobSize as usize;
        let same_login = !record.UserName.is_null()
            && login
                .encode_utf16()
                .chain([0])
                .enumerate()
                .all(|(index, unit)| record.UserName.add(index).read() == unit);
        if !same_login || size > MAX_PASSWORD || record.CredentialBlob.is_null() {
            None
        } else {
            let bytes = std::slice::from_raw_parts_mut(record.CredentialBlob, size);
            let result = std::str::from_utf8(bytes)
                .ok()
                .filter(|password| valid_password(password))
                .map(|password| Zeroizing::new(password.to_owned()));
            bytes.zeroize();
            result
        }
    };
    unsafe {
        CredFree(record.cast());
    }
    value
}

fn write_password(key: &str, login: &str, password: &str, persist: CRED_PERSIST) -> bool {
    let mut target = wide(key);
    let mut username = wide(login);
    let mut data = Zeroizing::new(password.as_bytes().to_vec());
    let record = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: target.as_mut_ptr(),
        UserName: username.as_mut_ptr(),
        CredentialBlob: data.as_mut_ptr(),
        CredentialBlobSize: data.len() as u32,
        Persist: persist,
        ..Default::default()
    };
    unsafe { CredWriteW(&record, 0) != 0 }
}

/// Deletes every password Arco remembered for this host entry, whatever user or port it used.
pub(crate) fn forget_passwords(target: &str) -> io::Result<()> {
    let filter = wide(format!("Arco SSH/{target}/*"));
    let mut count = 0;
    let mut records = null_mut();
    if unsafe { CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut records) } == 0 {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(code) if code as u32 == ERROR_NOT_FOUND => Ok(()),
            _ => Err(error),
        };
    }
    let mut result = Ok(());
    for &record in unsafe { std::slice::from_raw_parts(records, count as usize) } {
        let record = unsafe { &*record };
        if record.Type == CRED_TYPE_GENERIC
            && unsafe { CredDeleteW(record.TargetName, CRED_TYPE_GENERIC, 0) } == 0
        {
            result = Err(io::Error::last_os_error());
        }
    }
    unsafe { CredFree(records.cast()) };
    result
}

fn delete_password(key: &str) {
    unsafe {
        CredDeleteW(wide(key).as_ptr(), CRED_TYPE_GENERIC, 0);
    }
}

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_round_trip_in_windows_vault() {
        let key = format!("Arco Test/{}", std::process::id());
        let secret = "synthetic-test-口令";
        let written = write_password(&key, "unit-test", secret, CRED_PERSIST_SESSION);
        let result = read_password(&key, "unit-test").is_some_and(|value| &*value == secret);
        let different_login = read_password(&key, "Unit-test");
        let removed = unsafe { CredDeleteW(wide(&key).as_ptr(), CRED_TYPE_GENERIC, 0) } != 0;
        assert!(written && result && removed);
        assert!(different_login.is_none());
        assert!(read_password(&key, "unit-test").is_none());
    }

    #[test]
    fn forgetting_a_host_deletes_only_its_passwords() {
        let host = format!("arco-test-forget.{}", std::process::id());
        let mine = format!("Arco SSH/{host}/me@[h]:22");
        let other_user = format!("Arco SSH/{host}/you@[h]:2222");
        let neighbour = format!("Arco SSH/{host}x/me@[h]:22");
        for key in [&mine, &other_user, &neighbour] {
            assert!(write_password(
                key,
                "me@h",
                "synthetic",
                CRED_PERSIST_SESSION
            ));
        }
        forget_passwords(&host).unwrap();
        let left = read_password(&neighbour, "me@h").is_some();
        delete_password(&neighbour);
        assert!(read_password(&mine, "me@h").is_none());
        assert!(read_password(&other_user, "me@h").is_none());
        assert!(left);
        forget_passwords(&host).unwrap();
    }

    #[test]
    fn ticket_lets_only_the_first_prompt_use_the_stored_password() {
        let name = format!("Local\\Arco.Test.{}", std::process::id());
        let _ticket = create_ticket(&name).unwrap();
        assert!(create_ticket(&name).is_err());
        assert!(take_ticket(&name));
        assert!(!take_ticket(&name));
        assert!(!take_ticket("Local\\Arco.Test.missing"));
    }

    #[test]
    fn stored_password_answers_only_the_destination_prompt() {
        let expected = "root@192.0.2.42's password: ";
        assert_eq!(
            destination_login(expected, expected),
            Some("root@192.0.2.42")
        );
        assert_eq!(
            destination_login(expected, "(root@192.0.2.42) Password: "),
            Some("root@192.0.2.42")
        );
        assert_eq!(
            destination_login(expected, "(root@192.0.2.42) Verification code: "),
            None
        );
        assert_eq!(
            destination_login(expected, "jump@bastion's password: "),
            None
        );
        assert_eq!(
            destination_login(expected, "(jump@bastion) Password: "),
            None
        );
    }

    #[test]
    fn authentication_prompt_overrides_stale_windows_confirmation_hint() {
        assert_eq!(askpass_hint("me@host's password: ", Some("confirm")), None);
        assert_eq!(
            askpass_hint("Enter passphrase for key 'test': ", Some("none")),
            None
        );
        assert_eq!(askpass_hint("(me@host) Password: ", Some("confirm")), None);
        assert_eq!(
            askpass_hint("Continue connecting?", Some("confirm")),
            Some("confirm")
        );
    }
}
