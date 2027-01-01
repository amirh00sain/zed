//! ZED for Windows.
//!
//! Same Rust UI as the Android app (`zed-rust-ui`: HyperSpring design,
//! animations, dark/light, coral/icon-blue accent, model-33 logo,
//! Telegram card), presented as a wide desktop layout (left sidebar
//! navigation + multi-column content, 1180x760 landscape) in a Win32
//! window and
//! wired to the real desktop core (`zed_core`): local proxy with DoH
//! resolution and the SNI-shield fallback, Windows system proxy
//! (WinINET registry, restored on stop/exit) and CA install into the
//! current-user Root store via certutil (Windows asks to confirm).
//!
//! No fake controls: every row acts on the real core/settings.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {
    eprintln!("ZED Windows shell: build for x86_64-pc-windows-msvc (see scripts/build-windows.sh)");
}

#[cfg(windows)]
fn main() {
    win::run();
}

#[cfg(windows)]
mod win {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use tokio::sync::watch;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, CreateBitmap, DeleteObject, EndPaint, InvalidateRect, StretchDIBits,
        BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, PAINTSTRUCT, SRCCOPY,
    };
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::HiDpi::{
        GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_BACK,
        VK_ESCAPE, VK_RETURN,
    };
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    use zed_core::config;
    use zed_core::session::{self, Shared, Status};
    use zed_core::{ca, sysproxy, trust};
    use zed_rust_ui::canvas::Canvas;
    use zed_rust_ui::model::Settings as UiSettings;
    use zed_rust_ui::ui::{Action, App};

    const CLASS_NAME: &str = "ZEDWindowsUI";
    const LOGO_PNG: &[u8] = include_bytes!("../../rust-ui/assets/logo-model33.png");

    /// `WM_MOUSELEAVE` (0x02A3) is not exported by windows-sys 0.59's
    /// WindowsAndMessaging module. Writing it as an identifier in the
    /// wnd_proc match made it a catch-all variable binding, so every
    /// arm after it — mouse-up, wheel, keys, WM_GETMINMAXINFO,
    /// WM_CLOSE, WM_DESTROY and DefWindowProc — was unreachable: on
    /// Windows clicks never completed (buttons did nothing), typing
    /// was ignored and the window could not be closed. Declaring the
    /// real value keeps it a constant pattern.
    const WM_MOUSELEAVE: u32 = 0x02A3;

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    struct Shell {
        app: App,
        canvas: Canvas,
        bgra: Vec<u32>,
        core: config::Settings,
        shared: Arc<Mutex<Shared>>,
        stop_tx: Option<watch::Sender<bool>>,
        session_thread: Option<std::thread::JoinHandle<()>>,
        ca_installed: bool,
        last_frame: Instant,
        last_draw: Instant,
        mouse_down: bool,
        dirty: bool,
    }

    impl Shell {
        fn new() -> Shell {
            let core = config::load();
            let mut app = App::new();
            // UI settings (theme/accent/SNI) persist beside the core
            // settings in %APPDATA%\zed; SNI mirrors the core config.
            let ui_path = config::config_dir().join("ui-settings.txt");
            let mut ui = std::fs::read_to_string(&ui_path)
                .map(|t| UiSettings::parse(&t))
                .unwrap_or_default();
            ui.sni = core.sni.clone();
            app.load_settings(ui);
            app.load_desktop(core.sysproxy, core.port);
            app.set_wide(true);
            let mut canvas = Canvas::new(1180, 760);
            canvas.set_design_width(1180.0);
            Shell {
                app,
                canvas,
                bgra: Vec::new(),
                core,
                shared: Arc::new(Mutex::new(Shared::default())),
                stop_tx: None,
                session_thread: None,
                ca_installed: ca_marker_installed(),
                last_frame: Instant::now(),
                last_draw: Instant::now() - Duration::from_secs(1),
                mouse_down: false,
                dirty: true,
            }
        }

        fn save_core(&self) {
            let _ = config::save(&self.core);
        }

        fn start(&mut self) {
            if self.session_thread.is_some() {
                return;
            }
            self.core.sni = self.app.settings.sni.clone();
            self.save_core();
            let (tx, rx) = watch::channel(false);
            self.stop_tx = Some(tx);
            let shared = self.shared.clone();
            let log = session::make_log(shared.clone());
            let settings = self.core.clone();
            if let Ok(mut s) = shared.lock() {
                s.status = Status::Starting;
            }
            self.session_thread = Some(std::thread::spawn(move || {
                session::run(settings, rx, log, shared);
            }));
        }

        fn stop(&mut self) {
            if let Some(tx) = &self.stop_tx {
                let _ = tx.send(true);
            }
        }

        fn install_ca(&mut self) {
            let shared = self.shared.clone();
            std::thread::spawn(move || {
                let log = session::make_log(shared);
                match ca::load_ca() {
                    Ok((_issuer, path)) => {
                        // Windows shows its own confirmation for the
                        // current-user Root store (no admin needed).
                        trust::ensure_installed(&path, true, &log);
                    }
                    Err(e) => log(format!("CA: {e}")),
                }
            });
        }

        fn drain_actions(&mut self, hwnd: HWND) {
            let actions: Vec<Action> = std::mem::take(&mut self.app.actions);
            for action in actions {
                match action {
                    Action::StartVpn { .. } => self.start(),
                    Action::StopVpn => self.stop(),
                    Action::InstallCa => self.install_ca(),
                    Action::CopyText(text) => copy_to_clipboard(hwnd, &text),
                    Action::SaveSettings(s) => {
                        self.core.sni = s.sni.clone();
                        self.save_core();
                        let dir = config::config_dir();
                        let _ = std::fs::create_dir_all(&dir);
                        let _ = std::fs::write(dir.join("ui-settings.txt"), s.serialize());
                    }
                    Action::SaveDesktop { sysproxy: on, port } => {
                        self.core.sysproxy = on;
                        self.core.port = port;
                        self.save_core();
                        // Apply the system-proxy toggle live while running.
                        let running = matches!(
                            self.shared.lock().map(|s| s.status.clone()),
                            Ok(Status::Running(_))
                        );
                        if running {
                            if on {
                                let _ = sysproxy::enable(port);
                            } else {
                                sysproxy::disable();
                            }
                        }
                    }
                    Action::OpenUrl(url) => open_url(&url),
                    // Real keyboard on Windows: nothing to show/hide.
                    Action::ShowKeyboard { .. } | Action::HideKeyboard => {}
                }
            }
        }

        fn poll_core(&mut self) {
            let (running, starting, error, new_log) = {
                let mut s = match self.shared.lock() {
                    Ok(s) => s,
                    Err(_) => return,
                };
                let (running, starting, error) = match &s.status {
                    Status::Running(_) => (true, false, String::new()),
                    Status::Starting | Status::Stopping => (false, true, String::new()),
                    Status::Failed(e) => (false, false, e.clone()),
                    Status::Idle => (false, false, String::new()),
                };
                let lines: Vec<String> = s.log.drain(..).collect();
                (running, starting, error, lines.join("\n"))
            };
            if !running && !starting && self.session_thread.is_some() {
                if let Some(t) = self.session_thread.take() {
                    if t.is_finished() {
                        let _ = t.join();
                        self.stop_tx = None;
                    } else {
                        self.session_thread = Some(t);
                    }
                }
            }
            self.ca_installed = ca_marker_installed();
            self.app
                .set_platform_state(running, starting, self.ca_installed, &error, &new_log);
            if !new_log.is_empty() {
                self.dirty = true;
            }
        }

        fn frame(&mut self, hwnd: HWND) {
            let now = Instant::now();
            let dt = (now - self.last_frame).as_secs_f32().min(0.1);
            self.last_frame = now;
            self.poll_core();
            self.app.update(dt);
            self.drain_actions(hwnd);
            // Idle: no full redraws. Ambient motion (dots/pulse)
            // refreshes at 2fps; interaction/animation every frame.
            if !self.dirty
                && !self.app.is_animating()
                && now.duration_since(self.last_draw) < Duration::from_millis(500)
            {
                return;
            }
            self.last_draw = now;
            self.app.draw(&mut self.canvas);
            // Canvas packs RGBA in a u32 (r|g<<8|b<<16|a<<24); the
            // DIB wants BGRA bytes. Swap R/B once per presented frame.
            self.bgra.resize(self.canvas.px.len(), 0);
            for (dst, src) in self.bgra.iter_mut().zip(self.canvas.px.iter()) {
                let p = *src;
                *dst = (p & 0xff00_ff00) | ((p & 0x00ff_0000) >> 16) | ((p & 0x0000_00ff) << 16);
            }
            self.dirty = false;
            unsafe {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
        }

        fn shutdown(&mut self) {
            self.stop();
            sysproxy::disable();
            if let Some(t) = self.session_thread.take() {
                // Give the session a moment to restore the proxy.
                let deadline = Instant::now() + Duration::from_millis(1500);
                while !t.is_finished() && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(20));
                }
                if t.is_finished() {
                    let _ = t.join();
                }
            }
        }
    }

    fn ca_marker_installed() -> bool {
        let dir = config::config_dir();
        let pem = std::fs::read_to_string(dir.join("ca.crt.pem")).unwrap_or_default();
        !pem.is_empty()
            && std::fs::read_to_string(dir.join("ca.installed"))
                .map(|m| m == pem)
                .unwrap_or(false)
    }

    fn copy_to_clipboard(hwnd: HWND, text: &str) {
        unsafe {
            if OpenClipboard(hwnd) == 0 {
                return;
            }
            EmptyClipboard();
            let w = wide(text);
            let bytes = w.len() * 2;
            let mem = GlobalAlloc(GMEM_MOVEABLE, bytes);
            if !mem.is_null() {
                let ptr = GlobalLock(mem) as *mut u16;
                if !ptr.is_null() {
                    std::ptr::copy_nonoverlapping(w.as_ptr(), ptr, w.len());
                    GlobalUnlock(mem);
                    // CF_UNICODETEXT = 13
                    SetClipboardData(13, mem as _);
                }
            }
            CloseClipboard();
        }
    }

    fn open_url(url: &str) {
        let op = wide("open");
        let target = wide(url);
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            );
        }
    }

    fn make_icon() -> HICON {
        // Model-33 logo PNG -> HICON (same artwork as Android).
        let decoder = png::Decoder::new(std::io::Cursor::new(LOGO_PNG));
        let mut reader = match decoder.read_info() {
            Ok(r) => r,
            Err(_) => return std::ptr::null_mut(),
        };
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let info = match reader.next_frame(&mut buf) {
            Ok(i) => i,
            Err(_) => return std::ptr::null_mut(),
        };
        let (w, h) = (info.width as i32, info.height as i32);
        // PNG RGBA -> BGRA for the icon bitmap.
        for px in buf.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        unsafe {
            let color: HBITMAP = CreateBitmap(w, h, 1, 32, buf.as_ptr() as *const _);
            let mask_bits = vec![0u8; ((w + 15) / 16 * 2 * h) as usize];
            let mask: HBITMAP = CreateBitmap(w, h, 1, 1, mask_bits.as_ptr() as *const _);
            let ii = ICONINFO {
                fIcon: 1,
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask,
                hbmColor: color,
            };
            let icon = CreateIconIndirect(&ii);
            DeleteObject(color as _);
            DeleteObject(mask as _);
            icon
        }
    }

    fn shell_from(hwnd: HWND) -> Option<&'static mut Shell> {
        unsafe {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Shell;
            if ptr.is_null() {
                None
            } else {
                Some(&mut *ptr)
            }
        }
    }

    fn to_dp(shell: &Shell, x: i32, y: i32) -> (f32, f32) {
        (x as f32 / shell.canvas.scale, y as f32 / shell.canvas.scale)
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_CREATE => {
                let shell = Box::new(Shell::new());
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(shell) as isize);
                0
            }
            WM_SIZE => {
                if let Some(shell) = shell_from(hwnd) {
                    let w = (lparam & 0xffff) as usize;
                    let h = ((lparam >> 16) & 0xffff) as usize;
                    if w > 0 && h > 0 {
                        shell.canvas.resize(w, h);
                        // dp = logical pixels: design width follows
                        // the window, scaled by monitor DPI so text
                        // stays physical-size on hi-DPI displays.
                        let dpi = GetDpiForWindow(hwnd).max(96) as f32;
                        shell.canvas.set_design_width(w as f32 / (dpi / 96.0));
                        shell.dirty = true;
                    }
                }
                0
            }
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let hdc: HDC = BeginPaint(hwnd, &mut ps);
                if let Some(shell) = shell_from(hwnd) {
                    let (w, h) = (shell.canvas.w as i32, shell.canvas.h as i32);
                    if !shell.bgra.is_empty() {
                        let mut bmi: BITMAPINFO = std::mem::zeroed();
                        bmi.bmiHeader = BITMAPINFOHEADER {
                            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                            biWidth: w,
                            biHeight: -h, // top-down
                            biPlanes: 1,
                            biBitCount: 32,
                            biCompression: BI_RGB,
                            ..std::mem::zeroed()
                        };
                        StretchDIBits(
                            hdc,
                            0,
                            0,
                            w,
                            h,
                            0,
                            0,
                            w,
                            h,
                            shell.bgra.as_ptr() as *const _,
                            &bmi,
                            DIB_RGB_COLORS,
                            SRCCOPY,
                        );
                    }
                }
                EndPaint(hwnd, &ps);
                0
            }
            WM_LBUTTONDOWN => {
                if let Some(shell) = shell_from(hwnd) {
                    SetCapture(hwnd);
                    shell.mouse_down = true;
                    let (x, y) = to_dp(shell, lparam as i16 as i32, (lparam >> 16) as i16 as i32);
                    shell.app.touch_down(x, y);
                    shell.dirty = true;
                }
                0
            }
            WM_MOUSEMOVE => {
                if let Some(shell) = shell_from(hwnd) {
                    let (x, y) =
                        to_dp(shell, lparam as i16 as i32, (lparam >> 16) as i16 as i32);
                    shell.app.hover_move(x, y);
                    shell.dirty = true;
                    // hand cursor over live controls
                    let cursor = if shell.app.hit_at(x, y) { IDC_HAND } else { IDC_ARROW };
                    SetCursor(LoadCursorW(std::ptr::null_mut(), cursor));
                    let mut tme: TRACKMOUSEEVENT = std::mem::zeroed();
                    tme.cbSize = std::mem::size_of::<TRACKMOUSEEVENT>() as u32;
                    tme.dwFlags = TME_LEAVE;
                    tme.hwndTrack = hwnd;
                    TrackMouseEvent(&mut tme);
                    if shell.mouse_down {
                        shell.app.touch_move(x, y);
                    }
                }
                0
            }
            WM_MOUSELEAVE => {
                if let Some(shell) = shell_from(hwnd) {
                    shell.app.hover_clear();
                    shell.dirty = true;
                }
                0
            }
            WM_LBUTTONUP => {
                if let Some(shell) = shell_from(hwnd) {
                    ReleaseCapture();
                    shell.mouse_down = false;
                    let (x, y) = to_dp(shell, lparam as i16 as i32, (lparam >> 16) as i16 as i32);
                    shell.app.touch_up(x, y);
                    shell.dirty = true;
                }
                0
            }
            WM_MOUSEWHEEL => {
                if let Some(shell) = shell_from(hwnd) {
                    let delta = ((wparam >> 16) & 0xffff) as i16 as f32;
                    // 120 units per notch -> ~72dp, like a brisk swipe.
                    shell.app.wheel_scroll(-delta / 120.0 * 72.0);
                    shell.dirty = true;
                }
                0
            }
            WM_CHAR => {
                if let Some(shell) = shell_from(hwnd) {
                    if let Some(ch) = char::from_u32(wparam as u32) {
                        if !ch.is_control() {
                            shell.app.key_char(ch);
                            shell.dirty = true;
                        }
                    }
                }
                0
            }
            WM_KEYDOWN => {
                if let Some(shell) = shell_from(hwnd) {
                    match wparam as u16 {
                        VK_BACK => shell.app.key_backspace(),
                        VK_RETURN => shell.app.key_enter(),
                        VK_ESCAPE => {
                            shell.app.back();
                        }
                        _ => {}
                    }
                    shell.dirty = true;
                }
                0
            }
            WM_GETMINMAXINFO => {
                let mmi = &mut *(lparam as *mut MINMAXINFO);
                mmi.ptMinTrackSize.x = 900;
                mmi.ptMinTrackSize.y = 600;
                0
            }
            WM_CLOSE => {
                if let Some(shell) = shell_from(hwnd) {
                    shell.shutdown();
                }
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    pub fn run() {
        rustls::crypto::ring::default_provider()
            .install_default()
            .expect("crypto provider");
        unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            // Single instance: a second launch would fight over the
            // proxy port / system proxy.
            let mutex_name = wide("ZEDWindowsSingleInstance");
            let mutex = CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr());
            if !mutex.is_null()
                && windows_sys::Win32::Foundation::GetLastError() == 183
            // ERROR_ALREADY_EXISTS
            {
                return;
            }

            let instance = GetModuleHandleW(std::ptr::null());
            let class = wide(CLASS_NAME);
            let icon = make_icon();
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: instance,
                hIcon: icon,
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
                hIconSm: icon,
            };
            RegisterClassExW(&wc);

            // Wide desktop client area, resizable (layout adapts).
            let mut rect = RECT { left: 0, top: 0, right: 1180, bottom: 760 };
            let style = WS_OVERLAPPEDWINDOW;
            AdjustWindowRect(&mut rect, style, 0);
            let title = wide("ZED");
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                style | WS_VISIBLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                rect.right - rect.left,
                rect.bottom - rect.top,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                return;
            }
            // Minimum size so the design stays usable.
            let mut msg: MSG = std::mem::zeroed();
            loop {
                let mut had_msg = false;
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    had_msg = true;
                    if msg.message == WM_QUIT {
                        return;
                    }
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                let (animating, dirty) = match shell_from(hwnd) {
                    Some(shell) => {
                        shell.frame(hwnd);
                        (shell.app.is_animating(), shell.dirty)
                    }
                    None => (false, false),
                };
                let _ = dirty;
                // 120Hz-capable pacing while animating/interacting;
                // near-zero CPU when idle (battery).
                let wait = if had_msg || animating {
                    Duration::from_millis(8)
                } else {
                    Duration::from_millis(120)
                };
                std::thread::sleep(wait);
            }
        }
    }
}
