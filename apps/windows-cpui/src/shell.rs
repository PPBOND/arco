use cpui::{AppControl, Bitmap, Options, Waker, Window};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::Path,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
};
use tray_icon::{
    MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem},
};
use windows::core::w;

const TRAY_FALLBACK: std::time::Duration = std::time::Duration::from_secs(2);
const NOTIFICATION_LIMIT: usize = 64;

mod computer_bar;
mod maximize;

pub enum Event {
    Show,
    Quit,
    EndSession,
    Update(
        crate::native_updater::Installer,
        crate::native_updater::Step,
    ),
}
thread_local! {
    static MAIN_HWND: std::cell::Cell<isize> = const {std::cell::Cell::new(0)};
    static MAXIMIZE_HOOK: std::cell::Cell<maximize::Installation> =
        const { std::cell::Cell::new(maximize::Installation::Pending) };
}
pub fn track_main(ui: &mut cpui::Ui<'_>) {
    use cpui::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if ui.window() == Window::MAIN
        && let Ok(handle) = ui.window_handle()
        && let RawWindowHandle::Win32(window) = handle.as_raw()
    {
        let hwnd = windows::Win32::Foundation::HWND(window.hwnd.get() as _);
        if MAIN_HWND.replace(window.hwnd.get()) != window.hwnd.get() {
            crate::activation::disable_window_transitions(hwnd);
            MAXIMIZE_HOOK.set(maximize::Installation::Pending);
        }
        let mut hook = MAXIMIZE_HOOK.get();
        if let Some(delay) = hook.attempt(std::time::Instant::now(), || maximize::install(hwnd)) {
            ui.request_repaint_after(delay);
        }
        MAXIMIZE_HOOK.set(hook);
    }
}
pub fn focused() -> bool {
    let main = MAIN_HWND.get();
    main != 0
        && unsafe {
            windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow().0 as isize == main
        }
}
pub struct Shell {
    bar: Option<computer_bar::Bar>,
    _tray: Option<TrayIcon>,
    menu: Option<Menu>,
    tray_deadline: std::time::Instant,
    listed: bool,
    show_item: MenuItem,
    quit_item: MenuItem,
    language: &'static str,
    tag: Option<String>,
    notifications: Option<Result<NativeNotifications, String>>,
    _activation: crate::activation::Activation,
    events: mpsc::Receiver<Event>,
    sender: mpsc::Sender<Event>,
    updater_core: Weak<arco_core::Core>,
    pub waker: Waker,
    pub hide: bool,
    pub close: bool,
}
impl Shell {
    pub fn new(waker: Waker, language: &'static str) -> anyhow::Result<Self> {
        let menu = Menu::new();
        let tag = crate::desktop_state::side_by_side_tag();
        let (open_text, quit_text) = crate::desktop_state::tray_labels(language, tag.as_deref());
        let show = MenuItem::new(open_text, true, None);
        let quit = MenuItem::new(quit_text, true, None);
        menu.append_items(&[&show, &quit])?;
        let (sender, events) = mpsc::channel();
        let activation = crate::activation::Activation::new(sender.clone(), waker.clone())?;
        computer_bar::listen(waker.clone());
        static FALLBACK: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let tray_deadline = *FALLBACK.get_or_init(|| {
            let deadline = std::time::Instant::now() + TRAY_FALLBACK;
            let wake = waker.clone();
            std::thread::spawn(move || {
                std::thread::sleep(TRAY_FALLBACK);
                wake.wake();
            });
            deadline
        });
        Ok(Self {
            bar: None,
            _tray: None,
            menu: Some(menu),
            tray_deadline,
            listed: false,
            show_item: show,
            quit_item: quit,
            language,
            tag,
            notifications: None,
            _activation: activation,
            events,
            sender,
            updater_core: Weak::new(),
            waker,
            hide: false,
            close: false,
        })
    }

