use cpui::Waker;
use std::sync::mpsc;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::{PCWSTR, w},
};

const SHOW: u32 = WM_APP + 0x485;
// The installer and uninstaller send it to the legacy window (hooks.nsh hardcodes 0x8486) and
// take the reply 1 to mean the usual Quit flow, with its confirmation, has started.
const QUIT_FOR_INSTALL: u32 = WM_APP + 0x486;
const CLASS: PCWSTR = w!("Arco.InstanceActivation");
const LEGACY_CLASS: PCWSTR = w!("io.github.eveningstudy.verre-sic");
const LEGACY_WINDOW: PCWSTR = w!("io.github.eveningstudy.verre-siw");
pub(crate) const LEGACY_MUTEX: PCWSTR = w!("io.github.eveningstudy.verre-sim");
struct Context {
    sender: mpsc::Sender<crate::shell::Event>,
    waker: Waker,
}

pub struct Activation {
    window: HWND,
    legacy: Option<HWND>,
    _context: Box<Context>,
}

fn name() -> String {
    format!(
        "io.github.eveningstudy.arco.{}",
        std::env::var("USERNAME").unwrap_or_default()
    )
}

impl Activation {
    pub fn new(sender: mpsc::Sender<crate::shell::Event>, waker: Waker) -> anyhow::Result<Self> {
        let mut activation = Self::with_name(&name(), sender, waker)?;
        activation.add_legacy_window()?;
        Ok(activation)
    }
    fn with_name(
        name: &str,
        sender: mpsc::Sender<crate::shell::Event>,
        waker: Waker,
    ) -> anyhow::Result<Self> {
        let context = Box::new(Context { sender, waker });
        let title: Vec<u16> = name.encode_utf16().chain([0]).collect();
        unsafe {
            let instance = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance,
                lpszClassName: CLASS,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 && windows::Win32::Foundation::GetLastError().0 != 1410 {
                return Err(windows::core::Error::from_thread().into());
            }
            let window = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                CLASS,
                PCWSTR(title.as_ptr()),
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(instance),
                Some((&*context as *const Context).cast()),
            )?;
            Ok(Self {
                window,
                legacy: None,
                _context: context,
            })
        }
    }
    fn add_legacy_window(&mut self) -> anyhow::Result<()> {
        self.add_legacy_target(LEGACY_CLASS, LEGACY_WINDOW)
    }
    fn add_legacy_target(&mut self, class_name: PCWSTR, window_name: PCWSTR) -> anyhow::Result<()> {
        unsafe {
            let instance = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance,
                lpszClassName: class_name,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 && windows::Win32::Foundation::GetLastError().0 != 1410 {
                return Err(windows::core::Error::from_thread().into());
            }
            self.legacy = Some(CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class_name,
                window_name,
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                Some((&*self._context as *const Context).cast()),
            )?);
        }
        Ok(())
    }
    pub fn signal() -> bool {
        Self::signal_name(&name())
    }
    fn signal_name(name: &str) -> bool {
        let title: Vec<u16> = name.encode_utf16().chain([0]).collect();
        unsafe {
            let Ok(window) = FindWindowExW(Some(HWND_MESSAGE), None, CLASS, PCWSTR(title.as_ptr()))
            else {
                return false;
            };
            let mut process = 0;
            GetWindowThreadProcessId(window, Some(&mut process));
            if process != 0 {
                let _ = AllowSetForegroundWindow(process);
            }
            PostMessageW(Some(window), SHOW, WPARAM(0), LPARAM(0)).is_ok()
        }
    }
    pub(crate) fn signal_legacy() -> bool {
        unsafe {
            let Ok(window) = FindWindowW(LEGACY_CLASS, LEGACY_WINDOW) else {
                return false;
            };
            let mut process = 0;
            GetWindowThreadProcessId(window, Some(&mut process));
            if process != 0 {
                let _ = AllowSetForegroundWindow(process);
            }
            let bytes = b"|arco-desktop.exe\0";
            let data = LegacyData {
                tag: 1542,
                len: bytes.len() as u32,
                bytes: bytes.as_ptr(),
            };
            let mut result = 0;
            send_legacy(
                window.0,
                WM_COPYDATA,
                0,
                &data as *const LegacyData as isize,
                2,
                1000,
                &mut result,
            ) != 0
        }
    }
}

