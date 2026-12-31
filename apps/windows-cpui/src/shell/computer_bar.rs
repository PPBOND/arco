//! A non-activating local switch above the app being operated. All HWNDs and
//! painting stay on the CPUI thread. The controller outlives individual calls.
use arco_core::computer::{self, DesktopControl, DesktopState};
use std::cell::Cell;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{ReleaseCapture, SetCapture},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

static CHANGED: AtomicBool = AtomicBool::new(true);

pub(super) fn listen(waker: cpui::Waker) {
    CHANGED.store(true, Ordering::Release);
    computer::on_desktop_change(move || {
        CHANGED.store(true, Ordering::Release);
        waker.wake();
    });
}

pub(super) struct Bar {
    hwnd: HWND,
    view: Box<View>,
}

struct View {
    control: Arc<DesktopControl>,
    layout: Cell<Layout>,
    pressed: Cell<Option<Button>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Button {
    Take,
    Give,
    Stop,
}

#[derive(Clone, Copy)]
struct Layout {
    state: DesktopState,
    lang: &'static str,
    dpi: i32,
}

pub(super) fn sync(bar: &mut Option<Bar>, lang: &'static str) -> windows::core::Result<()> {
    if !CHANGED.swap(false, Ordering::AcqRel)
        && bar
            .as_ref()
            .is_none_or(|b| b.view.layout.get().lang == lang)
    {
        return Ok(());
    }
    let Some(control) = computer::desktop_control() else {
        *bar = None;
        return Ok(());
    };
    if let Some(bar) = bar
        && Arc::ptr_eq(&control, &bar.view.control)
    {
        bar.view.layout.set(Layout {
            state: control.state(),
            lang,
            ..bar.view.layout.get()
        });
        // An application label can change mid-click. Mouse-up compares the
        // original button with its current action before dispatching.
        unsafe {
            let _ = InvalidateRect(Some(bar.hwnd), None, false);
        }
        return Ok(());
    }
    *bar = None;
    let opened = Bar::open(control.clone(), lang).inspect_err(|_| control.stop())?;
    *bar = Some(opened);
    control.shown();
    Ok(())
}

impl Bar {
    fn open(control: Arc<DesktopControl>, lang: &'static str) -> windows::core::Result<Self> {
        unsafe {
            let class = w!("Arco.DesktopControl");
            let instance = GetModuleHandleW(None)?.into();
            let mut registered = WNDCLASSW::default();
            if GetClassInfoW(Some(instance), class, &mut registered).is_err()
                && RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(window_proc),
                    hInstance: instance,
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    lpszClassName: class,
                    ..Default::default()
                }) == 0
            {
                return Err(windows::core::Error::from_thread());
            }
            let mut monitor = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as _,
                ..Default::default()
            };
            GetMonitorInfoW(
                MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY),
                &mut monitor,
            )
            .ok()?;
            let area = monitor.rcWork;
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class,
                w!("Arco · Computer Use"),
                WS_POPUP,
                area.left + 1,
                area.top + 1,
                1,
                1,
                None,
                None,
                Some(instance),
                None,
            )?;
            let dpi = GetDpiForWindow(hwnd).max(96) as i32;
            let view = Box::new(View {
                layout: Cell::new(Layout {
                    state: control.state(),
                    lang,
                    dpi,
                }),
                pressed: Cell::new(None),
                control,
            });
            let bar = Self { hwnd, view };
            let layout = bar.view.layout.get();
            let (width, height, radius) = (layout.px(454), layout.px(44), layout.px(24));
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&*bar.view as *const View) as isize);
            let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, radius, radius);
            if SetWindowRgn(hwnd, Some(region), false) == 0 {
                let _ = DeleteObject(region.into());
            }
            // DeskDive refuses a whole display if any overlapping window is
            // capture-protected. The label contains no desktop contents.
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                (area.left + area.right - width) / 2,
                area.top + layout.px(12),
                width,
                height,
                SWP_SHOWWINDOW | SWP_NOACTIVATE,
            )?;
            Ok(bar)
        }
    }
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetDpiForWindow(window: HWND) -> u32;
}

