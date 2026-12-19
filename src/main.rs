// Hide the console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ui;

fn main() {
    if std::env::args().any(|a| a == "--output") {
        openlp_rs::output::run();
        return;
    }
    if let Err(e) = ui::run() {
        eprintln!("OpenLP-rs failed to start: {e}");
    }
}
