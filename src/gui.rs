// The window. Aether-style layout: top status bar, numbered sidebar, content pane.
// Background work (proxy session, update check, download) runs on threads and writes into
// shared state; a single polling task copies that state into Dioxus signals.

use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dioxus::prelude::*;
use tokio::sync::watch;

use crate::config::{self, Settings};
use crate::help::{self, Lang};
use crate::session::{self, Shared, Status};
use crate::{VERSION, ca, trust, update};

const CSS: &str = include_str!("style.css");

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Tunnel,
    Connection,
    Log,
    Help,
    About,
}

const NAV: [(Page, &str); 5] = [
    (Page::Tunnel, "Bypass"),
    (Page::Connection, "Connection"),
    (Page::Log, "Log"),
    (Page::Help, "Help"),
    (Page::About, "About"),
];

#[derive(Clone, Default)]
enum ReleaseState {
    #[default]
    Unknown,
    Checking,
    Loaded(update::Release),
    Error(String),
}

/// Thread-shared state. Cloned into the UI; the Arcs are shared with background threads.
#[derive(Clone)]
struct Backend {
    shared: Arc<Mutex<Shared>>,
    stop: Arc<Mutex<Option<watch::Sender<bool>>>>,
    release: Arc<Mutex<ReleaseState>>,
    downloader: Arc<Mutex<Option<update::Downloader>>>,
    update_msg: Arc<Mutex<String>>,
}

/// What the UI renders. Refreshed by the poll task.
#[derive(Clone, Default)]
struct View {
    status: Status,
    release: ReleaseState,
    dl: Option<(update::Phase, u64, u64)>,
    update_msg: String,
}

#[derive(Clone)]
struct Ctx {
    backend: Backend,
    settings: Signal<Settings>,
    view: Signal<View>,
    log: Signal<Vec<String>>,
    help_lang: Signal<Lang>,
}

pub fn run() {
    update::cleanup_old();
    use dioxus::desktop::{Config, WindowBuilder, tao::dpi::LogicalSize, tao::window::Icon};
    let window = WindowBuilder::new()
        .with_title("zed")
        .with_window_icon(
            // 256x256 raw RGBA made from assets/icon.png
            Icon::from_rgba(include_bytes!("../assets/icon.rgba").to_vec(), 256, 256).ok(),
        )
        .with_inner_size(LogicalSize::new(980.0, 640.0))
        .with_min_inner_size(LogicalSize::new(680.0, 480.0));
    LaunchBuilder::desktop()
        .with_cfg(Config::new().with_window(window).with_menu(None))
        .launch(App);
}

