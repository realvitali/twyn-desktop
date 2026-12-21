//! Twyn's core, shared by the terminal app and the desktop app: what this computer can run,
//! the model catalog, the engine, conversations and their memory, tools, and updates.
pub mod changelog;
pub mod checks;
pub mod download;
pub mod engine;
pub mod gguf;
pub mod hardware;
pub mod intro;
pub mod local;
pub mod models;
pub mod persona;
pub mod report;
pub mod routines;
pub mod sensors;
pub mod servers;
pub mod store;
pub mod tools;
pub mod update;

use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds since 1970.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Errors go to twyn.log next to the chats, so failures can be diagnosed later.
pub fn log_error(e: &anyhow::Error) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(engine::data_dir().join("twyn.log"))
    {
        let _ = writeln!(f, "{} {e:#}", now());
    }
}
