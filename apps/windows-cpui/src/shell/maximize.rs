use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect},
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

#[derive(Clone, Copy)]
pub(super) enum Installation {
    Pending,
    RetryAt(Instant),
    Installed,
    Failed,
}

impl Installation {
    pub(super) fn attempt(
        &mut self,
        now: Instant,
        install: impl FnOnce() -> bool,
    ) -> Option<Duration> {
        const DELAY: Duration = Duration::from_millis(250);
        match *self {
            Self::Installed | Self::Failed => return None,
            Self::RetryAt(deadline) if now < deadline => return Some(deadline - now),
            _ => {}
        }
        if install() {
            *self = Self::Installed;
        } else if matches!(self, Self::Pending) {
            eprintln!("Could not install the maximize window callback. Retrying.");
            *self = Self::RetryAt(now + DELAY);
            return Some(DELAY);
        } else {
            *self = Self::Failed;
        }
        None
    }
}

pub(super) fn install(hwnd: HWND) -> bool {
    // The UI thread owns this window. No callback data outlives it.
    unsafe { SetWindowSubclass(hwnd, Some(resize), 0, 0).as_bool() }
}

unsafe extern "system" fn resize(
    hwnd: HWND,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    // Let CPUI apply any pending DPI change before checking the proposed outer rectangle.
    unsafe {
        if message == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(resize), id);
            if super::MAIN_HWND.get() == hwnd.0 as isize {
                super::MAIN_HWND.set(0);
            }
        }
        let result = DefSubclassProc(hwnd, message, wp, lp);
        if message != WM_WINDOWPOSCHANGING || !IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool()
        {
            return result;
        }
        let pos = &mut *(lp.0 as *mut WINDOWPOS);
        if pos.flags.contains(SWP_NOSIZE) {
            return result;
        }
        let mut rect = RECT {
            left: pos.x,
            top: pos.y,
            ..Default::default()
        };
        if pos.flags.contains(SWP_NOMOVE) && GetWindowRect(hwnd, &mut rect).is_err() {
            return result;
        }
        rect.right = rect.left + pos.cx;
        rect.bottom = rect.top + pos.cy;
        let monitor = MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info).as_bool() {
            let work = info.rcWork;
            // A maximized CPUI frame extends equally beyond the three aligned edges.
            let frame = work.left - rect.left;
            if frame >= 0
                && work.top - rect.top == frame
                && rect.right - work.right == frame
                && rect.bottom < work.bottom + frame
            {
                pos.cy = work.bottom - work.top + 2 * frame;
            }
        }
        result
    }
}

#[test]
fn only_maximized_windows_fill_a_short_work_area_proposal() {
    use windows::core::w;
    // Exercise the real subclass without displaying a window or changing the desktop.
    unsafe {
        let style = WS_POPUP | WS_THICKFRAME;
        let hwnd = CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            None,
            style,
            0,
            0,
            120,
            90,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert!(install(hwnd));
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut rect = RECT::default();
        GetWindowRect(hwnd, &mut rect).unwrap();
        assert!(
            GetMonitorInfoW(MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST), &mut info).as_bool()
        );
        let work = info.rcWork;
        for maximized in [true, false, true] {
            let flags = if maximized {
                style | WS_MAXIMIZE
            } else {
                style
            };
            SetWindowLongW(hwnd, GWL_STYLE, flags.0 as i32);
            SetWindowPos(
                hwnd,
                None,
                work.left - 9,
                work.top - 9,
                work.right - work.left + 18,
                work.bottom - work.top + 18 - 167,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
            .unwrap();
            GetWindowRect(hwnd, &mut rect).unwrap();
            assert_eq!(
                rect.bottom,
                work.bottom + 9 - if maximized { 0 } else { 167 }
            );
        }
        DestroyWindow(hwnd).unwrap();
    }
}

#[test]
fn failed_maximize_install_retries_on_the_same_window() {
    let start = Instant::now();
    let mut installation = Installation::Pending;
    let delay = installation.attempt(start, || false).unwrap();
    assert_eq!(
        installation.attempt(start, || panic!("too early")),
        Some(delay)
    );
    assert_eq!(installation.attempt(start + delay, || true), None);
    assert!(matches!(installation, Installation::Installed));
    assert_eq!(
        installation.attempt(start + delay, || panic!("already installed")),
        None
    );
}
