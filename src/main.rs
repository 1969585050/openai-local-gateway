#![windows_subsystem = "windows"]
mod config;
mod journal;
mod legacy;
mod panel;
mod performance;
mod protocol;
mod reply;
mod server;
mod tray;
fn main() {
    panel::run()
}
