// zed for Android: the native half of the VPN.
//
//   apps -> VpnService TUN -> tun2proxy (user-space TCP/IP stack, fake-IP DNS)
//        -> HTTP CONNECT host:port -> zed engine on 127.0.0.1 (the same engine as the desktop app)
//        -> real network (the app itself is excluded from the VPN, so no loop)
//
// Kotlin talks to this library through the JNI functions at the bottom. Everything above them is
// plain Rust and is tested on the host (see tests/).

mod tun;
mod vpn;

pub use vpn::{Config, Handle, drain_log, ensure_ca, start};

use std::sync::Mutex;

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{jint, jstring};

static CURRENT: Mutex<Option<Handle>> = Mutex::new(None);

fn jstr(env: &mut JNIEnv, s: &JString) -> String {
    env.get_string(s).map(|s| s.into()).unwrap_or_default()
}

fn out(env: &mut JNIEnv, s: &str) -> jstring {
    env.new_string(s)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[cfg(target_os = "android")]
fn init_logging() {
    android_logger::init_once(
        android_logger::Config::default()
            .with_tag("zed")
            .with_max_level(log::LevelFilter::Info),
    );
}
#[cfg(not(target_os = "android"))]
fn init_logging() {}

/// Create (or load) the CA in `dir`. Returns the path of ca.crt.pem, or "ERROR: ..." text.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_zed_proxy_Core_nativeEnsureCa<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    dir: JString<'l>,
) -> jstring {
    init_logging();
    let dir = jstr(&mut env, &dir);
    let r = std::panic::catch_unwind(|| vpn::ensure_ca(&dir));
    let text = match r {
        Ok(Ok(path)) => path,
        Ok(Err(e)) => format!("ERROR: {e}"),
        Err(_) => "ERROR: internal error".to_string(),
    };
    out(&mut env, &text)
}

/// Start the tunnel on a duplicate of `tun_fd`. Returns "" on success, otherwise an error text.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_zed_proxy_Core_nativeStart<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    tun_fd: jint,
    mtu: jint,
    sni: JString<'l>,
    dir: JString<'l>,
) -> jstring {
    init_logging();
    let sni = jstr(&mut env, &sni);
    let dir = jstr(&mut env, &dir);
    let r = std::panic::catch_unwind(|| {
        let mut cur = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
        if cur.as_ref().is_some_and(|h| h.is_running()) {
            return Err("already running".to_string());
        }
        // A tunnel that died on its own is replaced.
        if let Some(old) = cur.take() {
            old.stop();
        }
        let handle = vpn::start(Config {
            tun_fd,
            mtu: mtu.clamp(576, 9000) as u16,
            sni,
            config_dir: dir.into(),
            resolver: None,
            mitm_ports: None,
        })?;
        *cur = Some(handle);
        Ok(())
    });
    let text = match r {
        Ok(Ok(())) => String::new(),
        Ok(Err(e)) => e,
        Err(_) => "internal error".to_string(),
    };
    out(&mut env, &text)
}

/// Stop the tunnel and wait for it to finish. Safe to call when nothing runs.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_zed_proxy_Core_nativeStop<'l>(
    _env: JNIEnv<'l>,
    _class: JClass<'l>,
) {
    let handle = CURRENT.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(h) = handle {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h.stop()));
    }
}

/// 1 while the tunnel runs, 0 otherwise (also 0 after it died on its own).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_zed_proxy_Core_nativeIsRunning<'l>(
    _env: JNIEnv<'l>,
    _class: JClass<'l>,
) -> jint {
    let cur = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    cur.as_ref().map_or(0, |h| h.is_running() as jint)
}

/// All log lines since the last call, one per line.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_zed_proxy_Core_nativeDrainLog<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
) -> jstring {
    let text = vpn::drain_log().join("\n");
    out(&mut env, &text)
}
