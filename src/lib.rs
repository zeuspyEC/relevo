//! Relevo: vigila el consumo de tus cuentas de Claude Code y te deja retomar o crear sesiones con
//! Remote Control desde el celular (por Tailscale). Este crate contiene todo menos la interfaz de
//! bandeja, que vive en `main.rs`; el medidor (`relevo-medidor`) usa solo `paths`.

pub mod chats;
pub mod console;
pub mod demo;
pub mod launcher;
pub mod meter;
pub mod orca;
pub mod pace;
pub mod paths;
pub mod pilot;
pub mod projects;
pub mod queue;
pub mod server;
pub mod settings;
pub mod state;
pub mod system;
pub mod usage;
pub mod util;
pub mod verify;

/// Versión que se muestra en el panel.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
