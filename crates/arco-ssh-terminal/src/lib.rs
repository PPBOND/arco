#![cfg(windows)]

mod askpass;
mod conpty;
mod hosts;
mod screen;

use std::{
    io::{self, Read, Write},
    path::Path,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::Instant,
};

use askpass::Askpass;
pub use askpass::handle_askpass;
use conpty::{Console, Job};
pub use hosts::{Host, config_hosts, open_config};
pub use screen::{Frame, SelectionKind, Size, Span};
use screen::{Parser, Screen};
use zeroize::Zeroizing;

const CHUNK: usize = 32 * 1024;
const MAX_INPUT: usize = 64 * 1024;

type OutputCallback = Mutex<Option<Arc<dyn Fn() + Send + Sync>>>;

pub struct Session {
    console: Arc<Mutex<Option<Console>>>,
    job: Arc<Job>,
    screen: Arc<Mutex<Screen>>,
    input: SyncSender<Option<Vec<u8>>>,
    on_output: Arc<OutputCallback>,
}

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Authentication {
    PrivateKey,
    Password,
}

impl Session {
    pub fn connect(
        target: &str,
        identity: Option<&str>,
        authentication: Authentication,
        password: Option<String>,
        remember_password: bool,
        size: Size,
        background: u32,
    ) -> io::Result<Self> {
        let password = password.map(Zeroizing::new);
        let identity = match authentication {
            Authentication::PrivateKey => identity,
            Authentication::Password => None,
        };
        let args = ssh_args(target, identity, authentication)?;
        if identity.is_some_and(|path| !Path::new(path).is_file()) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "SSH private key file is unavailable",
            ));
        }
        let ssh = conpty::system_directory()?.join("OpenSSH/ssh.exe");
        if !ssh.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Windows OpenSSH Client (ssh.exe) is unavailable",
            ));
        }
        let uses_password = matches!(authentication, Authentication::Password);
        let password = password.filter(|text| uses_password && !text.is_empty());
        let askpass = Askpass::new(&ssh, &args, remember_password && uses_password, password)?;
        Self::spawn(&ssh, &args, size, background, askpass)
    }

    fn spawn(
        program: &Path,
        args: &[&str],
        size: Size,
        background: u32,
        askpass: Option<Askpass>,
    ) -> io::Result<Self> {
        let job = Arc::new(Job::new()?);
        let (pty, mut reader, mut writer) = Console::new(size)?;
        let (output, chunks) = mpsc::sync_channel(32);
        let (input, writes) = mpsc::sync_channel::<Option<Vec<u8>>>(16);
        let screen = Arc::new(Mutex::new(Screen::new(size, background, input.clone())));
        let on_output: Arc<OutputCallback> = Arc::default();
        let grid = Arc::clone(&screen);
        let notify = Arc::clone(&on_output);
        thread::Builder::new()
            .name("arco-ssh-parser".into())
            .spawn(move || parse_output(&grid, chunks, &notify))?;
        thread::Builder::new()
            .name("arco-ssh-output".into())
            .spawn(move || {
                let mut chunk = [0; CHUNK];
                loop {
                    match reader.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(bytes) => {
                            if output.send(chunk[..bytes].to_vec()).is_err() {
                                break;
                            }
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
            })?;
        thread::Builder::new()
            .name("arco-ssh-input".into())
            .spawn(move || {
                while let Ok(Some(bytes)) = writes.recv() {
                    if writer.write_all(&bytes).is_err() {
                        break;
                    }
                }
            })?;

        let process = pty.spawn(program, args, &job, askpass.as_ref())?;
        let session = Self {
            console: Arc::new(Mutex::new(Some(pty))),
            job,
            screen,
            input,
            on_output,
        };
        Self::watch_process_exit(session, process, askpass)
    }

    fn watch_process_exit(
        session: Session,
        process: std::os::windows::io::OwnedHandle,
        askpass: Option<Askpass>,
    ) -> io::Result<Self> {
        let console = Arc::clone(&session.console);
        let job = Arc::clone(&session.job);
        let grid = Arc::clone(&session.screen);
        let input = session.input.clone();
        let notify = Arc::clone(&session.on_output);
        thread::Builder::new()
            .name("arco-ssh-exit".into())
            .spawn(move || {
                let code = conpty::wait(process).unwrap_or(1);
                drop(askpass);
                job.terminate();
                let _ = input.try_send(None);
                let pty = console.lock().unwrap().take();
                drop(pty);
                publish_exit(&grid, &notify, code);
            })?;
        Ok(session)
    }

    pub fn input(&self, text: String, paste: bool) -> io::Result<()> {
        if text.len() > MAX_INPUT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Terminal input exceeds 64 KiB",
            ));
        }
        let (bytes, scroll) = self.screen.lock().unwrap().input(text, paste);
        self.input
            .try_send(Some(bytes))
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => {
                    io::Error::new(io::ErrorKind::WouldBlock, "Terminal input queue is full")
                }
                mpsc::TrySendError::Disconnected(_) => {
                    io::Error::new(io::ErrorKind::BrokenPipe, "Terminal has exited")
                }
            })?;
        let mut screen = self.screen.lock().unwrap();
        screen.clear_selection();
        if scroll {
            screen.bottom();
        }
        Ok(())
    }

    pub fn start_selection(
        &self,
        row: usize,
        column: usize,
        right: bool,
        kind: SelectionKind,
    ) -> bool {
        self.screen
            .lock()
            .unwrap()
            .start_selection(row, column, right, kind)
    }

    pub fn update_selection(&self, row: usize, column: usize, right: bool) -> bool {
        self.screen
            .lock()
            .unwrap()
            .update_selection(row, column, right)
    }

    pub fn clear_selection(&self) -> bool {
        self.screen.lock().unwrap().clear_selection()
    }

    pub fn selection_text(&self) -> Option<String> {
        self.screen.lock().unwrap().selection_text()
    }

    /// Gives the console and the grid this size. After a failure both keep the old one, so the
    /// same call tries again.
    pub fn resize(&self, size: Size) -> io::Result<()> {
        resize_grid(&self.console, &self.screen, size, Console::resize)
    }

    pub fn frame(&self, since: Option<u32>, scroll: i32, background: u32) -> Option<Frame> {
        let mut screen = self.screen.lock().unwrap();
        let since = if screen.set_background(background) {
            None
        } else {
            since
        };
        screen.frame(since, scroll)
    }

    pub fn disconnect(&self) {
        self.job.terminate();
    }
    pub fn exit_code(&self) -> Option<u32> {
        self.screen.lock().unwrap().exit_code()
    }

    pub fn on_output(&self, notify: Arc<dyn Fn() + Send + Sync>) {
        *self.on_output.lock().unwrap() = Some(notify);
    }
}

