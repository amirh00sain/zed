//! ZED Android UI, written in Rust.
//!
//! - `ui` — the whole interface (HyperSpring design), platform-free.
//! - `model` — settings, SNI validation, log buffer (unit-tested).
//! - `canvas` — own software renderer (SDF shapes + cached glyphs).
//! - `android` — NativeActivity entry + JNI calls into the tiny Java shim
//!   (../shim), which exists only because Android requires a Java/Kotlin
//!   `VpnService` subclass. The tunnel itself is the upstream Rust core
//!   (`zed` + `zed-android` crates), loaded by the shim as libzed_android.so.

pub mod canvas;
pub mod model;
pub mod pacing;
pub mod ui;

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
mod gpu;
