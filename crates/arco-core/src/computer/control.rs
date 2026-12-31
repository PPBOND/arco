//! Local controls for the desktop that owns the driver. Never exposed over MCP.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use tokio::sync::watch;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopState {
    Agent,
    Releasing,
    User,
}

static CURRENT: Mutex<Weak<DesktopControl>> = Mutex::new(Weak::new());
static WAKE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
static BAR_REQUIRED: AtomicBool = AtomicBool::new(false);

/// Called by the local Windows application before its core can accept calls.
/// A standalone CLI host does not have an Arco window.
pub fn require_desktop_bar() {
    BAR_REQUIRED.store(true, Ordering::Release);
}

pub fn on_desktop_change(wake: impl Fn() + Send + Sync + 'static) {
    require_desktop_bar();
    let _ = WAKE.set(Box::new(wake));
}

fn wake() {
    if let Some(wake) = WAKE.get() {
        wake();
    }
}

/// A stale button can only address the driver it was rendered for.
pub struct DesktopControl {
    state: watch::Sender<DesktopState>,
    visible: watch::Sender<bool>,
    app: Mutex<String>,
    stop: watch::Sender<()>,
    pub agent: String,
}

pub fn desktop_control() -> Option<Arc<DesktopControl>> {
    CURRENT.lock().unwrap().upgrade()
}

impl DesktopControl {
    pub fn app(&self) -> String {
        self.app.lock().unwrap().clone()
    }

    pub fn state(&self) -> DesktopState {
        *self.state.borrow()
    }

    fn change(&self, from: DesktopState, to: DesktopState) {
        if self.state.send_if_modified(|state| {
            if *state != from {
                return false;
            }
            *state = to;
            true
        }) {
            wake();
        }
    }

    pub fn take_over(&self) {
        self.change(DesktopState::Agent, DesktopState::Releasing);
    }

    pub fn hand_back(&self) {
        self.change(DesktopState::User, DesktopState::Agent);
    }

    pub fn stop(&self) {
        self.stop.send_replace(());
    }

    pub fn shown(&self) {
        self.visible.send_replace(true);
    }
}

pub(super) struct Owner(Arc<DesktopControl>);

impl Owner {
    pub(super) fn publish(stop: watch::Sender<()>, agent: &str) -> Self {
        let control = Arc::new(DesktopControl {
            state: watch::Sender::new(DesktopState::Agent),
            visible: watch::Sender::new(!BAR_REQUIRED.load(Ordering::Acquire)),
            app: Mutex::new(String::new()),
            stop,
            agent: agent.to_owned(),
        });
        *CURRENT.lock().unwrap() = Arc::downgrade(&control);
        wake();
        Self(control)
    }

    pub(super) fn state(&self) -> DesktopState {
        self.0.state()
    }

    pub(super) fn released(&self) {
        self.set_app("");
        self.0.change(DesktopState::Releasing, DesktopState::User);
    }

    pub(super) fn set_app(&self, value: &str) {
        let name = value.rsplit(['/', '\\']).next().unwrap_or_default();
        let name = name.strip_suffix(".exe").unwrap_or(name);
        let name = if name.len() <= 48 && !name.chars().any(char::is_control) {
            name
        } else {
            ""
        };
        let mut app = self.0.app.lock().unwrap();
        if name != *app {
            name.clone_into(&mut app);
            drop(app);
            wake();
        }
    }

    pub(super) async fn wait_visible(&self) -> anyhow::Result<()> {
        let mut visible = self.0.visible.subscribe();
        tokio::time::timeout(std::time::Duration::from_secs(5), visible.wait_for(|v| *v))
            .await
            .map_err(|_| {
                self.0.stop();
                anyhow::anyhow!("Desktop control bar unavailable")
            })??;
        Ok(())
    }

    pub(super) fn leave(&self, state: DesktopState) -> impl Future<Output = ()> + use<> {
        let mut rx = self.0.state.subscribe();
        async move {
            let _ = rx.wait_for(|s| *s != state).await;
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        let mut current = CURRENT.lock().unwrap();
        if current.ptr_eq(&Arc::downgrade(&self.0)) {
            *current = Weak::new();
            drop(current);
            wake();
        }
    }
}
