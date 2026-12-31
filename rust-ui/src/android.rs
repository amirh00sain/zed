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
use jni::objects::{JClass, JObject, JString, JValue};
use jni::{JNIEnv, JavaVM};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Cached `app.zed.proxy.rust.Bridge` class (global ref).
///
/// v7 looked the class up with `FindClass` from the native
/// `android_main` thread on every call. JNI `FindClass` from a native
/// thread with no Java frame on the stack uses the *system* class
/// loader, which cannot see app classes in classes.dex — every lookup
/// failed with NoClassDefFoundError, so the whole Java shim (poll,
/// Start, CA install, clipboard, keyboard) was unreachable from Rust.
/// (android-activity's own glue documents exactly this trap.)
///
/// Fix: resolve the class once through the Activity's own class
/// loader (`activity.getClass().getClassLoader().loadClass(...)`),
/// which works from any thread, and cache it as a global ref. The
/// same resolution also runs in `android_on_create`, on the Java main
/// thread during onCreate, where the app class loader is in scope.
static BRIDGE_CLASS: OnceLock<jni::objects::GlobalRef> = OnceLock::new();

fn resolve_bridge_class(env: &mut JNIEnv, activity: &JObject) -> Option<jni::objects::GlobalRef> {
    if let Some(c) = BRIDGE_CLASS.get() {
        return Some(c.clone());
    }
    // activity.getClass().getClassLoader()
    let activity_class = env.get_object_class(activity).ok()?;
    let loader = env
        .call_method(&activity_class, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])
        .ok()?
        .l()
        .ok()?;
    if loader.is_null() {
        return None;
    }
    let name = env.new_string("app.zed.proxy.rust.Bridge").ok()?;
    let class = env
        .call_method(
            &loader,
            "loadClass",
            "(Ljava/lang/String;)Ljava/lang/Class;",
            &[JValue::Object(&name)],
        )
        .ok()?
        .l()
        .ok()?;
    if class.is_null() {
        return None;
    }
    let global = env.new_global_ref(&class).ok()?;
    let _ = BRIDGE_CLASS.set(global.clone());
    eprintln!("zed-rust: Bridge class resolved via activity class loader");
    Some(global)
}

/// Called by android-activity on the Java main thread inside
/// Activity.onCreate, before android_main starts. Prime the Bridge
/// class cache here, where FindClass would also work, so the native
/// thread never has to look the class up cold.
#[no_mangle]
fn android_on_create(state: &android_activity::OnCreateState) {
    eprintln!("zed-rust: android_on_create");
    if let Ok(vm) = unsafe { JavaVM::from_raw(state.vm_as_ptr() as *mut jni::sys::JavaVM) } {
        if let Ok(mut env) = vm.attach_current_thread() {
            let activity =
                unsafe { JObject::from_raw(state.activity_as_ptr() as jni::sys::jobject) };
            let _ = resolve_bridge_class(&mut env, &activity);
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
        }
    }
}

struct Bridge {
    vm: JavaVM,
    activity: jni::objects::GlobalRef,
    class: jni::objects::GlobalRef,
}

impl Bridge {
    fn new(app: &AndroidApp) -> Option<Bridge> {
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr() as *mut jni::sys::JavaVM) }.ok()?;
        let activity = {
            let env = vm.attach_current_thread().ok()?;
            let activity = unsafe { JObject::from_raw(app.activity_as_ptr() as jni::sys::jobject) };
            env.new_global_ref(activity).ok()?
        };
        let class = {
            let mut env = vm.attach_current_thread().ok()?;
            let activity_obj =
                unsafe { JObject::from_raw(app.activity_as_ptr() as jni::sys::jobject) };
            let class = resolve_bridge_class(&mut env, &activity_obj);
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
            class?
        };
        let bridge = Bridge { vm, activity, class };
        bridge.call_void("init", "(Landroid/app/Activity;)V", true);
        eprintln!("zed-rust: Bridge ready");
        Some(bridge)
    }

    fn with_env<R>(&self, f: impl FnOnce(&mut JNIEnv) -> Option<R>) -> Option<R> {
        let mut env = self.vm.attach_current_thread().ok()?;
        let r = f(&mut env);
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
        r
    }

    fn call_void(&self, name: &str, sig: &str, with_activity: bool) {
        self.with_env(|env| {
            let class = unsafe { JClass::from_raw(self.class.as_raw()) };
            let args: &[JValue] = if with_activity {
                &[JValue::Object(&self.activity)]
            } else {
                &[]
            };
            env.call_static_method(class, name, sig, args).ok()?;
            Some(())
        });
    }

    fn call_string_arg(&self, name: &str, arg: &str) {
        self.with_env(|env| {
            let class = unsafe { JClass::from_raw(self.class.as_raw()) };
            let jarg: JString = env.new_string(arg).ok()?;
            env.call_static_method(
                class,
                name,
                "(Landroid/app/Activity;Ljava/lang/String;)V",
                &[JValue::Object(&self.activity), JValue::Object(&jarg)],
            )
            .ok()?;
            Some(())
        });
    }

    fn call_bool(&self, name: &str) -> Option<bool> {
        self.with_env(|env| {
            let class = unsafe { JClass::from_raw(self.class.as_raw()) };
            env.call_static_method(
                class,
                name,
                "(Landroid/app/Activity;)Z",
                &[JValue::Object(&self.activity)],
            )
            .ok()?
            .z()
            .ok()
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
        self.with_env(|env| {
            let class = unsafe { JClass::from_raw(self.class.as_raw()) };
            let jinitial: JString = env.new_string(initial).ok()?;
            env.call_static_method(
                class,
                "beginTextInput",
                "(Landroid/app/Activity;Ljava/lang/String;I)V",
                &[
                    JValue::Object(&self.activity),
                    JValue::Object(&jinitial),
                    JValue::Int(kind_int),
                ],
            )
            .ok()?;
            Some(())
        });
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
            let class = unsafe { JClass::from_raw(self.class.as_raw()) };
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
            let class = unsafe { JClass::from_raw(self.class.as_raw()) };
            let v = env
                .call_static_method(class, "pollState", "()Ljava/lang/String;", &[])
                .ok()?
                .l()
                .ok()?;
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
    let bridge = Bridge::new(&app);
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
        app.poll_events(Some(timeout), |event| {
            if let PollEvent::Main(main) = event {
                if matches!(main, MainEvent::Destroy) {
                    destroyed = true;
                } else if !matches!(main, MainEvent::InputAvailable) {
                    main_event = true;
                }
            }
        });
        if destroyed {
            break;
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
        drain_actions(&mut state, &bridge, &settings_file, &mut ime_session);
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
            drain_actions(&mut state, &bridge, &settings_file, &mut ime_session);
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
/// in the shim (see android_main).
fn drain_actions(
    state: &mut App,
    bridge: &Option<Bridge>,
    settings_file: &Option<PathBuf>,
    ime_session: &mut bool,
) {
    for action in state.actions.drain(..) {
        match action {
            Action::StartVpn { sni } => {
                if let Some(b) = bridge {
                    b.call_string_arg("startVpn", &sni);
                }
            }
            Action::StopVpn => {
                if let Some(b) = bridge {
                    b.call_void("stopVpn", "(Landroid/app/Activity;)V", true);
                }
            }
            Action::InstallCa => {
                if let Some(b) = bridge {
                    b.call_void("installCa", "(Landroid/app/Activity;)V", true);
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
