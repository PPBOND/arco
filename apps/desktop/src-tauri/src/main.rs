#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

fn main() {
    #[cfg(windows)]
    if let Some(code) = arco_ssh_terminal::handle_askpass() {
        std::process::exit(code);
    }
    if let Err(err) = arco_desktop_lib::run() {
        eprintln!("arco-desktop: {err:#}");
        std::process::exit(1);
    }
}
