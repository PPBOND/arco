use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect},
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

pub(super) fn install(hwnd: HWND) {
    // The UI thread owns this window. No callback data outlives it.
    unsafe {
        let _ = SetWindowSubclass(hwnd, Some(resize), 0, 0);
    }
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
        install(hwnd);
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
