//! Android entry point: NativeActivity via android-activity, GPU
//! compositing of cached scene layers (gpu.rs; software ANativeWindow
//! path kept as fallback), and JNI calls into the tiny
//! Java shim (`app.zed.proxy.rust.Bridge`, see ../../shim).
//!
//! The shim exists only for platform pieces Rust cannot subclass:
//! `VpnService`, the VPN-permission activity result, dialogs, clipboard.
//! All UI, state, settings and logic live in Rust (`ui.rs` / `model.rs`);
//! the tunnel is the upstream Rust core in libzed_android.so.

use crate::canvas::{Canvas, Upscaler};
use crate::gpu::{Gpu, TexSlot};
use crate::pacing::{self, Pace};
use crate::model::Settings;
use crate::ui::{Action, AnimState, App, TextInputKind};
use android_activity::input::{InputEvent, KeyAction, Keycode, MotionAction};
use android_activity::{AndroidApp, MainEvent, PollEvent};
use android_activity::ndk::hardware_buffer_format::HardwareBufferFormat;
use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
use jni::{JNIEnv, JavaVM};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Fully-qualified name of the Java shim class (see ../shim).
const BRIDGE_CLASS_NAME: &str = "app.zed.proxy.rust.Bridge";
const BRIDGE_CLASS_SLASH: &str = "app/zed/proxy/rust/Bridge";

/// Cached `app.zed.proxy.rust.Bridge` class (global ref).
///
/// Getting a class from native code on Android has two well-known
/// traps, and both have to be avoided here:
///
/// 1. JNI `FindClass` from the native `android_main` thread has no
///    Java frame on the stack, so ART looks the class up with the
///    *system* class loader, which cannot see app classes in
///    classes.dex (NoClassDefFoundError).
/// 2. `activity.getClass().getClassLoader()` is the loader of
///    `android.app.NativeActivity` itself — a framework class from
///    the boot classpath. That loader (null / BootClassLoader) does
///    not have the app's dex on its path either, so `loadClass`
///    throws ClassNotFoundException. This is what v12 of the shim
///    did: the lookup silently returned None, `Bridge::new` returned
///    None, and *every* Java call (Start, VPN consent, certificate
///    install, status/log poll, clipboard, keyboard, links) was
///    dropped without a trace — the UI looked "not connected to the
///    engine".
///
/// The app's loader is the *Context* method `activity.getClassLoader()`
/// (Activity inherits it from ContextWrapper/ContextImpl). It is
/// called on the Activity INSTANCE, never on its Class object, and
/// cached as a global ref. `android_on_create` primes it on the Java
/// main thread; if that ever fails, every later call retries, plus
/// two fallbacks (application context loader, system class loader,
/// and finally FindClass when a Java frame happens to be on the
/// stack). Failures are logged to logcat, never swallowed.
static BRIDGE_CLASS: OnceLock<GlobalRef> = OnceLock::new();

/// Print (to logcat, via android-activity's stderr forwarder) any
/// pending Java exception and clear it. Returns true when one was
/// pending. Nothing in this bridge may fail silently: a swallowed
/// JNI exception is exactly how the v12 shim lost its whole
/// connection to the engine.
fn log_pending_exception(env: &mut JNIEnv, what: &str) -> bool {
    if !matches!(env.exception_check(), Ok(true)) {
        return false;
    }
    let thr = env.exception_occurred().ok();
    let _ = env.exception_clear();
    let mut text = String::new();
    if let Some(thr) = thr {
        if let Ok(v) = env.call_method(&thr, "toString", "()Ljava/lang/String;", &[]) {
            if let Ok(obj) = v.l() {
                if let Ok(s) = env.get_string(&JString::from(obj)) {
                    let s: String = s.into();
                    text = s;
                }
            }
        }
        // toString itself must not leave an exception behind.
        if matches!(env.exception_check(), Ok(true)) {
            let _ = env.exception_clear();
        }
    }
    if text.is_empty() {
        eprintln!("zed-rust: JNI exception in {what}");
    } else {
        eprintln!("zed-rust: JNI exception in {what}: {text}");
    }
    true
}

/// `loader.loadClass(BRIDGE_CLASS_NAME)` -> new global ref to the class.
fn load_bridge_via(env: &mut JNIEnv, loader: &JObject, name: &JString) -> Option<GlobalRef> {
    match env.call_method(
        loader,
        "loadClass",
        "(Ljava/lang/String;)Ljava/lang/Class;",
        &[JValue::Object(name)],
    ) {
        Ok(v) => match v.l() {
            Ok(cls) if !cls.is_null() => match env.new_global_ref(&cls) {
                Ok(g) => Some(g),
                Err(e) => {
                    eprintln!("zed-rust: new_global_ref(Bridge) failed: {e}");
                    None
                }
            },
            _ => {
                eprintln!("zed-rust: ClassLoader.loadClass({BRIDGE_CLASS_NAME}) returned null");
                None
            }
        },
        Err(e) => {
            if !log_pending_exception(env, "ClassLoader.loadClass(Bridge)") {
                eprintln!("zed-rust: ClassLoader.loadClass(Bridge) failed: {e}");
            }
            None
        }
    }
}

