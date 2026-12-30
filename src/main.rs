#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use videoconverter as engine;

mod options;
mod queue;
mod workspace;

fn main() {
    pulse_ui::run("VideoConverter", |_, shell| workspace::App::new(shell));
}