impl Drop for Bar {
    fn drop(&mut self) {
        if computer::desktop_control().is_some_and(|owner| Arc::ptr_eq(&owner, &self.view.control))
        {
            self.view.control.stop();
        }
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // The UI thread owns the box and clears the pointer before destroying the window.
    unsafe {
        if let Some(view) = (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const View).as_ref() {
            let layout = view.layout.get();
            let hit = || layout.hit(l.0 as i16 as i32, (l.0 >> 16) as i16 as i32);
            match msg {
                WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
                WM_NCHITTEST => {
                    let mut rect = RECT::default();
                    if GetWindowRect(hwnd, &mut rect).is_ok()
                        && (l.0 as i16 as i32) - rect.left < layout.px(220)
                    {
                        return LRESULT(HTCAPTION as isize);
                    }
                }
                WM_LBUTTONDOWN => {
                    view.pressed.set(hit());
                    if view.pressed.get().is_some() {
                        SetCapture(hwnd);
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return LRESULT(0);
                }
                WM_CAPTURECHANGED => {
                    view.pressed.set(None);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                WM_LBUTTONUP => {
                    if let Some(pressed) = view.pressed.take() {
                        let _ = ReleaseCapture();
                        let _ = InvalidateRect(Some(hwnd), None, false);
                        if hit() == Some(pressed) {
                            match pressed {
                                Button::Take => view.control.take_over(),
                                Button::Give => view.control.hand_back(),
                                Button::Stop => view.control.stop(),
                            }
                        }
                    }
                    return LRESULT(0);
                }
                WM_CLOSE => {
                    view.control.stop();
                    return LRESULT(0);
                }
                WM_PAINT => {
                    let mut paint = PAINTSTRUCT::default();
                    let dc = BeginPaint(hwnd, &mut paint);
                    layout.draw(
                        dc,
                        &view.control.agent,
                        &view.control.app(),
                        view.pressed.get(),
                    );
                    let _ = EndPaint(hwnd, &paint);
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

impl Layout {
    fn px(&self, n: i32) -> i32 {
        (n * self.dpi + 48) / 96
    }

    fn hit(&self, x: i32, y: i32) -> Option<Button> {
        if !(self.px(5)..self.px(39)).contains(&y) {
            return None;
        }
        if (self.px(220)..self.px(312)).contains(&x) {
            match self.state {
                DesktopState::Agent => Some(Button::Take),
                DesktopState::User => Some(Button::Give),
                DesktopState::Releasing => None,
            }
        } else if (self.px(318)..self.px(449)).contains(&x) {
            Some(Button::Stop)
        } else {
            None
        }
    }

    fn draw(&self, dc: HDC, name: &str, app: &str, pressed: Option<Button>) {
        let (active, waiting, releasing, take, give, stop) = match self.lang {
            "zh" => (
                "正在使用电脑",
                "你在使用电脑",
                "正在交接",
                "接管",
                "交还",
                "停止",
            ),
            "zh-Hant" => (
                "正在使用電腦",
                "你在使用電腦",
                "正在交接",
                "接管",
                "交還",
                "停止",
            ),
            "ja" => (
                "が操作中",
                "あなたが操作中",
                "切替中",
                "引き継ぐ",
                "返す",
                "停止",
            ),
            "ko" => (
                "사용 중",
                "직접 사용 중",
                "전환 중",
                "직접 제어",
                "돌려주기",
                "중지",
            ),
            "de" => (
                "steuert den PC",
                "Du steuerst",
                "Übergabe",
                "Übernehmen",
                "Abgeben",
                "Stopp",
            ),
            "fr" => (
                "a la main",
                "Vous avez la main",
                "Transfert",
                "Prendre",
                "Rendre",
                "Arrêter",
            ),
            "es" => (
                "tiene el control",
                "Tienes el control",
                "Cambiando",
                "Controlar",
                "Devolver",
                "Parar",
            ),
            "pt-BR" => (
                "no controle",
                "Você controla",
                "Trocando",
                "Assumir",
                "Devolver",
                "Parar",
            ),
            _ => (
                "is using this PC",
                "You're in control",
                "Releasing",
                "Take over",
                "Hand back",
                "Stop",
            ),
        };
        let mut agent = name.to_owned();
        if let Some(first) = agent.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        let mut target = app.to_owned();
        if let Some(first) = target.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        let label = match (self.lang, target.is_empty()) {
            ("zh", false) => format!("{agent} 正在使用 {target}"),
            ("zh-Hant", false) => format!("{agent} 正在使用 {target}"),
            ("en", false) => format!("{agent} is using {target}"),
            _ => format!("{agent} {active}"),
        };
        // GDI uses BGR. Keep the user state light and the active state dark.
        let (title, action, bg, fg, button, ink, muted) = match self.state {
            DesktopState::Agent => (
                label, take, 0x30251F, 0xFFFFFF, 0x4D4036, 0xFFFFFF, 0xC7BAB0,
            ),
            DesktopState::Releasing => (
                releasing.to_owned(),
                "…",
                0x30251F,
                0xFFFFFF,
                0x433931,
                0xC7BAB0,
                0xC7BAB0,
            ),
            DesktopState::User => (
                format!("{waiting} · {agent}"),
                give,
                0xFCFAF8,
                0x30251F,
                0xD35C22,
                0xFFFFFF,
                0x715F50,
            ),
        };
        let rect = |x, y, r, b| RECT {
            left: self.px(x),
            top: self.px(y),
            right: self.px(r),
            bottom: self.px(b),
        };
        unsafe {
            let brush = GetStockObject(DC_BRUSH);
            let old_brush = SelectObject(dc, brush);
            let old_pen = SelectObject(dc, GetStockObject(NULL_PEN));
            SetDCBrushColor(dc, COLORREF(bg));
            FillRect(dc, &rect(0, 0, 454, 44), HBRUSH(brush.0));
            let rounded = |r: RECT, color, radius| {
                SetDCBrushColor(dc, COLORREF(color));
                let _ = RoundRect(
                    dc,
                    r.left,
                    r.top,
                    r.right,
                    r.bottom,
                    self.px(radius),
                    self.px(radius),
                );
            };
            let mine = self.state == DesktopState::User;
            let accent = if mine { 0xD35C22 } else { 0xBEED73 };
            rounded(rect(13, 14, 32, 28), accent, 5);
            rounded(rect(15, 16, 30, 26), bg, 2);
            rounded(rect(19, 29, 26, 31), accent, 2);
            rounded(
                rect(220, 7, 312, 37),
                if matches!(pressed, Some(Button::Take | Button::Give)) {
                    0xAE581D
                } else {
                    button
                },
                16,
            );
            let icon = self.lang != "de" && self.state != DesktopState::Releasing;
            if icon {
                if mine {
                    SetDCBrushColor(dc, COLORREF(ink));
                    let pt = |x, y| windows::Win32::Foundation::POINT {
                        x: self.px(x),
                        y: self.px(y),
                    };
                    let _ = Polygon(dc, &[pt(231, 16), pt(231, 28), pt(240, 22)]);
                } else {
                    rounded(rect(231, 17, 234, 27), ink, 2);
                    rounded(rect(237, 17, 240, 27), ink, 2);
                }
            }
            if pressed == Some(Button::Stop) {
                rounded(
                    rect(318, 7, 449, 37),
                    if mine { 0xEFE6FF } else { 0x4D4036 },
                    16,
                );
            }
            let red = if mine { 0x3131B7 } else { 0xAAA0FF };
            rounded(rect(324, 17, 334, 27), red, 5);
            rounded(
                rect(382, 12, 445, 32),
                if mine { 0xF3EEEA } else { 0x443931 },
                9,
            );
            SetBkMode(dc, TRANSPARENT);
            for (text, mut bounds, color, align, size, weight) in [
                (title.as_str(), rect(41, 0, 214, 44), fg, DT_LEFT, 13, 500),
                (
                    action,
                    rect(if icon { 241 } else { 220 }, 0, 312, 44),
                    ink,
                    DT_CENTER,
                    13,
                    500,
                ),
                (stop, rect(335, 0, 381, 44), fg, DT_CENTER, 12, 500),
                (
                    "Ctrl Alt ⇧ .",
                    rect(382, 0, 445, 44),
                    muted,
                    DT_CENTER,
                    11,
                    400,
                ),
            ] {
                let family = if self.lang.starts_with("zh") && size > 11 {
                    w!("Microsoft YaHei UI")
                } else {
                    w!("Segoe UI")
                };
                let font = CreateFontW(
                    -self.px(size),
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    0,
                    family,
                );
                let old_font = SelectObject(dc, font.into());
                SetTextColor(dc, COLORREF(color));
                DrawTextW(
                    dc,
                    &mut text.encode_utf16().collect::<Vec<_>>(),
                    &mut bounds,
                    DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS | align,
                );
                SelectObject(dc, old_font);
                let _ = DeleteObject(font.into());
            }
            SelectObject(dc, old_pen);
            SelectObject(dc, old_brush);
        }
    }
}

#[test]
fn desktop_bar_frames_at_native_and_scaled_sizes() {
    for (lang, dpi) in [("zh", 120), ("en", 96), ("de", 144)] {
        for state in [
            DesktopState::Agent,
            DesktopState::Releasing,
            DesktopState::User,
        ] {
            let layout = Layout { state, lang, dpi };
            let action = match state {
                DesktopState::Agent => Some(Button::Take),
                DesktopState::Releasing => None,
                DesktopState::User => Some(Button::Give),
            };
            assert!(layout.hit(layout.px(266), layout.px(22)) == action);
            assert!(layout.hit(layout.px(350), layout.px(22)) == Some(Button::Stop));
            assert!(layout.hit(layout.px(315), layout.px(22)).is_none());
            assert!(layout.hit(layout.px(266), layout.px(1)).is_none());
            let (width, height) = (layout.px(454), layout.px(44));
            let mut info = BITMAPINFO::default();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = width;
            info.bmiHeader.biHeight = -height;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            let mut pixels = std::ptr::null_mut();
            unsafe {
                let dc = CreateCompatibleDC(None);
                let bitmap =
                    CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut pixels, None, 0)
                        .unwrap();
                let previous = SelectObject(dc, bitmap.into());
                layout.draw(dc, "codex", "chrome", None);
                let _ = GdiFlush();
                let mut frame =
                    std::slice::from_raw_parts(pixels.cast::<u8>(), (width * height * 4) as usize)
                        .to_vec();
                SelectObject(dc, previous);
                let _ = DeleteObject(bitmap.into());
                let _ = DeleteDC(dc);
                for pixel in frame.chunks_exact_mut(4) {
                    pixel.swap(0, 2);
                    pixel[3] = 255;
                }
                assert_ne!(
                    &frame[..4],
                    &frame[(width * (height / 2) + layout.px(226)) as usize * 4..][..4]
                );
                if let Some(dir) = std::env::var_os("ARCO_BAR_FRAMES") {
                    let path = std::path::Path::new(&dir).join(format!("{lang}-{state:?}.png"));
                    image::save_buffer(
                        path,
                        &frame,
                        width as _,
                        height as _,
                        image::ColorType::Rgba8,
                    )
                    .unwrap();
                }
            }
        }
    }
}