fn resolve_bridge_class(env: &mut JNIEnv, activity: &JObject) -> Option<GlobalRef> {
    if let Some(c) = BRIDGE_CLASS.get() {
        return Some(c.clone());
    }
    let name = match env.new_string(BRIDGE_CLASS_NAME) {
        Ok(s) => s,
        Err(e) => {
            log_pending_exception(env, "new_string(Bridge)");
            eprintln!("zed-rust: new_string(Bridge) failed: {e}");
            return None;
        }
    };
    let mut found: Option<GlobalRef> = None;
    let mut how = "";

    // 1) activity.getClassLoader() — the app's own loader (Context method
    //    on the Activity instance; NOT Class.getClassLoader() of the
    //    Activity's Class, which is the boot loader of NativeActivity).
    match env.call_method(activity, "getClassLoader", "()Ljava/lang/ClassLoader;", &[]) {
        Ok(v) => match v.l() {
            Ok(loader) if !loader.is_null() => {
                found = load_bridge_via(env, &loader, &name);
                if found.is_some() {
                    how = "activity.getClassLoader()";
                }
            }
            _ => eprintln!("zed-rust: activity.getClassLoader() returned null"),
        },
        Err(e) => {
            if !log_pending_exception(env, "activity.getClassLoader()") {
                eprintln!("zed-rust: activity.getClassLoader() failed: {e}");
            }
        }
    }

    // 2) activity.getApplicationContext().getClassLoader()
    if found.is_none() {
        match env.call_method(activity, "getApplicationContext", "()Landroid/content/Context;", &[]) {
            Ok(v) => match v.l() {
                Ok(ctx) if !ctx.is_null() => {
                    match env.call_method(&ctx, "getClassLoader", "()Ljava/lang/ClassLoader;", &[]) {
                        Ok(v2) => match v2.l() {
                            Ok(loader) if !loader.is_null() => {
                                found = load_bridge_via(env, &loader, &name);
                                if found.is_some() {
                                    how = "applicationContext.getClassLoader()";
                                }
                            }
                            _ => eprintln!("zed-rust: applicationContext.getClassLoader() returned null"),
                        },
                        Err(e) => {
                            if !log_pending_exception(env, "applicationContext.getClassLoader()") {
                                eprintln!("zed-rust: applicationContext.getClassLoader() failed: {e}");
                            }
                        }
                    }
                }
                _ => eprintln!("zed-rust: getApplicationContext() returned null"),
            },
            Err(e) => {
                if !log_pending_exception(env, "activity.getApplicationContext()") {
                    eprintln!("zed-rust: activity.getApplicationContext() failed: {e}");
                }
            }
        }
    }

    // 3) java.lang.ClassLoader.getSystemClassLoader()
    if found.is_none() {
        match env.find_class("java/lang/ClassLoader") {
            Ok(cl_cls) => {
                match env.call_static_method(cl_cls, "getSystemClassLoader", "()Ljava/lang/ClassLoader;", &[]) {
                    Ok(v) => match v.l() {
                        Ok(loader) if !loader.is_null() => {
                            found = load_bridge_via(env, &loader, &name);
                            if found.is_some() {
                                how = "ClassLoader.getSystemClassLoader()";
                            }
                        }
                        _ => eprintln!("zed-rust: getSystemClassLoader() returned null"),
                    },
                    Err(e) => {
                        if !log_pending_exception(env, "ClassLoader.getSystemClassLoader()") {
                            eprintln!("zed-rust: ClassLoader.getSystemClassLoader() failed: {e}");
                        }
                    }
                }
            }
            Err(e) => eprintln!("zed-rust: find_class(ClassLoader) failed: {e}"),
        }
    }

    // 4) JNI FindClass — works when called from a Java frame whose loader
    //    can see the app (i.e. android_on_create on the Java main thread).
    if found.is_none() {
        match env.find_class(BRIDGE_CLASS_SLASH) {
            Ok(cls) => match env.new_global_ref(&cls) {
                Ok(g) => {
                    found = Some(g);
                    how = "FindClass";
                }
                Err(e) => eprintln!("zed-rust: new_global_ref(Bridge) failed: {e}"),
            },
            Err(e) => {
                if !log_pending_exception(env, "FindClass(Bridge)") {
                    eprintln!("zed-rust: FindClass(Bridge) failed: {e}");
                }
            }
        }
    }

    match found {
        Some(g) => {
            let _ = BRIDGE_CLASS.set(g.clone());
            eprintln!("zed-rust: Bridge class resolved via {how}");
            Some(g)
        }
        None => {
            eprintln!("zed-rust: Bridge class NOT resolved yet (will retry)");
            None
        }
    }
}

/// Called by android-activity on the Java main thread inside
/// Activity.onCreate, before android_main starts. Prime the Bridge
/// class cache here so the native thread never has to look it up cold.
#[no_mangle]
fn android_on_create(state: &android_activity::OnCreateState) {
    eprintln!("zed-rust: android_on_create");
    if let Ok(vm) = unsafe { JavaVM::from_raw(state.vm_as_ptr() as *mut jni::sys::JavaVM) } {
        if let Ok(mut env) = vm.attach_current_thread() {
            let activity =
                unsafe { JObject::from_raw(state.activity_as_ptr() as jni::sys::jobject) };
            let _ = resolve_bridge_class(&mut env, &activity);
            log_pending_exception(&mut env, "android_on_create");
        }
    }
}

struct Bridge {
    vm: JavaVM,
    /// Global ref to the current Activity (refreshed on Resume/InitWindow
    /// in case Android recreated it).
    activity: GlobalRef,
}

