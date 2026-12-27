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
// The installer asks this Arco-only window to start normal, confirmable shutdown.
const QUIT_FOR_INSTALL: u32 = WM_APP + 0x486;
const CLASS: PCWSTR = w!("Arco.InstanceActivation");
struct Context {
    sender: mpsc::Sender<crate::shell::Event>,
    waker: Waker,
}

pub struct Activation {
    window: HWND,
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
        // Every instance needs sign-out broadcasts. Only the primary answers name lookups.
        if crate::desktop_state::side_by_side_tag().is_some() {
            Self::with_name("", sender, waker)
        } else {
            Self::with_name(&name(), sender, waker)
        }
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
            // A message-only window would miss sign-out broadcasts while Arco is in the tray.
            let window = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                CLASS,
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                Some((&*context as *const Context).cast()),
            )?;
            Ok(Self {
                window,
                _context: context,
            })
        }
    }
    pub fn signal() -> bool {
        Self::signal_name(&name())
    }
    fn signal_name(name: &str) -> bool {
        let title: Vec<u16> = name.encode_utf16().chain([0]).collect();
        unsafe {
            let title = PCWSTR(title.as_ptr());
            // Earlier Arco builds used a message-only window with this same identity.
            let Ok(window) = FindWindowW(CLASS, title)
                .or_else(|_| FindWindowExW(Some(HWND_MESSAGE), None, CLASS, title))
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
}

unsafe extern "system" fn procedure(window: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // The owner keeps callback data alive until DestroyWindow returns on this thread.
    unsafe {
        if message == WM_NCCREATE {
            let creation = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(window, GWLP_USERDATA, creation.lpCreateParams as isize);
        }
        // A general close request may hide the main window or be cancelled. Only the owner
        // can destroy the control window, or subsequent launches cannot find this instance.
        if message == WM_CLOSE {
            return LRESULT(0);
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
        }
    }
}

/// Apply to the main window before its first presentation. The shell can
/// recreate this window after a tray launch, so scope this to the actual HWND.
pub(crate) fn disable_window_transitions(window: HWND) {
    use windows::Win32::{
        Foundation::TRUE,
        Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute},
    };
    let disabled = TRUE;
    // SAFETY: the UI owns this live handle and DWM copies the BOOL during the call.
    let _ = unsafe {
        DwmSetWindowAttribute(
            window,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&raw const disabled).cast(),
            size_of_val(&disabled) as u32,
        )
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arco_can_be_activated_and_closed_without_a_main_window() {
        let name = format!("arco-activation-test-{}", std::process::id());
        let (sender, receiver) = mpsc::channel();
        let activation = Activation::with_name(&name, sender, Waker::new(|| {})).unwrap();
        let title: Vec<_> = name.encode_utf16().chain([0]).collect();
        assert_eq!(
            unsafe { FindWindowW(CLASS, PCWSTR(title.as_ptr())) }.unwrap(),
            activation.window
        );
        assert!(!Activation::signal_name(&format!("{name}-other")));
        unsafe { SendMessageW(activation.window, WM_CLOSE, None, None) };
        assert!(receiver.try_recv().is_err());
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
    fn side_by_side_instance_receives_sign_out_without_claiming_the_primary_name() {
        // The native test executable has a distinct stem, just like a side-by-side build.
        assert!(crate::desktop_state::side_by_side_tag().is_some());
        let (sender, receiver) = mpsc::channel();
        let activation = Activation::new(sender, Waker::new(|| {})).unwrap();
        unsafe {
            assert_eq!(GetWindowTextLengthW(activation.window), 0);
            SendMessageW(activation.window, WM_ENDSESSION, Some(WPARAM(1)), None);
        }
        assert!(matches!(
            receiver.try_recv(),
            Ok(crate::shell::Event::EndSession)
        ));
    }

    #[test]
    fn installer_addresses_the_arco_control_window() {
        let hooks = include_str!("../installer/hooks.nsh");
        let targets: Vec<_> = hooks
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with("FindWindow "))
            .collect();
        let find = r#"FindWindow $R8 "Arco.InstanceActivation" "$R6""#;
        assert_eq!(targets, [find, &format!("{find} -3")]);
        assert!(hooks.contains(r#"StrCpy $R6 "io.github.eveningstudy.arco.$R6""#));
        assert!(hooks.contains(&format!("SendMessage $R8 {QUIT_FOR_INSTALL:#x} ")));
        assert!(hooks.contains("kernel32::WaitForSingleObject"));
        assert!(hooks.contains(r#"w "Local\$R6""#));
    }
}
