use std::collections::VecDeque;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use eframe::egui::{self, Color32, RichText};
use tokio::sync::watch;

use crate::config::{self, Settings};
use crate::help::{self, Lang};
use crate::engine::{self, Log};
use crate::{ca, sysproxy, trust, update, VERSION};

const LOG_MAX: usize = 2000;
const ACCENT: Color32 = Color32::from_rgb(0x4f, 0xd1, 0xa5);
const DANGER: Color32 = Color32::from_rgb(0xf0, 0x6a, 0x6a);
const MUTED: Color32 = Color32::from_rgb(0x8a, 0x93, 0xa3);

#[derive(Clone, PartialEq, Default)]
enum Status {
    #[default]
    Idle,
    Starting,
    Running,
    Failed(String),
}

#[derive(Default)]
struct Shared {
    status: Status,
    log: VecDeque<String>,
}

#[derive(Default)]
enum ReleaseState {
    #[default]
    Unknown,
    Checking,
    Loaded(update::Release),
    Error(String),
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Home,
    Log,
    Help,
    About,
}

enum Act {
    Start,
    Pause,
    Cancel,
    Apply,
}

pub struct App {
    ctx: egui::Context,
    tab: Tab,
    settings: Settings,
    port_text: String,
    sni_text: String,
    error: Option<String>,
    shared: Arc<Mutex<Shared>>,
    stop: Option<watch::Sender<bool>>,
    release: Arc<Mutex<ReleaseState>>,
    downloader: Option<update::Downloader>,
    update_msg: String,
    ca_path: PathBuf,
    help_lang: Lang,
}

pub fn run_gui() -> Result<(), String> {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("zed")
            .with_inner_size([520.0, 680.0])
            .with_min_inner_size([340.0, 460.0]),
        ..Default::default()
    };
    eframe::run_native(
        "zed",
        opts,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
    .map_err(|e| e.to_string())
}

/// Fonts for Persian, Chinese and other scripts that egui's built-in font lacks.
/// Only .ttf/.otf files are used (egui cannot read .ttc collections); missing files are skipped.
fn install_fonts(ctx: &egui::Context) {
    const CANDIDATES: &[&str] = &[
        // Windows
        r"C:\Windows\Fonts\arial.ttf",
        r"C:\Windows\Fonts\simhei.ttf",
        // Linux (Debian/Ubuntu, Fedora, Arch)
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
        "/usr/share/fonts/google-droid-sans-fallback/DroidSansFallbackFull.ttf",
        "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        // Android
        "/system/fonts/NotoNaskhArabic-Regular.ttf",
        "/system/fonts/DroidSansFallback.ttf",
    ];
    let mut fonts = egui::FontDefinitions::default();
    for (i, path) in CANDIDATES.iter().enumerate() {
        if let Ok(bytes) = std::fs::read(path) {
            let name = format!("fallback{i}");
            fonts.font_data.insert(name.clone(), Arc::new(egui::FontData::from_owned(bytes)));
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                if let Some(list) = fonts.families.get_mut(&family) {
                    list.push(name.clone());
                }
            }
        }
    }
    ctx.set_fonts(fonts);
}

fn dark_visuals() -> egui::Visuals {
    let mut v = egui::Visuals::dark();
    v.hyperlink_color = ACCENT;
    v
}