impl Bridge {
    fn new(app: &AndroidApp) -> Option<Bridge> {
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr() as *mut jni::sys::JavaVM) }.ok()?;
        let mut env = match vm.attach_current_thread_permanently() {
            Ok(e) => e,
            Err(e) => {
                eprintln!("zed-rust: could not attach android_main to the JVM: {e}");
                return None;
            }
        };
        let activity = unsafe { JObject::from_raw(app.activity_as_ptr() as jni::sys::jobject) };
        let activity = match env.new_global_ref(&activity) {
            Ok(g) => g,
            Err(e) => {
                log_pending_exception(&mut env, "new_global_ref(activity)");
                eprintln!("zed-rust: new_global_ref(activity) failed: {e}");
                return None;
            }
        };
        let bridge = Bridge { vm, activity };
        // Resolve the shim class and hand the Activity to it. Both are
        // retried lazily on every call, so a failure here is recoverable
        // and is logged instead of dropping the whole bridge.
        bridge.with_env(|env| {
            match bridge.class(env) {
                Some(_) => Some(()),
                None => None,
            }
        });
        bridge.call_void("init", "(Landroid/app/Activity;)V", true);
        eprintln!(
            "zed-rust: Bridge {} (class {})",
            if BRIDGE_CLASS.get().is_some() { "ready" } else { "created, class pending" },
            if BRIDGE_CLASS.get().is_some() { BRIDGE_CLASS_NAME } else { "not resolved yet" }
        );
        Some(bridge)
    }

    /// The Bridge class as a JClass, resolving it on first use / retrying
    /// after a failed attempt. Cached in BRIDGE_CLASS (a global ref that
    /// lives for the process), so the JClass stays valid.
    fn class<'a>(&self, env: &mut JNIEnv<'a>) -> Option<JClass<'a>> {
        let activity = unsafe { JObject::from_raw(self.activity.as_raw()) };
        let g = resolve_bridge_class(env, &activity)?;
        Some(unsafe { JClass::from_raw(g.as_raw()) })
    }

    /// Re-read the Activity pointer from android-activity (it can be a new
    /// Activity after recreation) and re-run `init` with it.
    fn refresh_activity(&mut self, app: &AndroidApp) {
        let ptr = app.activity_as_ptr() as jni::sys::jobject;
        if ptr.is_null() {
            return;
        }
        let mut env = match self.vm.attach_current_thread_permanently() {
            Ok(e) => e,
            Err(_) => return,
        };
        let activity = unsafe { JObject::from_raw(ptr) };
        match env.new_global_ref(&activity) {
            Ok(g) => {
                self.activity = g;
                drop(env);
                self.call_void("init", "(Landroid/app/Activity;)V", true);
                eprintln!("zed-rust: Bridge activity refreshed");
            }
            Err(e) => {
                log_pending_exception(&mut env, "refresh_activity");
                eprintln!("zed-rust: refresh_activity failed: {e}");
            }
        }
    }

    fn with_env<R>(&self, f: impl FnOnce(&mut JNIEnv) -> Option<R>) -> Option<R> {
        // Attach once and stay attached: the android_main thread lives for
        // the whole process and every frame/poll calls into Java.
        let mut env = self.vm.attach_current_thread_permanently().ok()?;
        let r = f(&mut env);
        log_pending_exception(&mut env, "bridge call");
        r
    }

    fn call_void(&self, name: &str, sig: &str, with_activity: bool) {
        let ok = self.with_env(|env| {
            let class = self.class(env)?;
            let args: &[JValue] = if with_activity {
                &[JValue::Object(&self.activity)]
            } else {
                &[]
            };
            match env.call_static_method(class, name, sig, args) {
                Ok(_) => Some(()),
                Err(e) => {
                    if !log_pending_exception(env, name) {
                        eprintln!("zed-rust: JNI {name} failed: {e}");
                    }
                    None
                }
            }
        });
        if ok.is_none() {
            eprintln!("zed-rust: Bridge.{name} not delivered");
        }
    }

    fn call_string_arg(&self, name: &str, arg: &str) {
        let ok = self.with_env(|env| {
            let class = self.class(env)?;
            let jarg: JString = match env.new_string(arg) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("zed-rust: new_string({name}) failed: {e}");
                    return None;
                }
            };
            match env.call_static_method(
                class,
                name,
                "(Landroid/app/Activity;Ljava/lang/String;)V",
                &[JValue::Object(&self.activity), JValue::Object(&jarg)],
            ) {
                Ok(_) => Some(()),
                Err(e) => {
                    if !log_pending_exception(env, name) {
                        eprintln!("zed-rust: JNI {name} failed: {e}");
                    }
                    None
                }
            }
        });
        if ok.is_none() {
            eprintln!("zed-rust: Bridge.{name} not delivered");
        }
    }

    fn call_bool(&self, name: &str) -> Option<bool> {
        self.with_env(|env| {
            let class = self.class(env)?;
            match env.call_static_method(
                class,
                name,
                "(Landroid/app/Activity;)Z",
                &[JValue::Object(&self.activity)],
            ) {
                Ok(v) => v.z().ok(),
                Err(e) => {
                    if !log_pending_exception(env, name) {
                        eprintln!("zed-rust: JNI {name} failed: {e}");
                    }
                    None
                }
            }
        })
    }

    /// Start/restart the hidden-EditText IME session in the shim.
    /// The Java side only posts to the UI thread, so this JNI call
    /// never blocks the render loop on keyboard open/close.
    fn begin_text_input(&self, initial: &str, kind: TextInputKind) {
        let kind_int = match kind {
            TextInputKind::Sni => 0,    // Bridge.KIND_SNI
            TextInputKind::Search => 1, // Bridge.KIND_SEARCH
            // Desktop-only field (Windows proxy port); never shown on Android.
            TextInputKind::Port => 0,
        };
        let ok = self.with_env(|env| {
            let class = self.class(env)?;
            let jinitial: JString = env.new_string(initial).ok()?;
            match env.call_static_method(
                class,
                "beginTextInput",
                "(Landroid/app/Activity;Ljava/lang/String;I)V",
                &[
                    JValue::Object(&self.activity),
                    JValue::Object(&jinitial),
                    JValue::Int(kind_int),
                ],
            ) {
                Ok(_) => Some(()),
                Err(e) => {
                    if !log_pending_exception(env, "beginTextInput") {
                        eprintln!("zed-rust: JNI beginTextInput failed: {e}");
                    }
                    None
                }
            }
        });
        if ok.is_none() {
            eprintln!("zed-rust: Bridge.beginTextInput not delivered");
        }
    }

    /// Consume-once IME text: "" when unchanged since the last
    /// poll, else "version|done|text" (text verbatim remainder).
    /// Only called while a session is active (see `ime_session`),
    /// so an idle app makes zero of these JNI calls — battery and
    /// frame budget both untouched. While editing, the unchanged
    /// case is one lock+compare in Java and an empty-string
    /// conversion here, far below a 120fps frame slice.
    fn poll_text_input(&self) -> Option<String> {
        self.with_env(|env| {
            let class = self.class(env)?;
            let v = env
                .call_static_method(class, "pollTextInput", "()Ljava/lang/String;", &[])
                .ok()?
                .l()
                .ok()?;
            if v.is_null() {
                return Some(String::new());
            }
            let s: String = env.get_string(&JString::from(v)).ok()?.into();
            Some(s)
        })
    }

    /// "running|starting|ca|error\n<new log lines>"
    fn poll(&self) -> Option<String> {
        self.with_env(|env| {
            let class = self.class(env)?;
            let v = env
                .call_static_method(class, "pollState", "()Ljava/lang/String;", &[])
                .ok()?
                .l()
                .ok()?;
            if v.is_null() {
                return None;
            }
            let s: String = env.get_string(&JString::from(v)).ok()?.into();
            Some(s)
        })
    }
}

