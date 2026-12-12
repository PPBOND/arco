#[cfg(windows)]
pub use arco_windows_cpui::run;

#[cfg(not(windows))]
include!("webview.rs");