fn resize_grid<C>(
    console: &Mutex<Option<C>>,
    screen: &Mutex<Screen>,
    size: Size,
    resize: impl FnOnce(&C, Size) -> io::Result<()>,
) -> io::Result<()> {
    if screen.lock().unwrap().size() == size {
        return Ok(());
    }
    let console = console.lock().unwrap();
    // ConPTY can wait for output to drain, so the parser must still be able to lock the grid.
    if let Some(console) = console.as_ref() {
        resize(console, size)?;
    }
    screen.lock().unwrap().resize(size);
    Ok(())
}

fn publish_exit(screen: &Mutex<Screen>, notify: &OutputCallback, code: u32) {
    screen.lock().unwrap().set_exit(code);
    let callback = notify.lock().unwrap().clone();
    if let Some(callback) = callback {
        callback();
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.disconnect();
    }
}

fn parse_output(screen: &Mutex<Screen>, chunks: Receiver<Vec<u8>>, notify: &OutputCallback) {
    let mut parser = Parser::new();
    loop {
        let next = match parser.sync_timeout().0 {
            Some(deadline) => {
                chunks.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            }
            None => chunks
                .recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected),
        };
        let mut screen = screen.lock().unwrap();
        match next {
            Ok(bytes) => {
                if parser
                    .sync_timeout()
                    .0
                    .is_some_and(|deadline| deadline <= Instant::now())
                {
                    screen.flush_sync(&mut parser);
                }
                screen.advance(&mut parser, &bytes);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => screen.flush_sync(&mut parser),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                screen.flush_sync(&mut parser);
                screen.finish_output();
                drop(screen);
                if let Some(notify) = notify.lock().unwrap().clone() {
                    notify();
                }
                break;
            }
        }
        drop(screen);
        if let Some(notify) = notify.lock().unwrap().clone() {
            notify();
        }
    }
}

// Restrict the destination to one argument, including when OpenSSH expands it in config.
/// Removes the passwords Arco saved for a host the user no longer wants listed.
pub fn forget_passwords(target: &str) -> io::Result<()> {
    if !valid_target(target) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Enter an SSH host alias or user@host",
        ));
    }
    askpass::forget_passwords(target)
}

fn valid_target(target: &str) -> bool {
    !target.is_empty()
        && target.len() <= 255
        && !target.starts_with('-')
        && target
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-@:[]".contains(&b))
}

fn ssh_args<'a>(
    target: &'a str,
    identity: Option<&'a str>,
    authentication: Authentication,
) -> io::Result<Vec<&'a str>> {
    if !valid_target(target) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Enter an SSH host alias or user@host",
        ));
    }
    let mut args = vec![
        "-t",
        "-o",
        "ServerAliveInterval=60",
        "-o",
        "ConnectTimeout=15",
    ];
    match authentication {
        Authentication::PrivateKey => args.extend(["-o", "PreferredAuthentications=publickey"]),
        Authentication::Password => args.extend([
            "-o",
            // Many servers ask for the password through PAM keyboard-interactive instead.
            "PreferredAuthentications=password,keyboard-interactive",
            "-o",
            "NumberOfPasswordPrompts=3",
        ]),
    }
    if let Some(path) = identity {
        if !Path::new(path).is_absolute() || path.chars().any(|c| c.is_control() || c == '"') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Select an absolute path to an SSH private key",
            ));
        }
        args.extend(["-o", "IdentitiesOnly=yes", "-i", path]);
    }
    args.extend(["--", target]);
    Ok(args)
}

#[cfg(test)]
mod tests;
