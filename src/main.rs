#![windows_subsystem = "windows"]

mod activity;
mod clock;
mod history;
mod ui;
mod usage;

fn main() {
    ui::run();
}
