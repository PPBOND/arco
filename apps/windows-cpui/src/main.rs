#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

fn main() -> anyhow::Result<()> {
    #[cfg(windows)]
    if let Some(code) = arco_ssh_terminal::handle_askpass() {
        std::process::exit(code);
    }
    arco_windows_cpui::run()
}