fn stamp() -> String {
    let s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        % 86_400;
    format!("{:02}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
}

fn make_log(shared: Arc<Mutex<Shared>>) -> Log {
    Arc::new(move |msg: String| {
        if let Ok(mut s) = shared.lock() {
            s.log.push_back(format!("{}  {msg}", stamp()));
            while s.log.len() > LOG_MAX {
                s.log.pop_front();
            }
        }
    })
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

fn phase_text(p: &update::Phase) -> String {
    match p {
        update::Phase::Idle => "not downloaded".into(),
        update::Phase::Downloading => "downloading".into(),
        update::Phase::Paused => "paused".into(),
        update::Phase::Verifying => "verifying checksum".into(),
        update::Phase::Ready => "ready to install".into(),
        update::Phase::Failed(e) => format!("failed: {e}"),
    }
}

/// Runs in its own thread: installs the CA, binds, sets the system proxy, serves.
fn run_session(
    s: Settings,
    stop: watch::Receiver<bool>,
    log: Log,
    shared: Arc<Mutex<Shared>>,
    ctx: egui::Context,
) {
    let set = |st: Status| {
        shared.lock().unwrap().status = st;
        ctx.request_repaint();
    };

    let (issuer, ca_path) = match ca::load_ca() {
        Ok(v) => v,
        Err(e) => {
            log(e.clone());
            set(Status::Failed(e));
            return;
        }
    };
    trust::ensure_installed(&ca_path, false, &log);

    let listener = match engine::bind(&s) {
        Ok(l) => l,
        Err(e) => {
            log(e.clone());
            set(Status::Failed(e));
            return;
        }
    };
    if s.sysproxy {
        match sysproxy::enable(s.port) {
            Ok(()) => log(format!("system proxy set to 127.0.0.1:{}", s.port)),
            Err(e) => log(format!("system proxy: {e}")),
        }
    }
    log(format!("listening on {}:{}, fallback SNI {}", s.bind, s.port, s.sni));
    set(Status::Running);

    let result = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(rt) => rt.block_on(engine::serve(
            listener,
            s.sni.clone(),
            issuer,
            log.clone(),
            stop,
        )),
        Err(e) => Err(e.to_string()),
    };

    if s.sysproxy {
        sysproxy::disable();
    }
    match result {
        Ok(()) => {
            log("disconnected".into());
            set(Status::Idle);
        }
        Err(e) => {
            log(e.clone());
            set(Status::Failed(e));
        }
    }
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_visuals(dark_visuals());
        install_fonts(&cc.egui_ctx);
        update::cleanup_old();
        let settings = config::load();
        let app = Self {
            ctx: cc.egui_ctx.clone(),
            tab: Tab::Home,
            port_text: settings.port.to_string(),
            sni_text: settings.sni.clone(),
            settings,
            error: None,
            shared: Arc::new(Mutex::new(Shared::default())),
            stop: None,
            release: Arc::new(Mutex::new(ReleaseState::Unknown)),
            downloader: None,
            update_msg: String::new(),
            ca_path: config::config_dir().join("ca.crt.pem"),
            help_lang: Lang::default(),
        };
        app.check_updates();
        app
    }

    fn status(&self) -> Status {
        self.shared.lock().unwrap().status.clone()
    }

    fn is_busy(&self) -> bool {
        matches!(self.status(), Status::Starting | Status::Running)
    }

    fn downloading(&self) -> bool {
        self.downloader
            .as_ref()
            .map(|d| matches!(d.snapshot().0, update::Phase::Downloading | update::Phase::Verifying))
            .unwrap_or(false)
    }

    /// Validate the inputs and save them. Nothing is saved while a field is invalid.
    fn save_settings(&mut self) {
        let port = config::validate_port(&self.port_text);
        let sni = config::validate_sni(&self.sni_text);
        match (port, sni) {
            (Ok(port), Ok(sni)) => {
                self.settings.port = port;
                self.settings.sni = sni;
                self.error = config::save(&self.settings).err();
            }
            (Err(e), _) | (_, Err(e)) => self.error = Some(e),
        }
    }

    fn connect(&mut self) {
        self.save_settings();
        if self.error.is_some() {
            return;
        }
        let (tx, rx) = watch::channel(false);
        self.stop = Some(tx);
        self.shared.lock().unwrap().status = Status::Starting;
        let log = make_log(self.shared.clone());
        let s = self.settings.clone();
        let shared = self.shared.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || run_session(s, rx, log, shared, ctx));
    }

    fn disconnect(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(true);
        }
    }

    fn install_ca(&self) {
        let log = make_log(self.shared.clone());
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            match ca::load_ca() {
                Err(e) => log(e),
                Ok((_, path)) => {
                    if cfg!(target_os = "android") {
                        match trust::save_for_android(&path) {
                            Ok(p) => log(format!(
                                "CA saved to {}. Open it from your file manager and install it in Settings > Security.",
                                p.display()
                            )),
                            Err(e) => log(e),
                        }
                    } else {
                        trust::ensure_installed(&path, true, &log);
                    }
                }
            }
            ctx.request_repaint();
        });
    }

    fn check_updates(&self) {
        *self.release.lock().unwrap() = ReleaseState::Checking;
        let release = self.release.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let state = match update::fetch_latest() {
                Ok(r) => ReleaseState::Loaded(r),
                Err(e) => ReleaseState::Error(e),
            };
            *release.lock().unwrap() = state;
            ctx.request_repaint();
        });
    }

    fn home(&mut self, ui: &mut egui::Ui) {
        let st = self.status();
        let busy = matches!(st, Status::Starting | Status::Running);

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.heading("zed");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // right_to_left: the first widget added sits at the far right.
                let port = ui.add(
                    egui::TextEdit::singleline(&mut self.port_text)
                        .desired_width(64.0)
                        .hint_text("8080"),
                );
                if port.changed() {
                    self.save_settings();
                }
                ui.label("Port");
                let mut bind_changed = false;
                egui::ComboBox::from_id_salt("bind")
                    .width(118.0)
                    .selected_text(self.settings.bind.to_string())
                    .show_ui(ui, |ui| {
                        for ip in ["127.0.0.1", "0.0.0.0"] {
                            let addr: IpAddr = ip.parse().unwrap();
                            if ui
                                .selectable_value(&mut self.settings.bind, addr, ip)
                                .clicked()
                            {
                                bind_changed = true;
                            }
                        }
                    });
                if bind_changed {
                    let _ = config::save(&self.settings);
                }
                ui.label("IP");
            });
        });
        if let Some(e) = &self.error {
            ui.colored_label(DANGER, e.clone());
        }

        ui.add_space(28.0);
        ui.vertical_centered(|ui| {
            let (label, fill) = if busy {
                ("Disconnect", DANGER)
            } else {
                ("Connect", ACCENT)
            };
            let btn = egui::Button::new(
                RichText::new(label)
                    .size(20.0)
                    .strong()
                    .color(Color32::BLACK),
            )
            .fill(fill)
            .min_size(egui::vec2(220.0, 68.0));
            if ui.add(btn).clicked() {
                if busy {
                    self.disconnect();
                } else {
                    self.connect();
                }
            }
            ui.add_space(10.0);
            let (text, color): (String, Color32) = match &st {
                Status::Idle => ("Not connected".into(), MUTED),
                Status::Starting => ("Starting...".into(), MUTED),
                Status::Running => (
                    format!("Connected: 127.0.0.1:{}", self.settings.port),
                    ACCENT,
                ),
                Status::Failed(e) => (e.clone(), DANGER),
            };
            ui.colored_label(color, text);
            if busy && self.stop.is_some() && st == Status::Running {
                ui.label(RichText::new("Changes to port, IP and SNI apply on the next connect.").small().color(MUTED));
            }
        });

        ui.add_space(24.0);
        ui.separator();
        ui.add_space(12.0);

        ui.label(RichText::new("Fallback SNI").strong());
        ui.label(
            RichText::new("Used when the real SNI is blocked. Saved automatically.")
                .small()
                .color(MUTED),
        );
        if ui
            .add(egui::TextEdit::singleline(&mut self.sni_text).desired_width(f32::INFINITY))
            .changed()
        {
            self.save_settings();
        }

        ui.add_space(14.0);
        if ui
            .checkbox(&mut self.settings.sysproxy, "Set system proxy when connected")
            .changed()
        {
            let _ = config::save(&self.settings);
        }

        ui.add_space(14.0);
        let label = if cfg!(target_os = "android") {
            "Save CA to Downloads"
        } else {
            "Install CA certificate"
        };
        if ui.button(label).clicked() {
            self.install_ca();
        }
        ui.label(
            RichText::new(self.ca_path.display().to_string())
                .small()
                .monospace()
                .color(MUTED),
        );
    }

    fn log_tab(&mut self, ui: &mut egui::Ui) {
        let lines: Vec<String> = self.shared.lock().unwrap().log.iter().cloned().collect();
        ui.horizontal(|ui| {
            if ui.button("Copy").clicked() {
                ui.ctx().copy_text(lines.join("\n"));
            }
            if ui.button("Clear").clicked() {
                self.shared.lock().unwrap().log.clear();
            }
            ui.label(RichText::new(format!("{} lines", lines.len())).color(MUTED));
        });
        ui.separator();
        egui::ScrollArea::vertical()
            .stick_to_bottom(true)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for l in &lines {
                    ui.label(RichText::new(l.as_str()).monospace());
                }
            });
    }

    fn help_tab(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for lang in Lang::ALL {
                if ui.selectable_label(self.help_lang == lang, lang.label()).clicked() {
                    self.help_lang = lang;
                }
            }
        });
        ui.separator();
        let lang = self.help_lang;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let layout = if lang.rtl() {
                    egui::Layout::top_down(egui::Align::Max)
                } else {
                    egui::Layout::top_down(egui::Align::Min)
                };
                ui.with_layout(layout, |ui| {
                    for section in help::sections(lang) {
                        ui.add_space(10.0);
                        ui.label(RichText::new(section.title).strong().size(16.0).color(ACCENT));
                        for line in section.lines {
                            if let Some(cmd) = line.strip_prefix("$ ") {
                                ui.label(RichText::new(cmd).monospace().color(Color32::from_rgb(0xd8, 0xde, 0xe9)));
                            } else if let Some(text) = line.strip_prefix("- ") {
                                ui.label(RichText::new(format!("• {text}")));
                            } else {
                                ui.label(*line);
                            }
                        }
                    }
                    ui.add_space(12.0);
                });
            });
    }

    fn about_tab(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.heading("zed");
        ui.label(format!("Version {VERSION}"));
        ui.add_space(8.0);
        egui::Grid::new("links")
            .num_columns(2)
            .spacing([14.0, 6.0])
            .show(ui, |ui| {
                ui.label("Author");
                ui.hyperlink_to("amirh00sain (amir shayanfar)", "https://github.com/amirh00sain");
                ui.end_row();
                ui.label("Telegram");
                ui.hyperlink_to("t.me/amirh00sain", "https://t.me/amirh00sain");
                ui.end_row();
                ui.label("Source");
                ui.hyperlink_to("github.com/amirh00sain/zed", "https://github.com/amirh00sain/zed");
                ui.end_row();
                ui.label("Donate");
                ui.hyperlink_to("Donate to spiderpanel", "https://daramet.com/spiderpanel");
                ui.end_row();
            });
        ui.add_space(16.0);
        ui.separator();
        ui.add_space(8.0);
        self.update_section(ui);
    }

    fn update_section(&mut self, ui: &mut egui::Ui) {
        ui.heading("Updates");
        let (release, state_text) = match &*self.release.lock().unwrap() {
            ReleaseState::Unknown => (None, "Not checked yet".to_string()),
            ReleaseState::Checking => (None, "Checking for updates...".to_string()),
            ReleaseState::Error(e) => (None, e.clone()),
            ReleaseState::Loaded(r) => (Some(r.clone()), String::new()),
        };

        match &release {
            None => {
                ui.label(state_text);
            }
            Some(r) => {
                let newer = update::is_newer(&r.tag, VERSION);
                ui.label(format!("Latest release: {}", r.tag));
                if newer {
                    ui.colored_label(ACCENT, "A new version is available.");
                    if let Some(asset) = update::platform_asset(r) {
                        self.update_controls(ui, asset);
                    }
                } else {
                    ui.label(RichText::new("You are up to date.").color(MUTED));
                }
            }
        }

        if ui.button("Check again").clicked() {
            self.check_updates();
        }
        if !self.update_msg.is_empty() {
            ui.colored_label(DANGER, RichText::new(self.update_msg.clone()));
        }

        if let Some(r) = &release {
            ui.add_space(12.0);
            ui.label(RichText::new("Downloads").strong());
            for a in &r.assets {
                ui.horizontal(|ui| {
                    ui.hyperlink_to(a.name.clone(), a.url.clone());
                    ui.label(RichText::new(human_size(a.size)).small().color(MUTED));
                });
                if let Some(h) = &a.sha256 {
                    ui.label(RichText::new(format!("sha256: {h}")).small().monospace().color(MUTED));
                }
            }
        }
    }

    fn update_controls(&mut self, ui: &mut egui::Ui, asset: &update::Asset) {
        let need_new = self
            .downloader
            .as_ref()
            .map_or(true, |d| d.asset.name != asset.name);
        if need_new {
            match update::Downloader::new(asset.clone()) {
                Ok(d) => self.downloader = Some(d),
                Err(e) => {
                    ui.colored_label(DANGER, e);
                    return;
                }
            }
        }
        let Some(dl) = self.downloader.as_ref() else { return };
        let (phase, done, total) = dl.snapshot();

        ui.label(format!("{}: {}", asset.name, phase_text(&phase)));
        if total > 0 {
            ui.add(egui::ProgressBar::new(done as f32 / total as f32).show_percentage());
        }

        let mut act: Option<Act> = None;
        ui.horizontal(|ui| {
            match phase {
                update::Phase::Downloading => {
                    if ui.button("Pause").clicked() {
                        act = Some(Act::Pause);
                    }
                }
                update::Phase::Ready => {
                    if ui
                        .add(egui::Button::new("Install and restart").fill(ACCENT))
                        .clicked()
                    {
                        act = Some(Act::Apply);
                    }
                }
                update::Phase::Verifying => {}
                _ => {
                    let label = if done > 0 { "Resume" } else { "Download" };
                    if ui.button(label).clicked() {
                        act = Some(Act::Start);
                    }
                }
            }
            if matches!(
                phase,
                update::Phase::Downloading | update::Phase::Paused | update::Phase::Failed(_)
            ) && ui.button("Cancel").clicked()
            {
                act = Some(Act::Cancel);
            }
        });

        let mut msg: Option<String> = None;
        match act {
            Some(Act::Start) => dl.start(),
            Some(Act::Pause) => dl.pause(),
            Some(Act::Cancel) => dl.cancel(),
            Some(Act::Apply) => {
                if self.is_busy() {
                    msg = Some("Disconnect before installing the update.".into());
                } else {
                    match dl.apply() {
                        Ok(exe) => {
                            let _ = std::process::Command::new(exe).spawn();
                            std::process::exit(0);
                        }
                        Err(e) => msg = Some(e),
                    }
                }
            }
            None => {}
        }
        if let Some(m) = msg {
            self.update_msg = m;
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let narrow = ctx.screen_rect().width() < 600.0;
        let mut tab = self.tab;
        let tabs = |ui: &mut egui::Ui, tab: &mut Tab| {
            ui.horizontal(|ui| {
                ui.selectable_value(tab, Tab::Home, "Home");
                ui.selectable_value(tab, Tab::Log, "Log");
                ui.selectable_value(tab, Tab::Help, "Help");
                ui.selectable_value(tab, Tab::About, "About");
            });
        };
        // Tabs go to the bottom on phones (thumb reach), to the top on desktops.
        if narrow {
            egui::TopBottomPanel::bottom("tabs").show(ctx, |ui| tabs(ui, &mut tab));
        } else {
            egui::TopBottomPanel::top("tabs").show(ctx, |ui| tabs(ui, &mut tab));
        }

        egui::CentralPanel::default().show(ctx, |ui| match tab {
            Tab::Home => {
                egui::ScrollArea::vertical().show(ui, |ui| self.home(ui));
            }
            Tab::Log => self.log_tab(ui),
            Tab::Help => self.help_tab(ui),
            Tab::About => {
                egui::ScrollArea::vertical().show(ui, |ui| self.about_tab(ui));
            }
        });
        self.tab = tab;

        // Keep the UI live only while something is changing; idle windows use no CPU.
        if self.is_busy() || self.downloading() || tab == Tab::Log {
            ctx.request_repaint_after(Duration::from_millis(400));
        }
    }
}
