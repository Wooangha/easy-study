//! What the native app does around its window, without its window (DESIGN §19, §30): the settings file desktop.json,
//! the app's folders and its log, the user's PATH and the bundled easy-study server. Ported from the Tauri shell
//! (desktop/src-tauri/src: config.rs, pathenv.rs, server.rs), with the same files in the same places, so an update
//! from the Tauri app keeps every setting, the library and the logs.

pub mod config;
pub mod instance;
pub mod pathenv;
pub mod paths;
pub mod server;
pub mod sessions;

pub use config::Config;
pub use paths::Dirs;

/// A mutex that survives a panic of another thread holding it.
pub fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
