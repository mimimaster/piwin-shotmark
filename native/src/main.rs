#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if let Err(error) = sniply_native::ui::shell::run_app() {
        eprintln!("[sniply] fatal error: {error}");
        std::process::exit(1);
    }
}
