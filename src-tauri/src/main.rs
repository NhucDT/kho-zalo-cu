// Prevents an extra console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if std::env::args().any(|a| a == "--chep") {
        my_zalo_lib::chep_headless();
        return;
    }
    my_zalo_lib::run();
}
