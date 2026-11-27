//! Radial Intelligence Cockpit — Windows entry point.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    radial_cockpit_tauri_lib::run()
}