    fn register_events(&self) {
        let wake = self.waker.clone();
        let menu_tx = self.sender.clone();
        let show_id = self.show_item.id().clone();
        let quit_id = self.quit_item.id().clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            let action = if event.id == show_id {
                Some(Event::Show)
            } else if event.id == quit_id {
                Some(Event::Quit)
            } else {
                None
            };
            if let Some(action) = action {
                let _ = menu_tx.send(action);
                wake.wake();
            }
        }));
        let wake = self.waker.clone();
        let tx = self.sender.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                let _ = tx.send(Event::Show);
                wake.wake();
            }
        }));
    }
    /// Called from a frame that shows the conversation list: the icon is added on the next
    /// update, after that frame is on screen.
    pub fn listed(&mut self) {
        if !self.listed {
            self.listed = true;
            self.waker.wake();
        }
    }
    pub fn sync_computer_bar(&mut self) -> windows::core::Result<()> {
        computer_bar::sync(&mut self.bar, self.language)
    }

    /// Adds the notification-area icon once the conversation list is on screen, or at once
    /// without a window. Explorer answers the request synchronously, which would otherwise hold
    /// up the first list by 10-20 ms.
    pub fn add_tray(&mut self, windowless: bool) -> anyhow::Result<()> {
        let Some(menu) = self.menu.take_if(|_| {
            windowless
                || self.listed
                || self.hide
                || std::time::Instant::now() >= self.tray_deadline
        }) else {
            return Ok(());
        };
        let tray =
            resvg::tiny_skia::Pixmap::decode_png(include_bytes!("../../desktop/icons/32x32.png"))?;
        let (width, height) = (tray.width(), tray.height());
        let icon = tray_icon::Icon::from_rgba(crate::assets::straight_rgba(tray), width, height)?;
        self._tray = Some(
            TrayIconBuilder::new()
                .with_tooltip(crate::desktop_state::instance_title(
                    "Arco",
                    self.tag.as_deref(),
                ))
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .with_icon(icon)
                .build()?,
        );
        // Both handlers are process-wide and set only once. A failed build discards this Shell.
        self.register_events();
        Ok(())
    }
    pub fn drain(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }
    pub(crate) fn attach(&mut self, core: &Arc<arco_core::Core>, version: &str) {
        if self
            .updater_core
            .upgrade()
            .is_some_and(|old| Arc::ptr_eq(&old, core))
        {
            return;
        }
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        core.set_updater(Arc::new(crate::native_updater::NativeUpdater::new(
            core,
            version,
            Arc::new(move |installer, step| {
                sender
                    .send(Event::Update(installer, step))
                    .map_err(|_| "The desktop window is no longer available".to_owned())?;
                waker.wake();
                Ok(())
            }),
        )));
        core.set_login_item(Arc::new(|change| match change {
            None => crate::autostart::is_enabled(),
            Some(enabled) => crate::autostart::set_enabled(enabled),
        }));
        self.updater_core = Arc::downgrade(core);
    }
    pub fn notify(&mut self, notification: arco_proto::rpc::NotifyParams) -> Result<(), String> {
        let service = self
            .notifications
            .get_or_insert_with(|| NativeNotifications::new(self.waker.clone()));
        service.as_ref().map_err(String::clone)?.send(notification)
    }
    pub fn notification_clicks(&self) -> Vec<String> {
        self.notifications
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .map(|n| n.clicked.try_iter().collect())
            .unwrap_or_default()
    }
    pub fn remove_notification(&self, id: &str) {
        if let Some(Ok(notifications)) = &self.notifications
            && let Some(key) = notifications.tickets.borrow_mut().cancel(id)
        {
            let _ = notifications.sender.send(NotificationCommand::Remove(key));
        }
    }
    pub fn set_language(&mut self, language: &'static str) {
        if self.language == language {
            return;
        }
        self.language = language;
        let (open, quit) = crate::desktop_state::tray_labels(language, self.tag.as_deref());
        self.show_item.set_text(open);
        self.quit_item.set_text(quit);
    }
    pub fn show(app: &mut AppControl<'_>) {
        let window = Window::MAIN;
        if app.windows().contains(&window) {
            app.show_window(window);
            app.focus_window(window);
        } else {
            app.open_window(window, options());
        }
    }
}

