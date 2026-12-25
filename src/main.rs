#![windows_subsystem = "windows"]
mod config;
mod legacy;
mod panel;
mod protocol;
mod reply;
mod server;
mod tray;
fn main() {
    panel::run()
}