fn fmt_uptime(d: Duration) -> String {
    let s = d.as_secs();
    format!("{:02}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
}

fn copy_text(text: String) {
    let js = format!(
        "navigator.clipboard.writeText({})",
        serde_json::to_string(&text).unwrap_or_default()
    );
    let _ = document::eval(&js);
}

// ----------------------------------------------------------------- actions

fn start(ctx: &Ctx) {
    let busy = matches!(
        ctx.backend.shared.lock().unwrap().status,
        Status::Starting | Status::Running(_) | Status::Stopping
    );
    if busy {
        return;
    }
    let s = ctx.settings.read().clone();
    let (tx, rx) = watch::channel(false);
    *ctx.backend.stop.lock().unwrap() = Some(tx);
    ctx.backend.shared.lock().unwrap().status = Status::Starting;
    let log = session::make_log(ctx.backend.shared.clone());
    let shared = ctx.backend.shared.clone();
    std::thread::spawn(move || session::run(s, rx, log, shared));
}

fn stop(ctx: &Ctx) {
    if let Some(tx) = ctx.backend.stop.lock().unwrap().take() {
        let _ = tx.send(true);
    }
    let mut s = ctx.backend.shared.lock().unwrap();
    if matches!(s.status, Status::Running(_) | Status::Starting) {
        s.status = Status::Stopping;
    }
}

fn install_ca(ctx: &Ctx) {
    let log = session::make_log(ctx.backend.shared.clone());
    std::thread::spawn(move || match ca::load_ca() {
        Err(e) => log(e),
        Ok((_, path)) => {
            trust::ensure_installed(&path, true, &log);
        }
    });
}

fn check_updates(b: &Backend) {
    *b.release.lock().unwrap() = ReleaseState::Checking;
    let release = b.release.clone();
    std::thread::spawn(move || {
        let state = match update::fetch_latest() {
            Ok(r) => ReleaseState::Loaded(r),
            Err(e) => ReleaseState::Error(e),
        };
        *release.lock().unwrap() = state;
    });
}

/// Create the downloader for `asset` if it is not the current one.
fn ensure_downloader(b: &Backend, asset: &update::Asset) -> Result<(), String> {
    let mut d = b.downloader.lock().unwrap();
    if d.as_ref().map_or(true, |x| x.asset.name != asset.name) {
        *d = Some(update::Downloader::new(asset.clone())?);
    }
    Ok(())
}

fn with_downloader(b: &Backend, f: impl FnOnce(&update::Downloader)) {
    if let Some(d) = b.downloader.lock().unwrap().as_ref() {
        f(d);
    }
}

fn apply_update(ctx: &Ctx) {
    let busy = matches!(
        ctx.backend.shared.lock().unwrap().status,
        Status::Starting | Status::Running(_) | Status::Stopping
    );
    if busy {
        *ctx.backend.update_msg.lock().unwrap() = "Disconnect before installing the update.".into();
        return;
    }
    let mut result = Err("no download".to_string());
    with_downloader(&ctx.backend, |d| result = d.apply());
    match result {
        Ok(exe) => {
            let _ = std::process::Command::new(exe).spawn();
            std::process::exit(0);
        }
        Err(e) => *ctx.backend.update_msg.lock().unwrap() = e,
    }
}

// ----------------------------------------------------------------- app root

#[component]
fn App() -> Element {
    let backend = use_hook(|| Backend {
        shared: Arc::new(Mutex::new(Shared::default())),
        stop: Arc::new(Mutex::new(None)),
        release: Arc::new(Mutex::new(ReleaseState::Unknown)),
        downloader: Arc::new(Mutex::new(None)),
        update_msg: Arc::new(Mutex::new(String::new())),
    });
    let settings = use_signal(config::load);
    let view = use_signal(View::default);
    let log = use_signal(Vec::<String>::new);
    let help_lang = use_signal(Lang::default);
    let dark = use_signal(|| true);
    let mut page = use_signal(|| Page::Tunnel);

    let ctx = Ctx {
        backend: backend.clone(),
        settings,
        view,
        log,
        help_lang,
    };
    use_context_provider(|| ctx.clone());

    // Poll background state. Signals are only written when something changed (or while
    // connected, to update the uptime), so an idle window does almost no work.
    {
        let b = backend.clone();
        use_hook(move || {
            check_updates(&b);
            let b = b.clone();
            let mut view = view;
            let mut log = log;
            spawn(async move {
                let mut last: Option<(
                    Status,
                    usize,
                    Option<(update::Phase, u64, u64)>,
                    u8,
                    String,
                )> = None;
                let mut last_log_len = 0usize;
                loop {
                    let (status, log_len) = {
                        let s = b.shared.lock().unwrap();
                        (s.status.clone(), s.log.len())
                    };
                    let dl = b.downloader.lock().unwrap().as_ref().map(|d| d.snapshot());
                    let rel_kind = match &*b.release.lock().unwrap() {
                        ReleaseState::Unknown => 0u8,
                        ReleaseState::Checking => 1,
                        ReleaseState::Loaded(_) => 2,
                        ReleaseState::Error(_) => 3,
                    };
                    let msg = b.update_msg.lock().unwrap().clone();
                    let fp = (status.clone(), log_len, dl.clone(), rel_kind, msg.clone());
                    let running = matches!(status, Status::Running(_));
                    if last.as_ref() != Some(&fp) || running {
                        last = Some(fp);
                        if log_len != last_log_len {
                            last_log_len = log_len;
                            let lines: Vec<String> =
                                b.shared.lock().unwrap().log.iter().cloned().collect();
                            log.set(lines);
                        }
                        let release = b.release.lock().unwrap().clone();
                        view.set(View {
                            status,
                            release,
                            dl,
                            update_msg: msg,
                        });
                    }
                    tokio::time::sleep(Duration::from_millis(400)).await;
                }
            });
        });
    }

    let dark_on = dark();
    let theme = if dark_on { "app dark" } else { "app light" };
    let theme_btn = if dark_on { "Light" } else { "Dark" };

    rsx! {
        style { {CSS} }
        div { class: theme,
            header { class: "topbar",
                div { class: "brand", "zed" }
                div { class: "topright",
                    button {
                        onclick: move |_| {
                            let mut d = dark;
                            d.set(!dark_on);
                        },
                        "{theme_btn}"
                    }
                }
            }
            div { class: "body",
                nav { class: "sidebar",
                    for (p, label) in NAV.iter() {
                        button {
                            class: if page() == *p { "nav active" } else { "nav" },
                            onclick: {
                                let p = *p;
                                move |_| page.set(p)
                            },
                            "{label}"
                        }
                    }
                    div { class: "navfoot", "v{VERSION}" }
                }
                main { class: "content",
                    match page() {
                        Page::Tunnel => rsx! { TunnelPage {} },
                        Page::Connection => rsx! { ConnectionPage {} },
                        Page::Log => rsx! { LogPage {} },
                        Page::Help => rsx! { HelpPage {} },
                        Page::About => rsx! { AboutPage {} },
                    }
                }
            }
        }
    }
}

// ----------------------------------------------------------------- pages

#[component]
fn TunnelPage() -> Element {
    let ctx = use_context::<Ctx>();
    let v = ctx.view.read().clone();
    let s = ctx.settings.read().clone();
    let busy = matches!(
        v.status,
        Status::Starting | Status::Running(_) | Status::Stopping
    );
    let lead = match &v.status {
        Status::Idle => "zed is idle. Nothing is proxied.".to_string(),
        Status::Starting => "Starting the proxy...".to_string(),
        Status::Running(_) => format!(
            "Browsers and apps that use the system proxy go through zed on {}:{}.",
            s.bind, s.port
        ),
        Status::Stopping => "Stopping...".to_string(),
        Status::Failed(e) => e.clone(),
    };
    let uptime = match v.status {
        Status::Running(since) => fmt_uptime(since.elapsed()),
        _ => "00:00:00".to_string(),
    };
    let proxy = format!("127.0.0.1:{}", s.port);
    let proxy_copy = proxy.clone();
    let ctx_start = ctx.clone();
    let ctx_stop = ctx.clone();
    let ctx_ca = ctx.clone();
    let ctx_sys = ctx.clone();
    let recent: Vec<String> = {
        let log = ctx.log.read();
        let n = log.len().saturating_sub(6);
        log[n..].to_vec()
    };

    rsx! {
        h1 { "Bypass" }
        p { class: "lead", "{lead}" }
        div { class: "row",
            button {
                class: "primary",
                disabled: busy,
                onclick: move |_| start(&ctx_start),
                "Start"
            }
            button {
                disabled: !busy,
                onclick: move |_| stop(&ctx_stop),
                "Stop"
            }
        }
        div { class: "stats",
            div { class: "stat",
                div { class: "k", "Proxy" }
                div { class: "v",
                    "{proxy} "
                    button { class: "small", onclick: move |_| copy_text(proxy_copy.clone()), "Copy" }
                }
            }
            div { class: "stat",
                div { class: "k", "Uptime" }
                div { class: "v", "{uptime}" }
            }
            div { class: "stat",
                div { class: "k", "Fallback SNI" }
                div { class: "v", "{s.sni}" }
            }
            div { class: "stat",
                div { class: "k", "Certificate" }
                div { class: "v", "local CA" }
            }
        }

        div { class: "section",
            div { class: "row",
                div { style: "flex:1; min-width: 200px;",
                    div { class: "t", style: "font-weight:600", "Set system proxy" }
                    div { class: "muted", "While connected, Windows, GNOME or KDE use zed. The previous setting is restored when you stop." }
                }
                input {
                    r#type: "checkbox",
                    checked: s.sysproxy,
                    onchange: move |e| {
                        let mut settings = ctx_sys.settings;
                        let mut st = settings.write();
                        st.sysproxy = e.checked();
                        let _ = config::save(&st);
                    },
                }
            }
        }
        div { class: "section",
            div { class: "row",
                div { style: "flex:1; min-width: 200px;",
                    div { style: "font-weight:600", "Certificate" }
                    div { class: "muted", "zed decrypts HTTPS locally. Install its CA once so browsers trust it. Help explains each system." }
                }
                button { onclick: move |_| install_ca(&ctx_ca), "Install CA certificate" }
            }
        }

        div { class: "section",
            h2 { "Activity" }
            div { class: "logbox", style: "height: 180px;",
                if recent.is_empty() {
                    div { class: "muted", "No activity yet." }
                }
                for line in recent.iter() {
                    div { "{line}" }
                }
            }
        }
    }
}

#[component]
fn ConnectionPage() -> Element {
    let ctx = use_context::<Ctx>();
    let s = ctx.settings.read().clone();
    let mut port_txt = use_signal(|| s.port.to_string());
    let mut sni_txt = use_signal(|| s.sni.clone());
    let mut err = use_signal(|| None::<String>);

    // Validate and save as the user types. Invalid values are never saved.
    let mut apply = {
        let mut settings = ctx.settings;
        move || {
            let port = config::validate_port(&port_txt.read());
            let sni = config::validate_sni(&sni_txt.read());
            match (port, sni) {
                (Ok(port), Ok(sni)) => {
                    let mut st = settings.write();
                    st.port = port;
                    st.sni = sni;
                    err.set(config::save(&st).err());
                }
                (Err(e), _) | (_, Err(e)) => err.set(Some(e)),
            }
        }
    };
    let bind_str = s.bind.to_string();

    rsx! {
        h1 { "Connection" }
        p { class: "lead", "How zed listens and how it reaches blocked sites. Changes are saved automatically and apply on the next connect." }
        div { class: "opt",
            div {
                div { class: "t", "Port" }
                div { class: "cli", "--port, -p" }
                div { class: "d", "The port the proxy listens on. Set it in your browser or system proxy as 127.0.0.1 and this port." }
            }
            input {
                r#type: "number",
                value: "{port_txt}",
                oninput: move |e| {
                    port_txt.set(e.value());
                    apply();
                },
            }
        }
        div { class: "opt",
            div {
                div { class: "t", "Listen address" }
                div { class: "cli", "--bind, -b" }
                div { class: "d", "127.0.0.1 accepts only this computer. 0.0.0.0 accepts your whole network; use it only on a trusted network." }
            }
            select {
                value: "{bind_str}",
                onchange: move |e| {
                    if let Ok(addr) = e.value().parse::<IpAddr>() {
                        let mut settings = ctx.settings;
                        let mut st = settings.write();
                        st.bind = addr;
                        let _ = config::save(&st);
                    }
                },
                option { value: "127.0.0.1", "127.0.0.1 (this computer)" }
                option { value: "0.0.0.0", "0.0.0.0 (whole network)" }
            }
        }
        div { class: "opt",
            div {
                div { class: "t", "Fallback SNI" }
                div { class: "cli", "--sni, -s" }
                div { class: "d", "The server name sent when the real one is blocked. The Host header still selects the site, so pick a name served from the same servers." }
            }
            input {
                r#type: "text",
                value: "{sni_txt}",
                oninput: move |e| {
                    sni_txt.set(e.value());
                    apply();
                },
            }
        }
        if let Some(e) = err() {
            div { class: "err", "{e}" }
        }
    }
}

#[component]
fn LogPage() -> Element {
    let ctx = use_context::<Ctx>();
    let lines = ctx.log.read().clone();
    let text = lines.join("\n");
    let shared = ctx.backend.shared.clone();
    let mut log = ctx.log;
    rsx! {
        h1 { "Log" }
        p { class: "lead", "Every connection, retry and error. Copy or clear the list." }
        div { class: "row", style: "margin-bottom: 12px;",
            button { onclick: move |_| copy_text(text.clone()), "Copy" }
            button {
                onclick: move |_| {
                    shared.lock().unwrap().log.clear();
                    log.set(Vec::new());
                },
                "Clear"
            }
            span { class: "muted", "{lines.len()} lines" }
        }
        div { class: "logbox",
            for line in lines.iter() {
                div { "{line}" }
            }
        }
    }
}

#[component]
fn HelpPage() -> Element {
    let ctx = use_context::<Ctx>();
    let lang = *ctx.help_lang.read();
    let mut help_lang = ctx.help_lang;
    let dir = if lang.rtl() { "rtl" } else { "ltr" };
    rsx! {
        h1 { "Help" }
        div { class: "row langs", style: "margin: 10px 0 18px;",
            for l in Lang::ALL {
                button {
                    class: if lang == l { "tab on" } else { "tab" },
                    onclick: move |_| help_lang.set(l),
                    "{l.label()}"
                }
            }
        }
        div { class: "help", dir: dir,
            for section in help::sections(lang).iter() {
                h2 { "{section.title}" }
                for line in section.lines.iter() {
                    if let Some(cmd) = line.strip_prefix("$ ") {
                        code { "{cmd}" }
                    } else if let Some(text) = line.strip_prefix("- ") {
                        li { "{text}" }
                    } else {
                        p { "{line}" }
                    }
                }
            }
        }
    }
}

#[component]
fn AboutPage() -> Element {
    let ctx = use_context::<Ctx>();
    let v = ctx.view.read().clone();
    let b = ctx.backend.clone();
    let (release, state_text) = match &v.release {
        ReleaseState::Unknown => (None, "Not checked yet".to_string()),
        ReleaseState::Checking => (None, "Checking for updates...".to_string()),
        ReleaseState::Error(e) => (None, e.clone()),
        ReleaseState::Loaded(r) => (Some(r.clone()), String::new()),
    };
    rsx! {
        h1 { "About" }
        p { class: "lead", "Version {VERSION}" }
        div { class: "links",
            p { "Author: " a { href: "https://github.com/amirh00sain", target: "_blank", "amirh00sain (amir shayanfar)" } }
            p { "Telegram: " a { href: "https://t.me/amirh00sain", target: "_blank", "t.me/amirh00sain" } }
            p { "Source: " a { href: "https://github.com/amirh00sain/zed", target: "_blank", "github.com/amirh00sain/zed" } }
            p { "Donate: " a { href: "https://daramet.com/spiderpanel", target: "_blank", "Donate to spiderpanel" } }
        }

        div { class: "section",
            h2 { "Updates" }
            match &release {
                None => rsx! { p { class: "muted", "{state_text}" } },
                Some(r) => {
                    let newer = update::is_newer(&r.tag, VERSION);
                    let asset = update::platform_asset(r).cloned();
                    let appimage = std::env::var_os("APPIMAGE").is_some();
                    rsx! {
                        p { "Latest release: {r.tag}" }
                        if newer {
                            p { class: "muted", "A new version is available." }
                        } else {
                            p { class: "muted", "You are up to date." }
                        }
                        if newer && appimage {
                            p { class: "muted", "Running as an AppImage: download the new AppImage from the list below." }
                        }
                        if newer && !appimage {
                            if let Some(asset) = asset {
                                UpdateControls { asset: asset }
                            }
                        }
                    }
                }
            }
            div { class: "row", style: "margin-top: 12px;",
                button { onclick: move |_| check_updates(&b), "Check again" }
            }
            if !v.update_msg.is_empty() {
                div { class: "err", "{v.update_msg}" }
            }
        }

        if let Some(r) = &release {
            div { class: "section",
                h2 { "Downloads" }
                for a in r.assets.iter() {
                    div { class: "asset",
                        a { href: "{a.url}", target: "_blank", style: "color: var(--accent)", "{a.name}" }
                        span { class: "muted mono", "{human_size(a.size)}" }
                    }
                    if let Some(h) = &a.sha256 {
                        div { class: "sha", "sha256: {h}" }
                    }
                }
            }
        }
    }
}

#[component]
fn UpdateControls(asset: update::Asset) -> Element {
    let ctx = use_context::<Ctx>();
    let busy = matches!(
        ctx.view.read().status,
        Status::Starting | Status::Running(_) | Status::Stopping
    );
    let b = ctx.backend.clone();
    if let Err(e) = ensure_downloader(&b, &asset) {
        return rsx! { div { class: "err", "{e}" } };
    }
    let (phase, done, total) =
        ctx.view
            .read()
            .dl
            .clone()
            .unwrap_or((update::Phase::Idle, 0, asset.size));
    let pct = if total > 0 {
        done as f64 / total as f64 * 100.0
    } else {
        0.0
    };

    let b_start = b.clone();
    let b_pause = b.clone();
    let b_cancel = b.clone();
    let ctx_apply = ctx.clone();
    let label = match phase {
        update::Phase::Idle => "not downloaded".to_string(),
        update::Phase::Downloading => "downloading".to_string(),
        update::Phase::Paused => "paused".to_string(),
        update::Phase::Verifying => "verifying checksum".to_string(),
        update::Phase::Ready => "ready to install".to_string(),
        update::Phase::Failed(ref e) => format!("failed: {e}"),
    };
    let resumable = done > 0;

    rsx! {
        p { "{asset.name}: {label}" }
        if total > 0 {
            progress { value: "{pct}", max: "100" }
        }
        div { class: "row",
            match phase {
                update::Phase::Downloading => rsx! {
                    button { onclick: move |_| with_downloader(&b_pause, |d| d.pause()), "Pause" }
                },
                update::Phase::Ready => rsx! {
                    button { class: "primary", onclick: move |_| apply_update(&ctx_apply), "Install and restart" }
                },
                update::Phase::Verifying => rsx! {},
                _ => rsx! {
                    button {
                        class: "primary",
                        onclick: move |_| with_downloader(&b_start, |d| d.start()),
                        if resumable { "Resume" } else { "Download" }
                    }
                },
            }
            if matches!(phase, update::Phase::Downloading | update::Phase::Paused | update::Phase::Failed(_)) {
                button { class: "danger", onclick: move |_| with_downloader(&b_cancel, |d| d.cancel()), "Cancel" }
            }
            if busy && matches!(phase, update::Phase::Ready) {
                span { class: "muted", "Disconnect first." }
            }
        }
    }
}

fn human_size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1_048_576.0 {
        format!("{:.1} MB", b / 1_048_576.0)
    } else if b >= 1024.0 {
        format!("{:.0} KB", b / 1024.0)
    } else {
        format!("{bytes} B")
    }
}
