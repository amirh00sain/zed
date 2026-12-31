// zed core: everything that is not the window or the command line.
// Shared by the desktop program (src/main.rs) and the Android library (android/rust).

pub mod ca;
pub mod config;
pub mod engine;
pub mod session;
pub mod sysproxy;
pub mod trust;

/// Build-time version: the release workflow sets ZED_VERSION; otherwise Cargo's version is used.
pub const VERSION: &str = match option_env!("ZED_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};