#[repr(C)]
struct LegacyData {
    tag: usize,
    len: u32,
    bytes: *const u8,
}
fn legacy_show(tag: usize, bytes: &[u8]) -> Option<bool> {
    let separator = match tag {
        1542 => '|',
        1543 => '\0',
        _ => return None,
    };
    let bytes = if tag == 1542 {
        bytes.split(|b| *b == 0).next().unwrap_or_default()
    } else {
        bytes
    };
    let text = std::str::from_utf8(bytes).ok()?;
    Some(
        !text
            .split(separator)
            .skip(1)
            .any(|arg| arg == crate::autostart::LOGIN_ARG),
    )
}
#[link(name = "user32")]
unsafe extern "system" {
    #[link_name = "SendMessageTimeoutW"]
    fn send_legacy(
        window: *mut std::ffi::c_void,
        message: u32,
        wp: usize,
        lp: isize,
        flags: u32,
        timeout: u32,
        result: *mut usize,
    ) -> isize;
}

unsafe extern "system" fn procedure(window: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // The owner keeps callback data alive until DestroyWindow returns on this thread.
    unsafe {
        if message == WM_NCCREATE {
            let creation = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(window, GWLP_USERDATA, creation.lpCreateParams as isize);
        }
        if message == SHOW {
            send(window, crate::shell::Event::Show);
            return LRESULT(0);
        }
        if message == QUIT_FOR_INSTALL {
            send(window, crate::shell::Event::Quit);
            return LRESULT(1);
        }
        // Windows sends this when the user signs out; staying in the tray would hold it up.
        if message == WM_ENDSESSION && wp.0 != 0 {
            send(window, crate::shell::Event::EndSession);
            return LRESULT(0);
        }
        if message == WM_COPYDATA && lp.0 != 0 {
            let data = &*(lp.0 as *const LegacyData);
            if data.len > 256 * 1024 || data.bytes.is_null() {
                return LRESULT(0);
            }
            let bytes = std::slice::from_raw_parts(data.bytes, data.len as usize);
            if let Some(show) = legacy_show(data.tag, bytes) {
                if show {
                    send(window, crate::shell::Event::Show);
                }
                return LRESULT(1);
            }
        }
        DefWindowProcW(window, message, wp, lp)
    }
}

unsafe fn send(window: HWND, event: crate::shell::Event) {
    let context = unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) } as *const Context;
    if let Some(context) = unsafe { context.as_ref() } {
        let _ = context.sender.send(event);
        context.waker.wake();
    }
}
impl Drop for Activation {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.window);
            if let Some(window) = self.legacy {
                let _ = DestroyWindow(window);
            }
        }
    }
}