struct NativeNotifications {
    sender: mpsc::Sender<NotificationCommand>,
    clicked: mpsc::Receiver<String>,
    queued: Arc<AtomicUsize>,
    failure: Arc<Mutex<Option<String>>>,
    tickets: RefCell<NotificationTickets>,
}
enum NotificationCommand {
    Show(NotificationJob),
    Remove(Arc<str>),
    Clicks,
    Stop,
}
struct NotificationJob {
    params: arco_proto::rpc::NotifyParams,
    current: Arc<AtomicBool>,
    _slot: NotificationSlot,
}
struct NotificationSlot(Arc<AtomicUsize>);
impl Drop for NotificationSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}
#[derive(Default)]
struct NotificationTickets {
    serial: u64,
    active: HashMap<Arc<str>, (u64, Arc<AtomicBool>)>,
}
impl NotificationTickets {
    fn issue(&mut self, key: &str) -> Arc<AtomicBool> {
        let key = self.cancel(key).unwrap_or_else(|| Arc::from(key));
        let ticket = Arc::new(AtomicBool::new(true));
        self.serial += 1;
        self.active.insert(key, (self.serial, ticket.clone()));
        ticket
    }
    fn cancel(&mut self, key: &str) -> Option<Arc<str>> {
        let (key, (_, ticket)) = self.active.remove_entry(key)?;
        ticket.store(false, Ordering::Release);
        Some(key)
    }
    // CPUI keeps a Windows toast and its click handler per key until explicitly removed.
    fn evict_oldest(&mut self) -> Option<Arc<str>> {
        if self.active.len() <= NOTIFICATION_LIMIT {
            return None;
        }
        let (oldest, _) = self.active.iter().min_by_key(|(_, (serial, _))| *serial)?;
        let key = Arc::clone(oldest);
        self.cancel(&key)
    }
}
impl NativeNotifications {
    fn send(&self, params: arco_proto::rpc::NotifyParams) -> Result<(), String> {
        if let Some(error) = self
            .failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            return Err(error.clone());
        }
        if self
            .queued
            .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < NOTIFICATION_LIMIT).then_some(count + 1)
            })
            .is_err()
        {
            return Err("Notification delivery queue is full".into());
        }
        let mut tickets = self.tickets.borrow_mut();
        let current = tickets.issue(params.thread_id.as_deref().unwrap_or("arco"));
        if let Some(key) = tickets.evict_oldest() {
            let _ = self.sender.send(NotificationCommand::Remove(key));
        }
        self.sender
            .send(NotificationCommand::Show(NotificationJob {
                params,
                current,
                _slot: NotificationSlot(self.queued.clone()),
            }))
            .map_err(|error| {
                tickets.active.clear();
                error.to_string()
            })
    }
    fn new(waker: Waker) -> Result<Self, String> {
        let (sender, receiver) = mpsc::channel::<NotificationCommand>();
        let (click_sender, clicked) = mpsc::channel();
        let wake_sender = sender.clone();
        let queued = Arc::new(AtomicUsize::new(0));
        let failure = Arc::new(Mutex::new(None));
        let worker_failure = failure.clone();
        std::thread::Builder::new()
            .name("arco-notifications".into())
            .spawn(move || {
                // Toast interfaces stay in the apartment that created them.
                let callback = Waker::new(move || {
                    let _ = wake_sender.send(NotificationCommand::Clicks);
                });
                let service = match cpui_notify::Notifications::new("Arco", callback) {
                    Ok(service) => service,
                    Err(error) => {
                        let message =
                            format!("Could not initialize desktop notifications: {error}");
                        eprintln!("{message}");
                        *worker_failure
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(message);
                        return;
                    }
                };
                for command in receiver {
                    match command {
                        NotificationCommand::Show(job) => Self::deliver(&service, job),
                        NotificationCommand::Remove(id) => service.remove(&id),
                        NotificationCommand::Clicks => {
                            for key in service.clicked() {
                                let _ = click_sender.send(key);
                                waker.wake();
                            }
                        }
                        NotificationCommand::Stop => break,
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            sender,
            clicked,
            queued,
            failure,
            tickets: RefCell::default(),
        })
    }

    fn deliver(service: &cpui_notify::Notifications, job: NotificationJob) {
        let NotificationJob {
            params,
            current,
            _slot,
        } = job;
        if !current.load(Ordering::Acquire) {
            return;
        }
        let key = params.thread_id.unwrap_or_else(|| "arco".into());
        let notification = cpui_notify::Notification::new(params.title)
            .body(params.body)
            .silent(true)
            .show_in_front(true);
        if let Err(error) = service.send(key.clone(), notification) {
            eprintln!("Could not show desktop notification: {error}");
        }
        if !current.load(Ordering::Acquire) {
            service.remove(&key);
        }
    }
}
impl Drop for NativeNotifications {
    fn drop(&mut self) {
        let _ = self.sender.send(NotificationCommand::Stop);
    }
}

#[path = "shell/tests.rs"]
#[cfg(test)]
mod tests;
pub fn options() -> Options {
    let title = crate::remote_project::link::target().map_or_else(
        || {
            crate::desktop_state::instance_title(
                "Arco",
                crate::desktop_state::side_by_side_tag().as_deref(),
            )
        },
        |target| format!("Arco · SSH · {} · {}", target.host, target.path),
    );
    Options::new(title)
        .size(1280, 820)
        .min_size(900, 600)
        .centered()
        .decorations(false)
        .app_id("io.github.eveningstudy.arco")
        .icon(Bitmap::from_png(crate::assets::APP_MARK).expect("bundled icon"))
        .font(cpui::FontSpec::Bytes(crate::assets::INTER_REGULAR))
        .locale(crate::assets::locale(&serde_json::Value::Null))
}

pub struct SingleInstance(*mut std::ffi::c_void);
impl SingleInstance {
    pub fn acquire() -> anyhow::Result<Option<Self>> {
        if crate::desktop_state::side_by_side_tag().is_some() {
            return Ok(Some(Self(std::ptr::null_mut())));
        }
        let name = format!(
            "Local\\io.github.eveningstudy.arco.{}",
            std::env::var("USERNAME").unwrap_or_default()
        );
        let login = crate::autostart::launched_at_login();
        Self::acquire_named(&name, || login || crate::activation::Activation::signal())
    }

    fn acquire_named(name: &str, mut signal: impl FnMut() -> bool) -> anyhow::Result<Option<Self>> {
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        for attempt in 0..=30 {
            if attempt != 0 {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
            let error = unsafe { GetLastError() };
            if handle.is_null() {
                anyhow::bail!("Could not acquire desktop instance: {error}");
            }
            let instance = Self(handle);
            if error != windows::Win32::Foundation::ERROR_ALREADY_EXISTS.0 {
                return Ok(Some(instance));
            }
            // A duplicate handle would keep the mutex alive after the installer or app exits.
            drop(instance);
            if signal() {
                return Ok(None);
            }
        }
        anyhow::bail!("Another Arco instance is still starting")
    }
}
impl Drop for SingleInstance {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMutexW(
        attributes: *const std::ffi::c_void,
        owner: i32,
        name: *const u16,
    ) -> *mut std::ffi::c_void;
    fn GetLastError() -> u32;
    fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
}

pub fn open_url(url: &str) -> Result<(), String> {
    let url: Vec<u16> = url.encode_utf16().chain([0]).collect();
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            w!("open").as_ptr(),
            url.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        )
    };
    if result as isize <= 32 {
        Err("Could not open the link".into())
    } else {
        Ok(())
    }
}
pub(crate) fn launch_installer(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    let file: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let args: Vec<u16> = "/P /UPDATE /R".encode_utf16().chain([0]).collect();
    let directory: Vec<u16> = path
        .parent()
        .unwrap_or_else(|| Path::new(""))
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            w!("open").as_ptr(),
            file.as_ptr(),
            args.as_ptr(),
            directory.as_ptr(),
            1,
        )
    };
    if result as isize <= 32 {
        Err(format!(
            "Could not start the verified update installer (Windows shell error {})",
            result as isize
        ))
    } else {
        Ok(())
    }
}
#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteW(
        window: *mut std::ffi::c_void,
        op: *const u16,
        file: *const u16,
        args: *const u16,
        directory: *const u16,
        show: i32,
    ) -> *mut std::ffi::c_void;
}
