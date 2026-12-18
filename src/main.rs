//! Relevo: app de bandeja de Windows.
//!
//! - `--show`  abre el panel al iniciar.
//! - `--quiet` lo usa el vigía: si Relevo ya está abierto, no hace nada.
//! - `--demo`  datos de ejemplo para capturas (no abre nada en la PC).
#![windows_subsystem = "windows"]

mod icon;
mod tray;

use relevo::{console, demo, paths, system};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |f: &str| args.iter().any(|a| a.eq_ignore_ascii_case(f));

    let _instance = match system::claim_instance() {
        system::Instance::First(h) => h,
        system::Instance::Other => {
            // Ya hay una Relevo en la bandeja: se le pide mostrar su panel (salvo el vigía).
            if !has("--quiet") {
                system::signal_show();
            }
            return;
        }
    };

    std::panic::set_hook(Box::new(|info| paths::log(format!("error inesperado: {info}"))));
    console::ignore_ctrl_events();
    demo::set(has("--demo"));
    paths::log(format!("Relevo {} iniciado{}", relevo::VERSION, if demo::on() { " en modo demo" } else { "" }));
    if !demo::on() {
        system::migrate();
        std::thread::spawn(system::sync_watchdog);
    }
    tray::run(has("--show"));
}