/// The original WebView2 window vanished about 40 ms after a minimize; a native window first
/// stays drawn for 80-190 ms while the system's minimize animation starts. Turning DWM
/// transitions off for this thread's windows, once its window is shown, matches the original.
pub(crate) fn disable_window_transitions() {
    use windows::Win32::{
        Foundation::TRUE,
        Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute},
        System::Threading::GetCurrentThreadId,
    };
    unsafe extern "system" fn each(window: HWND, _: LPARAM) -> windows::core::BOOL {
        let disabled = TRUE;
        // Message-only and hidden helper windows refuse it, which is harmless.
        let _ = unsafe {
            DwmSetWindowAttribute(
                window,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                (&raw const disabled).cast(),
                size_of_val(&disabled) as u32,
            )
        };
        TRUE
    }
    static DONE: std::sync::Once = std::sync::Once::new();
    DONE.call_once(|| unsafe {
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(each), LPARAM(0));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_message_only_instance_can_be_activated_without_a_main_window() {
        let name = format!("arco-activation-test-{}", std::process::id());
        let (sender, receiver) = mpsc::channel();
        let activation = Activation::with_name(&name, sender, Waker::new(|| {})).unwrap();
        assert!(Activation::signal_name(&name));
        let mut message = MSG::default();
        unsafe {
            assert!(
                PeekMessageW(&mut message, Some(activation.window), SHOW, SHOW, PM_REMOVE)
                    .as_bool()
            );
            DispatchMessageW(&message);
        }
        assert!(matches!(receiver.try_recv(), Ok(crate::shell::Event::Show)));
        unsafe {
            SendMessageW(
                activation.window,
                WM_ENDSESSION,
                Some(WPARAM(0)),
                Some(LPARAM(0)),
            );
            assert!(receiver.try_recv().is_err());
            SendMessageW(
                activation.window,
                WM_ENDSESSION,
                Some(WPARAM(1)),
                Some(LPARAM(ENDSESSION_CLOSEAPP as isize)),
            );
        }
        assert!(matches!(
            receiver.try_recv(),
            Ok(crate::shell::Event::EndSession)
        ));
        let reply = unsafe {
            SendMessageW(
                activation.window,
                QUIT_FOR_INSTALL,
                Some(WPARAM(0)),
                Some(LPARAM(0)),
            )
        };
        assert_eq!(reply.0, 1);
        assert!(matches!(receiver.try_recv(), Ok(crate::shell::Event::Quit)));
        drop(activation);
        assert!(!Activation::signal_name(&name));
    }
    #[test]
    fn legacy_single_instance_formats_only_activate_explicit_launches() {
        assert_eq!(legacy_show(1542, b"C:/work|arco-desktop.exe\0"), Some(true));
        assert_eq!(
            legacy_show(1542, b"C:/work|arco-desktop.exe|--autostart\0"),
            Some(false)
        );
        assert_eq!(
            legacy_show(1543, b"C:/work\0arco-desktop.exe\0--autostart"),
            Some(false)
        );
        assert_eq!(
            legacy_show(1543, b"C:/work\0arco-desktop.exe\0--autostart-other"),
            Some(true)
        );
        assert_eq!(legacy_show(1, b"C:/work|arco-desktop.exe"), None);
        assert_eq!(legacy_show(1542, &[255]), None);
    }
    #[test]
    fn a_legacy_window_receives_both_formats_without_a_main_window() {
        let (sender, receiver) = mpsc::channel();
        let name = format!("arco-legacy-test-{}", uuid::Uuid::new_v4());
        let mut activation = Activation::with_name(&name, sender, Waker::new(|| {})).unwrap();
        let title: Vec<_> = name.encode_utf16().chain([0]).collect();
        let class = w!("Arco.InstanceActivation.TestLegacy");
        activation
            .add_legacy_target(class, PCWSTR(title.as_ptr()))
            .unwrap();
        let window = unsafe { FindWindowW(class, PCWSTR(title.as_ptr())) }.unwrap();
        for (tag, bytes, show) in [
            (1542usize, &b"|arco-desktop.exe\0"[..], true),
            (1543, &b"\0arco-desktop.exe\0--autostart"[..], false),
        ] {
            let data = LegacyData {
                tag,
                len: bytes.len() as u32,
                bytes: bytes.as_ptr(),
            };
            let mut result = 0;
            assert_ne!(
                unsafe {
                    send_legacy(
                        window.0,
                        WM_COPYDATA,
                        0,
                        &data as *const LegacyData as isize,
                        2,
                        1000,
                        &mut result,
                    )
                },
                0
            );
            assert_eq!(result, 1);
            assert_eq!(receiver.try_recv().is_ok(), show);
        }
        drop(activation);
        assert!(unsafe { FindWindowW(class, PCWSTR(title.as_ptr())) }.is_err());
    }
}