fn settings_path(app: &AndroidApp) -> Option<PathBuf> {
    app.internal_data_path().map(|p| p.join("zed-rust-settings.txt"))
}

#[no_mangle]
fn android_main(app: AndroidApp) {
    // Startup milestones go to logcat (tag RustStdoutStderr via
    // android-activity's stdio forwarder) so a device crash report
    // shows exactly how far startup got.
    std::panic::set_hook(Box::new(|info| {
        eprintln!("zed-rust: PANIC {info}");
    }));
    eprintln!("zed-rust: android_main start");
    let mut state = App::new();
    let settings_file = settings_path(&app);
    let mut bridge = Bridge::new(&app);
    let mut loaded = false;
    if let Some(path) = &settings_file {
        if let Ok(text) = std::fs::read_to_string(path) {
            state.load_settings(Settings::parse(&text));
            loaded = true;
        }
    }
    if !loaded {
        // First run: follow the system night mode (v6 always
        // started dark, despite the handover claiming otherwise).
        if let Some(night) = bridge.as_ref().and_then(|b| b.call_bool("nightMode")) {
            let mut s = Settings::default();
            s.dark = night;
            state.load_settings(s);
        }
    }
    let mut canvas: Option<Canvas> = None;
    let mut layer_canvas: Option<Canvas> = None;
    let mut upscaler: Option<Upscaler> = None;
    // GPU presenter + layer-texture cache state (v10). Any EGL/GLES
    // failure flips gpu_failed and the v9 software path takes over
    // for the rest of the process; never a crash.
    let mut gpu: Option<Gpu> = None;
    let mut gpu_failed = false;
    let mut main_key: Option<u64> = None;
    let mut search_tex_key: Option<u64> = None;
    let mut card_tex_key: Option<u64> = None;
    let mut layer_size: (usize, usize) = (0, 0);
    let mut was_waving = false;
    let mut wave_tab: Option<crate::ui::Tab> = None;
    let mut was_searching = false;
    let mut was_tg = false;
    let mut had_window = false;
    let mut ever_had_window = false;
    // Window size in pixels, for touch mapping (dp = raw * 360 /
    // window_w on both axes, independent of the render scale).
    let mut win_w = 0usize;
    let mut win_h: usize; // set from the window before first read
    let mut last_frame = Instant::now();
    let mut next_frame = Instant::now();
    // First platform poll after ~500ms: draw the first frame before
    // loading libzed_android.so via Core. After that the interval
    // is pacing::poll_interval_ms (fast while starting/running,
    // 5s when idle and disconnected).
    let mut next_poll = Instant::now() + Duration::from_millis(500);
    let mut last_platform_head: Option<String> = None;
    // Pacing state (v11, see pacing.rs): last touch/key/IME-text/
    // platform-change/resume, the current tier, and the key of the
    // last presented frame so identical ambient frames are not
    // re-presented.
    let mut last_activity = Instant::now();
    let mut cur_pace = Pace::Ambient60;
    let mut presented_key: Option<(u64, u64, u64, bool, (usize, usize), (usize, usize))> = None;
    let mut destroyed = false;
    let mut first_frame_posted = false;
    // A hidden-EditText IME session is live in the shim. Gates the
    // per-frame text poll (zero JNI while false) and the hardware
    // KeyEvent guard (the EditText owns text keys while true, so
    // applying them here too would double-type). Set/cleared when
    // Show/HideKeyboard actions are drained, i.e. exactly when the
    // Java session starts/ends. The user dismissing the IME does
    // not clear it — the session is still ours and a re-tap
    // restarts it; polling an unchanged session is near-free.
    let mut ime_session = false;

    while !destroyed {
        // Backgrounded / screen off (no window): block in
        // poll_events with no timeout until a lifecycle event.
        // No update, no draw, no platform/IME poll, no wakeups;
        // state is re-polled immediately on resume below.
        if app.native_window().is_none() {
            had_window = false;
            presented_key = None;
            app.poll_events(None, |event| {
                if let PollEvent::Main(MainEvent::Destroy) = event {
                    destroyed = true;
                }
            });
            if destroyed {
                break;
            }
            // Resume / window (re)created / resize: ambient motion
            // restarts, dt does not jump, platform state re-polls
            // at once, and the next frame always presents. The very
            // first window keeps the delayed first poll, so the
            // first frame draws before Core loads its library.
            last_activity = Instant::now();
            last_frame = Instant::now();
            next_frame = Instant::now();
            if ever_had_window {
                next_poll = Instant::now();
            }
            continue;
        }
        // Frame pacing: sleep in poll_events until the next frame
        // deadline or platform poll, whichever is sooner (tiers in
        // pacing.rs: 120Hz active, 60/30Hz ambient, idle-paused
        // sleeps until the 5s poll). Input and lifecycle events
        // wake the sleep immediately, so touch latency never waits
        // out a pacing deadline.
        let timeout = next_frame
            .min(next_poll)
            .saturating_duration_since(Instant::now());
        let mut main_event = false;
        let mut activity_event = false;
        app.poll_events(Some(timeout), |event| {
            if let PollEvent::Main(main) = event {
                match main {
                    MainEvent::Destroy => destroyed = true,
                    MainEvent::InputAvailable => {}
                    MainEvent::Resume { .. } | MainEvent::InitWindow { .. } => {
                        // A new or recreated Activity: android-activity hands
                        // out a fresh reference, so re-point the Java bridge at it.
                        main_event = true;
                        activity_event = true;
                    }
                    _ => main_event = true,
                }
            }
        });
        if destroyed {
            break;
        }
        if activity_event {
            if let Some(b) = bridge.as_mut() {
                b.refresh_activity(&app);
            }
        }
        if main_event {
            // Resize (keyboard adjustResize), focus, config: treat
            // as activity and force the next frame to present.
            last_activity = Instant::now();
            presented_key = None;
        }

        // A tap / key wakes an immediate frame (press feedback must
        // not wait for the ambient deadline). Moves wake too on the
        // GPU path, where the vsync swap still paces presentation,
        // so scroll follows the finger with no added deadline wait;
        // the software fallback keeps its 120Hz deadline for moves.
        // Any input is activity for the pacing tiers.
        let mut wake = false;
        let mut input_activity = false;
        let gpu_live = gpu.is_some() && had_window;
        if let Ok(mut iter) = app.input_events_iter() {
            loop {
                let handled = iter.next(|event| match event {
                    InputEvent::MotionEvent(motion) => {
                        input_activity = true;
                        if let Some(p) = motion.pointers().next() {
                            if win_w > 0 {
                                let x = p.raw_x() * 360.0 / win_w as f32;
                                let y = p.raw_y() * 360.0 / win_w as f32;
                                match motion.action() {
                                    MotionAction::Down => {
                                        state.touch_down(x, y);
                                        wake = true;
                                    }
                                    MotionAction::Move => {
                                        state.touch_move(x, y);
                                        if gpu_live {
                                            wake = true;
                                        }
                                    }
                                    MotionAction::Up => {
                                        state.touch_up(x, y);
                                        wake = true;
                                    }
                                    MotionAction::Cancel => {
                                        state.touch_cancel();
                                        wake = true;
                                    }
                                    _ => {}
                                }
                            }
                        }
                        android_activity::InputStatus::Handled
                    }
                    InputEvent::KeyEvent(key) => {
                        input_activity = true;
                        // Back dismisses card/search/editing when the
                        // UI consumes it; otherwise it must reach the
                        // system so the app can exit (v6 swallowed
                        // every key, Back included). Volume and other
                        // system keys likewise pass through untouched.
                        if key.key_code() == Keycode::Back {
                            if key.action() == KeyAction::Down && state.back() {
                                wake = true;
                                return android_activity::InputStatus::Handled;
                            }
                            return android_activity::InputStatus::Unhandled;
                        }
                        if ime_session && is_text_key(key.key_code()) {
                            // The hidden EditText has focus and the
                            // InputConnection: soft-keyboard text
                            // and hardware keys both land there and
                            // arrive via pollTextInput. Applying the
                            // KeyEvent here as well would double-type
                            // (some IMEs emit both). Back above is
                            // still handled; when the IME is visible
                            // the system usually consumes Back to
                            // hide it before it ever reaches us,
                            // leaving editing state consistent for a
                            // re-tap.
                            return android_activity::InputStatus::Handled;
                        }
                        if key.action() == KeyAction::Down {
                            wake = true;
                            match key.key_code() {
                                Keycode::Del => state.key_backspace(),
                                Keycode::Enter => state.key_enter(),
                                Keycode::Period => state.key_char('.'),
                                Keycode::Minus => state.key_char('-'),
                                Keycode::Space => state.key_char(' '),
                                kc => {
                                    let name = format!("{kc:?}");
                                    if let Some(ch) = name.strip_prefix("Keycode").and_then(|s| s.chars().next()) {
                                        if ch.is_ascii_alphanumeric() && name.len() == 8 {
                                            state.key_char(ch);
                                        }
                                    } else if name.len() == 1 {
                                        state.key_char(name.chars().next().unwrap());
                                    }
                                }
                            }
                        }
                        android_activity::InputStatus::Handled
                    }
                    _ => android_activity::InputStatus::Unhandled,
                });
                if !handled {
                    break;
                }
            }
        }

        if input_activity {
            last_activity = Instant::now();
        }

        // Drain UI actions to the platform, then poll IME text,
        // then drain again: applying polled text can itself emit
        // actions (Done -> HideKeyboard + SaveSettings), and those
        // must land this same frame, not after the next pacing
        // deadline. The second drain is an empty Vec walk in the
        // common case.
        if drain_actions(&mut state, &bridge, &settings_file, &mut ime_session) {
            // Start/Stop/Install CA was handed to the shim: poll the platform
            // state right away so the UI reflects the dialog/service promptly
            // instead of waiting out the idle 5s poll interval.
            next_poll = Instant::now();
        }
        if ime_session {
            if let Some(b) = &bridge {
                if let Some(text) = b.poll_text_input() {
                    if !text.is_empty() {
                        // "version|done|text"; text is the verbatim
                        // remainder ('|' / newlines inside it are
                        // safe with splitn(3)).
                        let mut parts = text.splitn(3, '|');
                        let _version = parts.next();
                        let done = parts.next() == Some("1");
                        if let Some(edit_text) = parts.next() {
                            if state.set_edit_text(edit_text, done) {
                                wake = true;
                                last_activity = Instant::now();
                            }
                        }
                    }
                }
            }
            if drain_actions(&mut state, &bridge, &settings_file, &mut ime_session) {
                next_poll = Instant::now();
            }
        }

        // Poll real platform state on the pacing schedule: 250ms
        // while starting, 500ms while running, 1s on the Log tab,
        // 5s idle/disconnected (pacing::poll_interval_ms). If the
        // state just became urgent (Start tapped, tab switched to
        // Log), pull a distant scheduled poll in so responsiveness
        // never waits out the slow interval.
        {
            let pi = Duration::from_millis(pacing::poll_interval_ms(
                state.conn,
                state.tab,
                cur_pace == Pace::IdlePaused,
            ));
            let cap = Instant::now() + pi;
            if next_poll > cap {
                next_poll = cap;
            }
        }
        if Instant::now() >= next_poll {
            if let Some(b) = &bridge {
                if let Some(text) = b.poll() {
                    let (head, log) = match text.split_once('\n') {
                        Some((h, l)) => (h, l),
                        None => (text.as_str(), ""),
                    };
                    let parts: Vec<&str> = head.splitn(4, '|').collect();
                    if parts.len() == 4 {
                        // A changed head (running/starting/CA/error)
                        // or new log lines is activity: wake a frame
                        // and restart the ambient window.
                        if last_platform_head.as_deref() != Some(head) || !log.is_empty() {
                            last_platform_head = Some(head.to_string());
                            last_activity = Instant::now();
                            wake = true;
                        }
                        state.set_platform_state(
                            parts[0] == "1",
                            parts[1] == "1",
                            parts[2] == "1",
                            parts[3],
                            log,
                        );
                    }
                }
            }
            next_poll = Instant::now()
                + Duration::from_millis(pacing::poll_interval_ms(
                    state.conn,
                    state.tab,
                    cur_pace == Pace::IdlePaused,
                ));
        }

        // Pacing tier for this iteration (pacing.rs). IdlePaused:
        // static, disconnected, untouched for a while — no update,
        // no raster, no present; sleep until input, a lifecycle
        // event, or the slow platform poll above.
        let now = Instant::now();
        let since_activity_ms = now.duration_since(last_activity).as_millis() as u64;
        let pace = pacing::pace(
            state.anim_state(),
            since_activity_ms,
            state.conn,
            state.tab,
            state.text_input_active(),
            state.search_info().is_some(),
        );
        cur_pace = pace;
        if pace == Pace::IdlePaused && !wake {
            next_frame = next_poll;
            continue;
        }
        // Not yet at the frame deadline and nothing woke us: loop
        // back into poll_events for the remaining timeout. This is
        // what caps redraws at the pacing rate.
        if !wake && now < next_frame {
            continue;
        }
        let frame_start = now;
        let dt = (frame_start - last_frame).as_secs_f32().clamp(0.0, 0.05);
        last_frame = frame_start;
        state.update(dt);
        // GPU Active120 frames are paced by the EGL vsync swap
        // alone (display refresh, 120Hz on Carter's phone): no
        // extra sleep, or sleep + vsync would halve the rate.
        // Ambient tiers and the software fallback keep a deadline.
        let interval = pacing::frame_interval(pace, gpu.is_some() && had_window)
            .unwrap_or(Duration::from_micros(16_667));
        // Force a raster+present every frame only at 120Hz, plus
        // the About marquee at its ambient 30Hz (its visual key
        // steps 1dp, which would judder at key-change rate, and
        // not under the Telegram card/search, where it is hidden).
        // Slower tiers rasterise/present only on visual-key change.
        let force_frame = pace == Pace::Active120
            || (pace == Pace::Ambient30
                && state.anim_state() == AnimState::Active
                && state.tab == crate::ui::Tab::About
                && !state.text_input_active()
                && state.telegram_info().is_none()
                && state.search_info().is_none());

        had_window = app.native_window().is_some();
        ever_had_window |= had_window;
        if let Some(window) = app.native_window() {
            win_w = (window.width().max(1) as usize).min(8192);
            win_h = (window.height().max(1) as usize).min(8192);

            // Scene resolution (v11, pacing.rs): native device
            // width settled/ambient (cached texture, pixel-sharp),
            // 810px on a 1080px phone while actively animating at
            // 120Hz, snapping back to native on settle. Sharpen is
            // zero at 1:1 and gentle below it.
            let cw = pacing::scene_w(win_w, pace);
            let ch = ((win_h as f32 * cw as f32 / win_w as f32).round() as usize).max(1);
            let dh = 360.0 * win_h as f32 / win_w as f32;
            let sharpen = pacing::sharpen_amount(cw, win_w);
            // Present only on visual change outside forced frames:
            // identical ambient frames are not re-rasterised or
            // re-presented (battery), while wave/card/search
            // progress (excluded from the keys) always presents.
            let frame_key = (
                state.visual_key(),
                state.search_key(),
                state.card_key(),
                state.heavy_anim(),
                (cw, ch),
                (win_w, win_h),
            );
            let overlay_animating = state.wave_info(dh).is_some()
                || matches!(state.telegram_info(), Some((a, _)) if a > 0.001 && a < 0.999)
                || matches!(state.search_info(), Some((a, _)) if a > 0.001 && a < 0.999);
            let skip_present =
                !force_frame && !overlay_animating && presented_key == Some(frame_key);
            let mut presented = skip_present;
            if !skip_present {
            // ---- GPU path (v10): cached scene textures composited
            // by GLES3 shaders, vsync-paced swap. Any failure drops
            // to the software path below for the rest of the process.
            if gpu.is_none() && !gpu_failed {
                gpu = Gpu::new(window.ptr().as_ptr() as *mut std::ffi::c_void, win_w, win_h);
                if gpu.is_none() {
                    gpu_failed = true;
                    eprintln!("zed-rust: GPU unavailable, software path");
                }
            }
            if let Some(g) = &mut gpu {
                if !g.set_window(window.ptr().as_ptr() as *mut std::ffi::c_void, win_w, win_h) {
                    eprintln!("zed-rust: GPU surface lost, software path");
                } else {
                    if layer_size != (cw, ch) {
                        layer_size = (cw, ch);
                        main_key = None;
                        search_tex_key = None;
                        card_tex_key = None;
                        was_waving = false;
                    }
                    match &mut canvas {
                        None => canvas = Some(Canvas::new(cw, ch)),
                        Some(cv) => cv.resize(cw, ch),
                    }
                    match &mut layer_canvas {
                        None => layer_canvas = Some(Canvas::new(cw, ch)),
                        Some(cv) => cv.resize(cw, ch),
                    }
                    let full = (0.0f32, 0.0f32, 360.0f32, dh);
                    let full_uv = (0.0f32, 0.0f32, 1.0f32, 1.0f32);
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let wave = state.wave_info(dh);
                        let tg = state.telegram_info();
                        let search = state.search_info();
                        let key = state.visual_key();
                        g.begin_frame(state.bg_rgb());
                        if let Some(w) = wave {
                            // Old page rasterised once per wave; the
                            // shader does push+blur+scale+fade+clip.
                            if !was_waving || wave_tab != Some(state.tab) {
                                if let Some(lc) = &mut layer_canvas {
                                    state.draw_gpu_old(lc);
                                    g.upload(TexSlot::Old, &lc.px, lc.w, lc.h);
                                }
                                wave_tab = Some(state.tab);
                            }
                            // New page (cascade + navbar pill animate).
                            if let Some(cv) = &mut canvas {
                                state.draw_gpu_main(cv, true);
                                g.upload(TexSlot::Main, &cv.px, cv.w, cv.h);
                                main_key = Some(key);
                            }
                            g.set_accent(state.accent_rgb());
                            g.set_sharpen(sharpen);
                            g.set_wave(w.cx, w.cy, w.r, w.force, w.t, w.k_old, w.blur_dp / 360.0);
                            g.quad(Some(TexSlot::Old), 1, full, full_uv, dh, w.old_alpha, true);
                            g.set_wave(w.cx, w.cy, w.r, w.force, w.t, w.s_new, 0.0);
                            g.quad(Some(TexSlot::Main), 2, full, full_uv, dh, 1.0, false);
                            g.quad(None, 4, full, full_uv, dh, 1.0, true);
                        } else if let Some((a, dark)) = tg {
                            // Main scene stays cached under the card;
                            // backdrop blur+dim is a shader pass.
                            if main_key != Some(key) || !g.has_tex(TexSlot::Main) {
                                if let Some(cv) = &mut canvas {
                                    state.draw_gpu_main(cv, false);
                                    g.upload(TexSlot::Main, &cv.px, cv.w, cv.h);
                                    main_key = Some(key);
                                }
                            }
                            let dim = if dark { 0.55 } else { 0.38 };
                            g.set_dim_blur(dim * a, 6.0 * a / 360.0);
                            g.quad(Some(TexSlot::Main), 3, full, full_uv, dh, 1.0, false);
                            // Card rasterised at rest once; GPU does
                            // rise (56dp) + scale 0.96->1 + fade.
                            let ck = state.card_key();
                            if card_tex_key != Some(ck) || !g.has_tex(TexSlot::Card) {
                                if let Some(lc) = &mut layer_canvas {
                                    state.draw_gpu_card_rest(lc);
                                    g.upload(TexSlot::Card, &lc.px, lc.w, lc.h);
                                    card_tex_key = Some(ck);
                                }
                            }
                            state.register_card_hits(dh);
                            let s = 0.96 + 0.04 * a;
                            let dy = (1.0 - a) * 56.0;
                            let pivot_y = dh - 96.0;
                            let rect = (
                                180.0 - 180.0 * s,
                                pivot_y - pivot_y * s + dy,
                                360.0 * s,
                                dh * s,
                            );
                            g.set_sharpen(sharpen);
                            g.quad(Some(TexSlot::Card), 0, rect, full_uv, dh, a, true);
                        } else if let Some((a, dark)) = search {
                            // Main scene cached; search scene cached
                            // by its own key; GPU slides it in.
                            if !was_searching && (main_key != Some(key) || !g.has_tex(TexSlot::Main)) {
                                if let Some(cv) = &mut canvas {
                                    state.draw_gpu_main(cv, false);
                                    g.upload(TexSlot::Main, &cv.px, cv.w, cv.h);
                                    main_key = Some(key);
                                }
                            }
                            let sk = state.search_key();
                            if search_tex_key != Some(sk) || !g.has_tex(TexSlot::Overlay) {
                                if let Some(lc) = &mut layer_canvas {
                                    state.draw_gpu_search(lc);
                                    g.upload(TexSlot::Overlay, &lc.px, lc.w, lc.h);
                                    search_tex_key = Some(sk);
                                }
                            }
                            g.set_sharpen(sharpen);
                            g.quad(Some(TexSlot::Main), 0, full, full_uv, dh, 1.0, false);
                            let veil = if dark { 0.0 } else { 245.0 / 255.0 };
                            g.set_solid((veil, veil, veil, 0.55 * a));
                            g.quad(None, 5, full, full_uv, dh, 1.0, true);
                            let dx = (1.0 - a) * 360.0;
                            g.quad(
                                Some(TexSlot::Overlay), 0,
                                (dx, 0.0, 360.0, dh), full_uv, dh, 1.0, false,
                            );
                        } else {
                            // Leaving wave/card/search: the cached
                            // main texture's hit rects are the modal
                            // ones, so force one re-raster to restore
                            // page hits even if pixels are unchanged.
                            if was_waving || was_searching || was_tg {
                                main_key = None;
                            }
                            // Normal: re-rasterise every forced frame
                            // (120Hz / marquee) or when the visual key
                            // changed; ambient frames present the
                            // cached texture with zero CPU raster.
                            if force_frame || main_key != Some(key) || !g.has_tex(TexSlot::Main) {
                                if let Some(cv) = &mut canvas {
                                    state.draw_gpu_main(cv, false);
                                    g.upload(TexSlot::Main, &cv.px, cv.w, cv.h);
                                    main_key = Some(key);
                                }
                            }
                            g.set_sharpen(sharpen);
                            g.quad(Some(TexSlot::Main), 0, full, full_uv, dh, 1.0, false);
                        }
                        was_waving = wave.is_some();
                        was_searching = search.is_some();
                        was_tg = tg.is_some();
                        g.present()
                    }));
                    match result {
                        Ok(true) => {
                            presented = true;
                            if !first_frame_posted {
                                first_frame_posted = true;
                                eprintln!("zed-rust: first GPU frame presented");
                            }
                        }
                        Ok(false) => {
                            eprintln!("zed-rust: GPU present failed, software path");
                        }
                        Err(_) => {
                            eprintln!("zed-rust: GPU frame panicked, software path");
                        }
                    }
                }
                if !presented {
                    // Drop EGL (releases the window) before the
                    // software lock below touches the same surface.
                    gpu = None;
                    gpu_failed = true;
                    main_key = None;
                    presented_key = None;
                }
            }

            // ---- Software fallback (v9 path, unchanged) ----
            if !presented {
            // v7 never set the window buffer format and blindly wrote
            // u32 pixels into whatever ANativeWindow_lock returned.
            // If the surface format is not 32-bit (e.g. RGB_565 on
            // some OEM themes), that write overruns the buffer and
            // segfaults on the first frame. Pin RGBA_8888 explicitly
            // and still verify the locked format before writing.
            if window.format() != HardwareBufferFormat::R8G8B8A8_UNORM {
                let _ = window.set_buffers_geometry(
                    0,
                    0,
                    Some(HardwareBufferFormat::R8G8B8A8_UNORM),
                );
            }
            // Full-resolution rendering at rest (crisp, and cheaper
            // than rasterising small + CPU-upscaling every frame).
            // During heavy full-screen animations (tab wave, modal
            // blur) it drops to 0.5x, bilinear-upscaled below.
            // bench11 (desktop, wave draw + upscale): 0.5x avg
            // 15.4ms vs 0.75x avg 23.5ms — the CPU upscale alone is
            // ~8.5ms at 1080x2400, so raising the heavy scale
            // cannot fit any frame budget; 0.5x stays. Motion masks
            // the softness and it returns to full resolution at rest,
            // and the pacing tiers / present-skip above apply here
            // too, so the fallback does not spin when idle.
            let (cw, ch) = render_size(win_w, win_h, state.heavy_anim());
            match &mut canvas {
                None => {
                    canvas = Some(Canvas::new(cw, ch));
                    eprintln!("zed-rust: first window {win_w}x{win_h}, render {cw}x{ch}");
                }
                Some(cv) => cv.resize(cw, ch),
            }
            if cw == win_w && ch == win_h {
                upscaler = None;
            } else if !matches!(&upscaler, Some(u) if u.matches(win_w, win_h, cw, ch)) {
                upscaler = Some(Upscaler::new(win_w, win_h, cw, ch));
            }
            if let Some(cv) = &mut canvas {
                // A panic in one frame must not kill the process:
                // log it and keep the loop (and lifecycle) alive.
                let draw_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    state.draw(cv);
                }));
                if draw_result.is_err() {
                    eprintln!("zed-rust: draw panicked, frame skipped");
                } else if let Ok(mut guard) = window.lock(None) {
                    let fmt = guard.format();
                    let bits = guard.bits();
                    if !bits.is_null()
                        && matches!(
                            fmt,
                            HardwareBufferFormat::R8G8B8A8_UNORM
                                | HardwareBufferFormat::R8G8B8X8_UNORM
                        )
                    {
                        let stride = guard.stride();
                        let bw = guard.width().min(win_w).min(stride);
                        let bh = guard.height().min(win_h);
                        let bits = bits as *mut u32;
                        if let Some(up) = &mut upscaler {
                            up.upscale(&cv.px, cv.w, cv.h, bits, stride, bw, bh);
                        } else {
                            let bw = bw.min(cv.w);
                            let bh = bh.min(cv.h);
                            for y in 0..bh {
                                unsafe {
                                    let dst = bits.add(y * stride);
                                    let src = cv.px.as_ptr().add(y * cv.w);
                                    std::ptr::copy_nonoverlapping(src, dst, bw);
                                }
                            }
                        }
                        presented = true;
                        if !first_frame_posted {
                            first_frame_posted = true;
                            eprintln!("zed-rust: first frame posted");
                        }
                    } else {
                        eprintln!("zed-rust: unexpected window format {fmt:?}, frame skipped");
                    }
                }
            }
            }
            if presented {
                presented_key = Some(frame_key);
            }
            } // if !skip_present
        }
        // Next deadline one interval after this frame started; if
        // the frame overran, one interval from now (no catch-up
        // burst). The remainder is slept in poll_events above.
        let after = Instant::now();
        next_frame = frame_start + interval;
        if next_frame <= after {
            next_frame = after + interval;
        }
    }
}

