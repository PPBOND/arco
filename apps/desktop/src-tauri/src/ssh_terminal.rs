use std::sync::{Arc, Mutex};

use arco_ssh_terminal::{Authentication, Frame, Host, Session, Size};
use serde::{Deserialize, Serialize};
use tauri::{State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

const MAX_SESSIONS: usize = 8;

#[derive(Default)]
pub(crate) struct Terminal(Mutex<Slot>);

#[derive(Default)]
struct Slot {
    shutting_down: bool,
    sessions: Vec<Active>,
}

struct Active {
    id: u32,
    startup: Arc<()>,
    session: Option<Arc<Session>>,
}

impl Terminal {
    pub(crate) fn reset(&self, shutting_down: bool) {
        let mut slot = self.0.lock().unwrap();
        slot.shutting_down |= shutting_down;
        let drained = std::mem::take(&mut slot.sessions);
        drop(slot);
        for active in drained {
            disconnect(active);
        }
    }

    fn close(&self, id: u32) {
        let mut slot = self.0.lock().unwrap();
        let removed = slot
            .sessions
            .iter()
            .position(|active| active.id == id)
            .map(|index| slot.sessions.remove(index));
        drop(slot);
        if let Some(active) = removed {
            disconnect(active);
        }
    }

    fn session(&self, id: u32) -> Result<Arc<Session>, String> {
        self.0
            .lock()
            .unwrap()
            .sessions
            .iter()
            .find(|active| active.id == id)
            .and_then(|active| active.session.clone())
            .ok_or_else(|| "SSH session is closed".to_owned())
    }
}

fn disconnect(active: Active) {
    if let Some(session) = active.session {
        session.disconnect();
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(crate) enum Request {
    Connect {
        target: String,
        identity: Option<String>,
        authentication: Authentication,
        #[serde(default)]
        password: Option<String>,
        #[serde(default)]
        remember_password: bool,
        cols: u16,
        rows: u16,
        background: u32,
    },
    Frame {
        since: Option<u32>,
        cols: u16,
        rows: u16,
        scroll: i32,
        background: u32,
    },
    Input {
        text: String,
        paste: bool,
    },
    Close,
    Hosts,
    PickIdentity,
    OpenConfig,
    Forget {
        target: String,
    },
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum Reply {
    Frame(Frame),
    Hosts(Vec<Host>),
    Identity(String),
}

#[tauri::command]
pub(crate) async fn ssh_terminal(
    window: WebviewWindow,
    terminal: State<'_, Terminal>,
    id: u32,
    request: Request,
) -> Result<Option<Reply>, String> {
    crate::require_local_window(&window)?;
    match request {
        Request::Connect { .. } => connect(&terminal, id, request).await?,
        Request::Frame {
            since,
            cols,
            rows,
            scroll,
            background,
        } => {
            let session = terminal.session(id)?;
            return tauri::async_runtime::spawn_blocking(move || {
                session.frame(since, Size::new(cols, rows), scroll, background)
            })
            .await
            .map_err(|error| error.to_string())?
            .map(|frame| frame.map(Reply::Frame))
            .map_err(|error| error.to_string());
        }
        Request::Input { text, paste } => terminal
            .session(id)?
            .input(text, paste)
            .map_err(|error| error.to_string())?,
        Request::Close => terminal.close(id),
        Request::Hosts => {
            return tauri::async_runtime::spawn_blocking(arco_ssh_terminal::config_hosts)
                .await
                .map(|hosts| Some(Reply::Hosts(hosts)))
                .map_err(|error| error.to_string());
        }
        Request::PickIdentity => return pick_identity(window).await,
        Request::OpenConfig => {
            tauri::async_runtime::spawn_blocking(arco_ssh_terminal::open_config)
                .await
                .map_err(|error| error.to_string())?
                .map_err(|error| error.to_string())?;
        }
        Request::Forget { target } => {
            tauri::async_runtime::spawn_blocking(move || {
                arco_ssh_terminal::forget_passwords(&target)
            })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?;
        }
    }
    Ok(None)
}

async fn connect(terminal: &Terminal, id: u32, request: Request) -> Result<(), String> {
    let Request::Connect {
        target,
        identity,
        authentication,
        password,
        remember_password,
        cols,
        rows,
        background,
    } = request
    else {
        unreachable!()
    };
    let startup = reserve_slot(terminal, id)?;
    let started = tauri::async_runtime::spawn_blocking(move || {
        Session::connect(
            &target,
            identity.as_deref(),
            authentication,
            password,
            remember_password,
            Size::new(cols, rows),
            background,
        )
    })
    .await
    .map_err(|error| error.to_string())
    .and_then(|session| session.map_err(|error| error.to_string()));
    finish_connection(terminal, startup, started)
}

fn reserve_slot(terminal: &Terminal, id: u32) -> Result<Arc<()>, String> {
    let startup = Arc::new(());
    {
        let mut slot = terminal.0.lock().unwrap();
        if slot.shutting_down {
            return Err("SSH terminal is shutting down".into());
        }
        if slot.sessions.iter().any(|active| active.id == id) {
            return Err("SSH session already exists".into());
        }
        if slot.sessions.len() >= MAX_SESSIONS {
            return Err(format!("At most {MAX_SESSIONS} SSH sessions can stay open"));
        }
        slot.sessions.push(Active {
            id,
            startup: Arc::clone(&startup),
            session: None,
        });
    }
    Ok(startup)
}

fn finish_connection(
    terminal: &Terminal,
    startup: Arc<()>,
    started: Result<Session, String>,
) -> Result<(), String> {
    let mut slot = terminal.0.lock().unwrap();
    let Some(index) = slot
        .sessions
        .iter()
        .position(|active| Arc::ptr_eq(&startup, &active.startup))
    else {
        drop(slot);
        if let Ok(session) = started {
            session.disconnect();
        }
        return Err("SSH session is closed".into());
    };
    match started {
        Ok(session) => slot.sessions[index].session = Some(Arc::new(session)),
        Err(error) => {
            slot.sessions.remove(index);
            return Err(error);
        }
    }
    Ok(())
}

async fn pick_identity(window: WebviewWindow) -> Result<Option<Reply>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        window
            .dialog()
            .file()
            .set_parent(&window)
            .set_title("SSH private key")
            .blocking_pick_file()
            .and_then(|file| file.into_path().ok())
            .and_then(|path| path.into_os_string().into_string().ok())
            .map(Reply::Identity)
    })
    .await
    .map_err(|error| error.to_string())
}