/// Drain queued UI actions to the platform shim / settings file.
/// `ime_session` mirrors whether a hidden-EditText session is live
/// in the shim (see android_main). Returns true when an action that
/// changes platform state was delivered to the shim (Start / Stop /
/// Install certificate), so the caller can poll the platform at once.
fn drain_actions(
    state: &mut App,
    bridge: &Option<Bridge>,
    settings_file: &Option<PathBuf>,
    ime_session: &mut bool,
) -> bool {
    let mut poll_now = false;
    for action in state.actions.drain(..) {
        match action {
            Action::StartVpn { sni } => {
                poll_now = true;
                match bridge {
                    Some(b) => b.call_string_arg("startVpn", &sni),
                    None => eprintln!("zed-rust: StartVpn dropped: Java bridge unavailable"),
                }
            }
            Action::StopVpn => {
                poll_now = true;
                match bridge {
                    Some(b) => b.call_void("stopVpn", "(Landroid/app/Activity;)V", true),
                    None => eprintln!("zed-rust: StopVpn dropped: Java bridge unavailable"),
                }
            }
            Action::InstallCa => {
                poll_now = true;
                match bridge {
                    Some(b) => b.call_void("installCa", "(Landroid/app/Activity;)V", true),
                    None => eprintln!("zed-rust: InstallCa dropped: Java bridge unavailable"),
                }
            }
            Action::CopyText(text) => {
                if let Some(b) = bridge {
                    b.call_string_arg("copyText", &text);
                }
            }
            Action::OpenUrl(url) => {
                if let Some(b) = bridge {
                    b.call_string_arg("openUrl", &url);
                }
            }
            Action::ShowKeyboard { initial, kind } => {
                if let Some(b) = bridge {
                    b.begin_text_input(&initial, kind);
                    *ime_session = true;
                }
            }
            Action::HideKeyboard => {
                if let Some(b) = bridge {
                    b.call_void("hideKeyboard", "(Landroid/app/Activity;)V", true);
                }
                *ime_session = false;
            }
            // Desktop-only action (Windows system proxy / port); Android has no
            // desktop section so nothing to persist.
            Action::SaveDesktop { .. } => {}
            Action::SaveSettings(s) => {
                if let Some(path) = settings_file {
                    // Atomic replace: a kill mid-write must not
                    // leave a truncated settings file behind.
                    let tmp = path.with_extension("txt.tmp");
                    if std::fs::write(&tmp, s.serialize()).is_ok() {
                        let _ = std::fs::rename(&tmp, path);
                    }
                }
            }
        }
    }
    poll_now
}

/// Keys that produce/edit text, mirroring the `key_char` dispatch
/// in the input loop. While an IME session is live these belong to
/// the hidden EditText; everything else (volume, etc.) keeps its
/// existing handling.
fn is_text_key(kc: Keycode) -> bool {
    match kc {
        Keycode::Del
        | Keycode::Enter
        | Keycode::Period
        | Keycode::Minus
        | Keycode::Space => true,
        kc => {
            let name = format!("{kc:?}");
            match name.strip_prefix("Keycode").and_then(|s| s.chars().next()) {
                Some(ch) => ch.is_ascii_alphanumeric() && name.len() == 8,
                None => name.len() == 1,
            }
        }
    }
}

/// Internal render size: full resolution, 0.5x during heavy
/// animations on windows wider than 720px.
fn render_size(win_w: usize, win_h: usize, heavy: bool) -> (usize, usize) {
    if win_w <= 720 || !heavy {
        (win_w, win_h)
    } else {
        let f = 0.5;
        (
            ((win_w as f32 * f).round() as usize).max(1),
            ((win_h as f32 * f).round() as usize).max(1),
        )
    }
}
