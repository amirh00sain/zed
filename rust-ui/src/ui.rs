//! ZED UI in Rust — a measured port of the original HyperSpring design
//! (zed-hyperspring-v2 Java sources). Constants below are taken from
//! MainActivity / GlassBar / Controls / Icons / LiveBackground /
//! SplitTitle / TabReveal / AppEntrance / Motion / Marquee, not eyeballed:
//!
//! - Roboto (Android's default family) embedded: Regular/Medium/Bold/Black
//!   + DejaVu Sans Mono for log/activity/version. Title 40sp/700 ls -0.025,
//!   row title 15.5 medium, sub 12.5, label 11.5 medium ls 0.14 caps.
//! - Page pad 16, pinned bar 52, card r18 hairline 0.8, row pad 14/10
//!   min 52, icon chip 32 r9 (glyph 18), button pad 13 text 15/600.
//! - Navbar: margin 10 + pad 12, bar 66, pill inset 4, travel spring
//!   period 0.4 damping 0.85, lift springs 0.3/0.55 + 0.3/0.7,
//!   stretch min(|v|*seg*6e-5, 0.12) tau 60ms, press/shift/compact
//!   springs, drag pill tau 40ms, glass blur 3 + saturation 1.5 +
//!   edge lens refraction + chroma (software approximation).
//! - Motion: cubic-Bezier EXPO_OUT/EASE/POWER3/POWER4/BACK_OUT, analytic
//!   springs, AppEntrance (300ms title drop + rubber squash, 1050ms dot
//!   wave, distance cascade, navbar spring rise at 950ms), SplitTitle
//!   820ms/26ms stagger/14deg, TabReveal 900ms circular clip + ring,
//!   cascade 55ms rows +70+j*38, expand 300/240 EASE, press sink
//!   0.96/140ms + overshoot 380ms, toggle springs 0.42/0.72, marquee
//!   48dp 42dp/s + scroll push, pulse 1600ms decelerate, scrub/parallax.
//!
//! Platform-free: android.rs feeds real state in, drains `actions` out
//! to the tiny Java shim. `simulate` is only for desktop proof renders.

use crate::canvas::{Canvas, Color, Rect, Weight};
use crate::model::{format_uptime, validate_sni, Accent, Conn, LogBuffer, Settings};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

/// Frame-pacing hint for the platform loop: `Active` wants the full
/// refresh rate (120fps), `AmbientOnly` means only the always-on
/// ambient motion (dot lights, pulse dot, logo float) is moving and
/// 60fps is indistinguishable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimState {
    Active,
    AmbientOnly,
}

/// Cache key for a rendered background layer (clear + dot network).
/// Time-dependent inputs are quantized before drawing so a cached
/// layer is pixel-identical to what a redraw would produce:
/// ambient lights to ~33ms buckets, the entrance wave to 16ms,
/// touch glow to 4dp / 1/32 alpha, accent cross-fade to 1/32 steps.
#[derive(Clone, Copy, PartialEq, Eq)]
struct BgKey {
    w: usize,
    h: usize,
    dark: bool,
    hero: bool,
    accent_packed: u32,
    /// Ambient-light time bucket (time * 30); 0 for hero (no lights).
    t_bucket: i64,
    /// Entrance-wave clock bucket (ms / 16); -1 when no wave.
    wave_bucket: i64,
    /// Quantized touch glow (x/4, y/4, alpha*32); alpha 0 = none.
    glow: (i32, i32, i32),
}

/// How a cached background layer is composited onto the canvas.
#[derive(Clone, Copy)]
enum BgBlit {
    /// Whole canvas (main page / old-page snapshot render).
    Full,
    /// Only inside the TabReveal disc (dp centre + radius), over the
    /// composited old page.
    Disc { cx: f32, cy: f32, r: f32 },
    /// Shifted right by `dx` dp (search push/pop overlay).
    Shift { dx: f32 },
}

/// One cached text wrap: the exact inputs plus the wrapped lines.
/// Keyed in a HashMap by a hash of the inputs; the stored text is
/// compared on hit so a hash collision can never serve wrong lines.
struct WrapEntry {
    text: Box<str>,
    max_w_bits: u32,
    size_bits: u32,
    weight: u8,
    lines: Rc<Vec<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Home = 0,
    Log = 1,
    Settings = 2,
    About = 3,
}

const TABS: [(Tab, &str); 4] = [
    (Tab::Home, "Home"),
    (Tab::Log, "Log"),
    (Tab::Settings, "Settings"),
    (Tab::About, "About"),
];

/// Which text field a soft-keyboard (IME) session is feeding.
/// NativeActivity has no InputConnection of its own, so the Java
/// shim hosts a hidden EditText for the session (Bridge.java) and
/// Rust polls its text; the kind picks the EditText input type on
/// the Java side and the field the polled text lands in here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextInputKind {
    Sni,
    Search,
    Port,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    StartVpn { sni: String },
    StopVpn,
    InstallCa,
    CopyText(String),
    SaveSettings(Settings),
    /// Start (or restart) an IME session seeded with `initial`.
    /// Restarting is how a re-tap reopens the keyboard after the
    /// user dismissed it with Back/gesture: there is no stale
    /// "keyboard shown" flag anywhere in the chain.
    ShowKeyboard { initial: String, kind: TextInputKind },
    HideKeyboard,
    OpenUrl(String),
    /// Desktop only: persist system-proxy toggle + proxy port.
    SaveDesktop { sysproxy: bool, port: u16 },
}

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Tab(Tab),
    Connect,
    InstallCa,
    GoSettings,
    GoLog,
    CopyLog,
    ClearLog,
    SniField,
    /// Home -> Connection -> "SNI shield host" row (v12): jumps to
    /// Settings and starts editing the SNI there. In v11 this row
    /// had no hit at all, so tapping the SNI on Home did nothing.
    HomeSni,
    SaveSni,
    ToggleTheme,
    Accent(Accent),
    ResetSni,
    ExpandSni,
    ExpandCa,
    FindSetting,
    BackSearch,
    SearchField,
    Logo,
    Link(usize),
    /// About -> Telegram row: opens the in-app Telegram card (v7).
    TelegramCard,
    /// One option row inside the Telegram card (0 personal, 1 channel).
    Telegram(usize),
    /// Dimmed backdrop behind the Telegram card: tap dismisses.
    TelegramBackdrop,
    ToggleSysproxy,
    PortField,
    SavePort,
}

/// The two Telegram destinations on the v7 card (About -> Telegram).
/// (id shown on the row, subtitle, URL opened on tap)
pub const TELEGRAM_OPTIONS: [(&str, &str, &str); 2] = [
    ("@amirh00sain", "Personal ID", "https://t.me/amirh00sain"),
    ("@spider_vpn1", "Spider channel", "https://t.me/spider_vpn1"),
];

// ------------------------------------------------------------ motion math

fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
fn seg(v: f32, a: f32, b: f32) -> f32 {
    clamp01((v - a) / (b - a))
}

/// Cubic-Bezier easing (Android PathInterpolator), Newton + bisection.
fn bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let t = clamp01(t);
    if t == 0.0 || t == 1.0 {
        return t;
    }
    let cx = |u: f32| {
        let v = 1.0 - u;
        3.0 * v * v * u * x1 + 3.0 * v * u * u * x2 + u * u * u
    };
    let cy = |u: f32| {
        let v = 1.0 - u;
        3.0 * v * v * u * y1 + 3.0 * v * u * u * y2 + u * u * u
    };
    let dcx = |u: f32| {
        let v = 1.0 - u;
        3.0 * v * v * x1 + 6.0 * v * u * (x2 - x1) + 3.0 * u * u * (1.0 - x2)
    };
    let mut u = t;
    for _ in 0..8 {
        let err = cx(u) - t;
        if err.abs() < 1e-6 {
            break;
        }
        let d = dcx(u);
        if d.abs() < 1e-6 {
            break;
        }
        u = (u - err / d).clamp(0.0, 1.0);
    }
    if (cx(u) - t).abs() > 1e-4 {
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        for _ in 0..32 {
            u = (lo + hi) / 2.0;
            if cx(u) < t {
                lo = u;
            } else {
                hi = u;
            }
        }
    }
    cy(u)
}
fn expo_out(t: f32) -> f32 {
    bezier(0.16, 1.0, 0.3, 1.0, t)
}
fn ease_curve(t: f32) -> f32 {
    bezier(0.2, 0.0, 0.0, 1.0, t)
}
fn power3_out(t: f32) -> f32 {
    bezier(0.215, 0.61, 0.355, 1.0, t)
}
fn power4_out(t: f32) -> f32 {
    bezier(0.165, 0.84, 0.44, 1.0, t)
}
fn wave_curve(t: f32) -> f32 {
    bezier(0.4, 0.1, 0.15, 1.0, t)
}
/// Android OvershootInterpolator(tension 2.2).
fn overshoot(t: f32) -> f32 {
    let t = clamp01(t) - 1.0;
    t * t * ((2.2 + 1.0) * t + 2.2) + 1.0
}
/// Motion.spring: analytic normalized spring progress.
fn spring_prog(response: f32, damping: f32, t_sec: f32) -> f32 {
    if t_sec <= 0.0 {
        return 0.0;
    }
    let z = damping.clamp(0.05, 0.999);
    let w0 = 2.0 * std::f32::consts::PI / response;
    let wd = w0 * (1.0 - z * z).sqrt();
    1.0 - (-z * w0 * t_sec).exp() * ((wd * t_sec).cos() + z * w0 / wd * (wd * t_sec).sin())
}
/// IntroLogo.rubber: exp-decay sine squash.
fn rubber(ms: f32) -> f32 {
    if ms <= 0.0 {
        0.0
    } else {
        (-ms / 200.0).exp() * (2.0 * std::f32::consts::PI * ms / 340.0).sin()
    }
}

/// Physical spring (GlassBar/Controls style), substepped at 240Hz.
#[derive(Clone, Copy)]
struct Phys {
    x: f32,
    v: f32,
    target: f32,
    k: f32,
    c: f32,
}
impl Phys {
    fn period(period: f32, damping: f32, x: f32) -> Phys {
        let w = 2.0 * std::f32::consts::PI / period;
        Phys { x, v: 0.0, target: x, k: w * w, c: 2.0 * damping * w }
    }
    fn kc(k: f32, c: f32, x: f32) -> Phys {
        Phys { x, v: 0.0, target: x, k, c }
    }
    fn step(&mut self, dt: f32) {
        let mut left = dt.min(0.1);
        while left > 0.0 {
            let h = left.min(1.0 / 240.0);
            let a = -self.k * (self.x - self.target) - self.c * self.v;
            self.v += a * h;
            self.x += self.v * h;
            left -= h;
        }
        if (self.x - self.target).abs() < 0.001 && self.v.abs() < 0.005 {
            self.x = self.target;
            self.v = 0.0;
        }
    }
}

// ------------------------------------------------------------ palette

/// The two accent colours (v6) — the ONLY hardcoded accent values in
/// the UI. Everything accent-coloured routes through `Palette::accent`
/// (or these constants for the picker swatches, which must show each
/// option's true colour regardless of the current selection).
/// Coral is the original HyperSpring accent. Icon Blue #0B50CE is the
/// most frequent exact saturated-blue pixel of the model-33 artwork
/// (models/model-33-dark-219.png; hue 219, the vivid gradient blue —
/// the larger navy area #05132E is near-black and unusable as an
/// accent on the black theme). See HANDOVER.md v6 for the method.
pub const ACCENT_CORAL: Color = Color::rgb(255, 95, 69); // #FF5F45
pub const ACCENT_ICON_BLUE: Color = Color::rgb(11, 80, 206); // #0B50CE

struct Palette {
    bg: Color,
    card: Color,
    hairline: Color,
    fg: Color,
    text2: Color,
    text3: Color,
    accent: Color,
    accent_soft: Color,
    /// Text/icon colour on a filled accent surface (primary button):
    /// black on coral (original), white on icon blue (contrast
    /// 6.9:1 vs 3.1:1 for black on #0B50CE).
    accent_fg: Color,
    pressed: Color,
    track: Color,
    chip: Color,
    icon: Color,
    btn_stroke: Color,
    glass_tint: Color,
    pill: Color,
    ok: Color,
    amber: Color,
    dark: bool,
}

fn accent_mix_of(a: Accent) -> f32 {
    match a {
        Accent::Coral => 0.0,
        Accent::IconBlue => 1.0,
    }
}

/// `accent_mix`: 0 = Coral, 1 = Icon Blue; values between are the
/// 450ms cross-fade after a picker tap. Both themes share the accent.
fn palette(dark: bool, accent_mix: f32) -> Palette {
    let accent = ACCENT_CORAL.lerp(ACCENT_ICON_BLUE, accent_mix);
    let accent_soft = accent.alpha(0x1F as f32 / 255.0);
    let accent_fg = Color::rgb(0, 0, 0).lerp(Color::rgb(255, 255, 255), accent_mix);
    if dark {
        Palette {
            bg: Color::rgb(0, 0, 0),
            card: Color::rgb(14, 14, 16),
            hairline: Color::rgba(255, 255, 255, 0x17),
            fg: Color::rgb(245, 245, 247),
            text2: Color::rgb(142, 142, 150),
            text3: Color::rgb(92, 92, 102),
            accent,
            accent_soft,
            accent_fg,
            pressed: Color::rgba(255, 255, 255, 0x1F),
            track: Color::rgb(38, 38, 43),
            chip: Color::rgba(255, 255, 255, 0x12),
            icon: Color::rgb(216, 216, 222),
            btn_stroke: Color::rgba(255, 255, 255, 0x2E),
            glass_tint: Color::rgba(18, 18, 18, 0x66),
            pill: Color::rgba(255, 255, 255, 0x29),
            ok: Color::rgb(111, 217, 154),
            amber: Color::rgb(255, 181, 71),
            dark: true,
        }
    } else {
        Palette {
            bg: Color::rgb(245, 245, 247),
            card: Color::rgb(255, 255, 255),
            hairline: Color::rgba(0, 0, 0, 0x1A),
            fg: Color::rgb(17, 17, 20),
            text2: Color::rgb(99, 99, 107),
            text3: Color::rgb(154, 154, 162),
            accent,
            accent_soft,
            accent_fg,
            pressed: Color::rgba(0, 0, 0, 0x14),
            track: Color::rgb(227, 227, 232),
            chip: Color::rgba(0, 0, 0, 0x0D),
            icon: Color::rgb(58, 58, 64),
            btn_stroke: Color::rgba(0, 0, 0, 0x24),
            glass_tint: Color::rgba(255, 255, 255, 0x66),
            pill: Color::rgba(0, 0, 0, 0x1A),
            ok: Color::rgb(31, 122, 77),
            amber: Color::rgb(200, 120, 0),
            dark: false,
        }
    }
}

// ------------------------------------------------------------ icons
// One consistent style: 24x24 grid, stroke 1.8, round caps/joins (the
// original Icons.java metrics). Every capability has its own fitting glyph
// (v5 audit; same mapping as the Kotlin twin) — no generic glyph is reused
// for a different capability. Navbar select gestures (1400ms) are kept for
// Home / Terminal / Gear / Info.

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Home,        // navbar Home: house
    Terminal,    // Log (navbar + Actions): terminal >_
    Gear,        // Settings (navbar + Actions): 8-tooth cog
    Info,        // navbar About: info i
    ShieldCheck, // Status: shield + check
    SniShield,    // SNI shield host / Fallback SNI: masked host label behind shield
    Certificate, // Certificate: certificate doc + seal ribbon
    Uptime,      // Uptime: clock + circular arrow
    Route,       // Mode: local proxy route (device -> shield -> site)
    Pulse,       // Activity: pulse waveform
    InstallCert, // Install certificate: download arrow into CA doc
    FindSetting, // Find a setting: sliders + magnifier accent
    Appearance,  // Appearance: half sun / half moon
    Help,        // Help: question in circle
    PublicIp,    // Public IP: unchanged address card (=)
    Apps,        // Apps: phone with app squares (local tunnel)
    Gauge,       // Limits: gauge
    Branch,      // GitHub: branch / code nodes
    Plane,       // Telegram: paper plane
    Heart,       // Support (daramet): heart
    Code,        // Credits: code brackets </>
    Undo,        // Reset SNI: undo / rotate-ccw arrow
    Copy,        // Copy log: two overlapping docs
    Trash,       // Clear log: trash bin
    SaveCheck,   // Save SNI: check in rounded square
    Play,        // Start: play triangle
    Stop,        // Stop: square
    Chevron,     // chevron-right
    Back,        // chevron-left (search back)
    Search,      // search field: magnifier
    Tag,         // Version: tag
    Sparkle,     // Interface: sparkle
    Cpu,         // Engine: chip
    Person,      // Author: person
    Lens,        // Edge refraction: lens / droplet
    Warning,     // warning card: triangle + !
}

/// Every icon with its capability label (icon-sheet proof + audit list).
pub const ICON_SHEET: &[(Icon, &str)] = &[
    (Icon::ShieldCheck, "Status — shield state"),
    (Icon::SniShield, "SNI shield host — masked host label"),
    (Icon::Certificate, "Certificate — local CA seal"),
    (Icon::Uptime, "Uptime — tunnel clock"),
    (Icon::Route, "Mode — local proxy route"),
    (Icon::Pulse, "Activity — tunnel pulse"),
    (Icon::Terminal, "Log — core output"),
    (Icon::Gear, "Settings — cog"),
    (Icon::InstallCert, "Install certificate — install CA"),
    (Icon::FindSetting, "Find a setting — sliders + search"),
    (Icon::Appearance, "Appearance — dark / light"),
    (Icon::Help, "Help — steps"),
    (Icon::PublicIp, "Public IP — unchanged address"),
    (Icon::Apps, "Apps — all apps, local tunnel"),
    (Icon::Gauge, "Limits — UDP/QUIC/IPv6 gauge"),
    (Icon::Branch, "GitHub — branch"),
    (Icon::Plane, "Telegram — paper plane"),
    (Icon::Heart, "Support — heart"),
    (Icon::Code, "Credits — code"),
    (Icon::Undo, "Reset SNI — undo"),
    (Icon::Copy, "Copy log — copy docs"),
    (Icon::Trash, "Clear log — trash"),
    (Icon::SaveCheck, "Save SNI — check"),
    (Icon::Play, "Start — play"),
    (Icon::Stop, "Stop — square"),
    (Icon::Chevron, "Chevron"),
    (Icon::Back, "Back"),
    (Icon::Search, "Search"),
    (Icon::Home, "Home (navbar)"),
    (Icon::Info, "About (navbar)"),
    (Icon::Tag, "Version"),
    (Icon::Sparkle, "Interface"),
    (Icon::Cpu, "Engine"),
    (Icon::Person, "Author"),
    (Icon::Lens, "Edge refraction"),
    (Icon::Warning, "Warning"),
];

/// 2x3 affine in grid space for gesture deformation.
#[derive(Clone, Copy)]
struct Mat {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    f: f32,
}
impl Mat {
    fn id() -> Mat {
        Mat { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 }
    }
    fn apply(&self, p: (f32, f32)) -> (f32, f32) {
        (self.a * p.0 + self.c * p.1 + self.e, self.b * p.0 + self.d * p.1 + self.f)
    }
    fn mul(&self, o: Mat) -> Mat {
        Mat {
            a: self.a * o.a + self.c * o.b,
            b: self.b * o.a + self.d * o.b,
            c: self.a * o.c + self.c * o.d,
            d: self.b * o.c + self.d * o.d,
            e: self.a * o.e + self.c * o.f + self.e,
            f: self.b * o.e + self.d * o.f + self.f,
        }
    }
    fn translate(tx: f32, ty: f32) -> Mat {
        Mat { e: tx, f: ty, ..Mat::id() }
    }
    fn scale_pivot(sx: f32, sy: f32, px: f32, py: f32) -> Mat {
        Mat::translate(px, py).mul(Mat { a: sx, d: sy, ..Mat::id() }).mul(Mat::translate(-px, -py))
    }
    fn rotate_pivot(deg: f32, px: f32, py: f32) -> Mat {
        let r = deg.to_radians();
        Mat::translate(px, py)
            .mul(Mat { a: r.cos(), b: r.sin(), c: -r.sin(), d: r.cos(), e: 0.0, f: 0.0 })
            .mul(Mat::translate(-px, -py))
    }
}

fn quad_pts(p0: (f32, f32), pc: (f32, f32), p1: (f32, f32)) -> Vec<(f32, f32)> {
    (0..=12)
        .map(|i| {
            let t = i as f32 / 12.0;
            let u = 1.0 - t;
            (u * u * p0.0 + 2.0 * u * t * pc.0 + t * t * p1.0,
             u * u * p0.1 + 2.0 * u * t * pc.1 + t * t * p1.1)
        })
        .collect()
}
fn arc_pts(cx: f32, cy: f32, r: f32, a0: f32, a1: f32) -> Vec<(f32, f32)> {
    let n = 40;
    (0..=n)
        .map(|i| {
            let a = (a0 + (a1 - a0) * i as f32 / n as f32).to_radians();
            (cx + r * a.cos(), cy + r * a.sin())
        })
        .collect()
}
fn rr_pts(x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> Vec<(f32, f32)> {
    let mut pts = Vec::new();
    for (cx, cy, a0) in [(x1 - r, y0 + r, -90.0), (x1 - r, y1 - r, 0.0), (x0 + r, y1 - r, 90.0), (x0 + r, y0 + r, 180.0)] {
        pts.extend(arc_pts(cx, cy, r, a0, a0 + 90.0));
    }
    pts
}
/// Shield outline centred (cx, cy), half-width hw, top y0, bottom tip y1.
fn shield_pts(cx: f32, hw: f32, y0: f32, y1: f32) -> Vec<(f32, f32)> {
    let shoulder = y0 + (y1 - y0) * 0.18;
    let mid = y0 + (y1 - y0) * 0.48;
    let mut pts = vec![(cx, y0), (cx + hw, shoulder), (cx + hw, mid)];
    pts.extend(quad_pts((cx + hw, mid), (cx + hw, y0 + (y1 - y0) * 0.82), (cx, y1)));
    pts.extend(quad_pts((cx, y1), (cx - hw, y0 + (y1 - y0) * 0.82), (cx - hw, mid)));
    pts.push((cx - hw, shoulder));
    pts
}
/// Icons.java gesture helpers: sp (delayed spring), hump, bump, jelly, wave.
fn g_sp(ms: f32, delay: f32, resp: f32, damp: f32) -> f32 {
    spring_prog(resp, damp, (ms - delay) / 1000.0)
}
fn g_hump(ms: f32, start: f32, dur: f32) -> f32 {
    let t = (ms - start) / dur;
    if (0.0..=1.0).contains(&t) {
        (std::f32::consts::PI * t).sin()
    } else {
        0.0
    }
}
fn g_bump(ms: f32, start: f32) -> f32 {
    let t = ms - start;
    if t < 0.0 {
        0.0
    } else {
        (-t / 170.0).exp() * (2.0 * std::f32::consts::PI * t / 380.0).sin()
    }
}
fn g_wave(ms: f32, start: f32, dur: f32) -> f32 {
    let t = (ms - start) / dur;
    if t < 0.0 {
        0.0
    } else if t <= 1.0 {
        (std::f32::consts::PI * ease_curve(t)).sin() - 0.25 * rubber((t - 0.5) * dur)
    } else {
        -0.25 * rubber(ms - start - dur / 2.0)
    }
}

/// Draw an icon centred at (cx, cy), `size` dp box. `gesture` = ms since
/// select (navbar only), None = resting glyph.
pub fn draw_icon(cv: &mut Canvas, kind: Icon, cx: f32, cy: f32, size: f32, color: Color, gesture: Option<f32>) {
    let k = size / 24.0;
    let sw = 1.8 * k;
    let ms = gesture.unwrap_or(9999.0);
    let map = |m: Mat, pts: &[(f32, f32)]| -> Vec<(f32, f32)> {
        pts.iter()
            .map(|p| {
                let q = m.apply(*p);
                (cx + (q.0 - 12.0) * k, cy + (q.1 - 12.0) * k)
            })
            .collect()
    };
    let line = |cv: &mut Canvas, m: Mat, pts: &[(f32, f32)], closed: bool| {
        cv.polyline(&map(m, pts), sw, color, closed);
    };
    let fill = |cv: &mut Canvas, m: Mat, pts: &[(f32, f32)]| {
        cv.polygon(&map(m, pts), color);
    };
    let circ = |cv: &mut Canvas, m: Mat, gx: f32, gy: f32, r: f32| {
        let pts = arc_pts(gx, gy, r, 0.0, 360.0);
        cv.polyline(&map(m, &pts), sw, color, true);
    };
    let dot = |cv: &mut Canvas, m: Mat, gx: f32, gy: f32, r: f32| {
        let q = m.apply((gx, gy));
        cv.circle(cx + (q.0 - 12.0) * k, cy + (q.1 - 12.0) * k, r * k, color);
    };
    let id = Mat::id();
    match kind {
        Icon::Home => {
            // crouch, jump, jelly land + dust
            let crouch = g_hump(ms, 0.0, 150.0);
            let jump = if (110.0..=430.0).contains(&ms) {
                let t = (ms - 110.0) / 320.0;
                -6.5 * 4.0 * t * (1.0 - t)
            } else {
                0.0
            };
            let air = g_hump(ms, 110.0, 320.0);
            let jelly = if ms > 430.0 { rubber(ms - 430.0) } else { 0.0 };
            let sx = 1.0 + 0.12 * crouch - 0.08 * air + 0.22 * jelly;
            let sy = 1.0 - 0.16 * crouch + 0.10 * air - 0.24 * jelly;
            let m = Mat::translate(0.0, jump).mul(Mat::scale_pivot(sx, sy, 12.0, 20.0));
            let mut pts = vec![(4.0, 10.5), (12.0, 4.0), (20.0, 10.5), (20.0, 19.0)];
            pts.extend(quad_pts((20.0, 19.0), (20.0, 20.0), (19.0, 20.0)));
            pts.extend([(15.0, 20.0), (15.0, 14.5), (9.0, 14.5), (9.0, 20.0), (5.0, 20.0)]);
            pts.extend(quad_pts((5.0, 20.0), (4.0, 20.0), (4.0, 19.0)));
            line(cv, m, &pts, true);
            let dust = g_hump(ms, 430.0, 270.0);
            if dust > 0.01 {
                for (dx, dy) in [(-6.0, 0.0), (6.0, 0.0), (-4.0, -1.5), (4.0, -1.5)] {
                    dot(cv, id, 12.0 + dx * (0.5 + dust), 20.5 + dy * dust, 0.5 * dust);
                }
            }
        }
        Icon::Terminal => {
            let nudge = 1.2 * g_wave(ms, 0.0, 600.0);
            line(cv, id, &rr_pts(3.5, 5.0, 20.5, 19.0, 2.6), true);
            line(cv, Mat::translate(nudge, 0.0), &[(7.0, 9.5), (10.5, 12.0), (7.0, 14.5)], false);
            line(cv, id, &[(13.0, 15.5), (17.0, 15.5)], false);
        }
        Icon::Gear => {
            let turn = 45.0 * g_sp(ms, 0.0, 0.55, 0.72);
            let m = Mat::rotate_pivot(turn, 12.0, 12.0);
            // 8-tooth cog, root r6.1 tip r8.45 (Icons.java polar table)
            let tooth: [(f32, f32); 12] = [
                (-22.5, 6.1), (-18.0, 6.1), (-14.5, 6.25), (-11.0, 8.15),
                (-8.0, 8.4), (-4.0, 8.45), (0.0, 8.45), (4.0, 8.45),
                (8.0, 8.4), (11.0, 8.15), (14.5, 6.25), (18.0, 6.1),
            ];
            let mut pts = Vec::new();
            for t in 0..8 {
                for (ang, r) in tooth {
                    let a = (ang + t as f32 * 45.0 - 90.0).to_radians();
                    pts.push((12.0 + r * a.cos(), 12.0 + r * a.sin()));
                }
            }
            line(cv, m, &pts, true);
            circ(cv, m, 12.0, 12.0, 2.35);
        }
        Icon::Info => {
            let flip = if ms < 520.0 {
                let c = (std::f32::consts::PI * ease_curve(ms / 520.0)).cos();
                if c.abs() < 0.08 { 0.08 * c.signum() } else { c }
            } else {
                1.0
            };
            let rb = g_bump(ms, 520.0);
            let m = Mat::scale_pivot(flip * (1.0 + 0.12 * rb), 1.0 + 0.12 * rb, 12.0, 12.0);
            circ(cv, m, 12.0, 12.0, 8.5);
            line(cv, m, &[(12.0, 11.0), (12.0, 16.5)], false);
            let hop = 3.5 * g_hump(ms, 100.0, 500.0);
            dot(cv, m, 12.0, 7.8 - hop, 0.9);
        }
        Icon::ShieldCheck => {
            line(cv, id, &shield_pts(12.0, 7.0, 3.5, 20.5), true);
            line(cv, id, &[(8.8, 12.2), (10.8, 14.2), (15.2, 9.6)], false);
        }
        Icon::SniShield => {
            // host/domain label masked behind a shield (SNI hiding)
            line(cv, id, &shield_pts(12.0, 7.2, 3.4, 20.6), true);
            // masked name label inside: pill with dots instead of letters
            line(cv, id, &rr_pts(7.4, 9.8, 16.6, 14.2, 2.2), true);
            dot(cv, id, 10.0, 12.0, 0.85);
            dot(cv, id, 12.6, 12.0, 0.85);
            dot(cv, id, 15.0, 12.0, 0.85);
        }
        Icon::Certificate => {
            // doc with folded corner + seal with ribbon tails
            let mut pts = vec![(5.0, 3.5), (13.5, 3.5), (17.0, 7.0), (17.0, 20.5), (5.0, 20.5)];
            pts.extend(quad_pts((5.0, 20.5), (5.0, 20.5), (5.0, 19.5)));
            line(cv, id, &pts, true);
            line(cv, id, &[(13.5, 3.5), (13.5, 7.0), (17.0, 7.0)], false);
            line(cv, id, &[(8.0, 10.5), (14.0, 10.5)], false);
            line(cv, id, &[(8.0, 13.8), (11.5, 13.8)], false);
            circ(cv, id, 16.6, 16.4, 3.1);
            dot(cv, id, 16.6, 16.4, 0.8);
            line(cv, id, &[(14.9, 18.8), (14.6, 21.7), (16.6, 20.3), (18.6, 21.7), (18.3, 18.8)], false);
        }
        Icon::Uptime => {
            // clock face inside a circular arrow (gap + head at top)
            line(cv, id, &arc_pts(12.0, 12.0, 8.3, -52.0, 268.0), false);
            let a = -52.0f32.to_radians();
            let tip = (12.0 + 8.3 * a.cos(), 12.0 + 8.3 * a.sin());
            line(cv, id, &[(tip.0 - 3.9, tip.1 + 0.6), tip, (tip.0 - 0.4, tip.1 + 3.9)], false);
            line(cv, id, &[(12.0, 8.4), (12.0, 12.2), (15.0, 13.9)], false);
        }
        Icon::Route => {
            // local proxy route: device node -> shield node -> site node
            line(cv, id, &[(5.2, 17.6), (12.0, 9.6), (18.8, 17.6)], false);
            circ(cv, id, 5.2, 18.2, 2.5);
            circ(cv, id, 18.8, 18.2, 2.5);
            dot(cv, id, 5.2, 18.2, 0.8);
            dot(cv, id, 18.8, 18.2, 0.8);
            // shield at the middle (local) node
            line(cv, id, &shield_pts(12.0, 3.9, 3.6, 12.6), true);
            dot(cv, id, 12.0, 8.0, 0.85);
        }
        Icon::Pulse => {
            line(cv, id, &[(3.0, 12.0), (7.6, 12.0), (10.2, 5.8), (13.6, 18.2), (15.8, 12.0), (21.0, 12.0)], false);
        }
        Icon::InstallCert => {
            // install the local CA: download arrow into a certificate doc
            line(cv, id, &rr_pts(5.4, 3.6, 18.6, 20.4, 2.4), true);
            line(cv, id, &[(12.0, 7.4), (12.0, 14.8)], false);
            line(cv, id, &[(8.8, 11.6), (12.0, 14.9), (15.2, 11.6)], false);
            line(cv, id, &[(8.6, 17.8), (15.4, 17.8)], false);
        }
        Icon::FindSetting => {
            // sliders (lines broken around hollow knobs) + magnifier accent
            line(cv, id, &[(4.0, 6.2), (12.7, 6.2)], false);
            line(cv, id, &[(17.3, 6.2), (20.0, 6.2)], false);
            circ(cv, id, 15.0, 6.2, 2.1);
            line(cv, id, &[(9.3, 11.6), (13.6, 11.6)], false);
            circ(cv, id, 7.0, 11.6, 2.1);
            circ(cv, id, 16.4, 16.4, 3.9);
            line(cv, id, &[(19.2, 19.2), (21.2, 21.2)], false);
        }
        Icon::Appearance => {
            // half sun (filled left + rays) / half moon (crescent right)
            circ(cv, id, 12.0, 12.0, 6.6);
            let mut half = arc_pts(12.0, 12.0, 6.6, 90.0, 270.0);
            half.push((12.0, 18.6));
            fill(cv, id, &half);
            // crescent inside the right half
            let mut cres = arc_pts(13.0, 12.0, 5.0, -80.0, 80.0);
            cres.extend(arc_pts(10.0, 12.0, 4.5, 70.0, -70.0));
            fill(cv, id, &cres);
            for ang in [180.0f32, 135.0, 225.0] {
                let a = ang.to_radians();
                line(cv, id, &[
                    (12.0 + 8.3 * a.cos(), 12.0 + 8.3 * a.sin()),
                    (12.0 + 10.0 * a.cos(), 12.0 + 10.0 * a.sin()),
                ], false);
            }
        }
        Icon::Help => {
            circ(cv, id, 12.0, 12.0, 8.5);
            let mut q = arc_pts(12.0, 9.3, 3.1, 160.0, 395.0);
            q.extend(quad_pts(*q.last().unwrap(), (12.0, 12.6), (12.0, 14.6)));
            line(cv, id, &q, false);
            dot(cv, id, 12.0, 17.4, 0.95);
        }
        Icon::PublicIp => {
            // unchanged address: address card with an equals mark
            // (same IP in, same IP out — no exit location)
            line(cv, id, &rr_pts(3.8, 6.2, 20.2, 17.8, 2.6), true);
            line(cv, id, &[(7.2, 10.4), (12.4, 10.4)], false);
            line(cv, id, &[(7.2, 13.8), (12.4, 13.8)], false);
            line(cv, id, &[(15.2, 10.4), (17.6, 10.4)], false);
            line(cv, id, &[(15.2, 13.8), (17.6, 13.8)], false);
        }
        Icon::Apps => {
            // all apps on this phone go through the local tunnel:
            // phone outline with app squares inside
            line(cv, id, &rr_pts(7.0, 3.4, 17.0, 20.6, 2.6), true);
            line(cv, id, &[(10.6, 6.2), (13.4, 6.2)], false);
            for (x, y) in [(9.2, 9.0), (12.9, 9.0), (9.2, 12.7), (12.9, 12.7)] {
                line(cv, id, &rr_pts(x, y, x + 2.9, y + 2.9, 0.9), true);
            }
            dot(cv, id, 12.0, 18.2, 0.8);
        }
        Icon::Gauge => {
            line(cv, id, &arc_pts(12.0, 14.5, 8.2, 180.0, 360.0), false);
            line(cv, id, &[(3.8, 14.5), (3.8, 18.6)], false);
            line(cv, id, &[(20.2, 14.5), (20.2, 18.6)], false);
            line(cv, id, &[(3.8, 18.6), (20.2, 18.6)], false);
            for ang in [180.0f32, 225.0, 270.0, 315.0, 360.0] {
                let a = ang.to_radians();
                line(cv, id, &[
                    (12.0 + 6.4 * a.cos(), 14.5 + 6.4 * a.sin()),
                    (12.0 + 8.2 * a.cos(), 14.5 + 8.2 * a.sin()),
                ], false);
            }
            line(cv, id, &[(12.0, 14.5), (16.6, 9.4)], false);
            dot(cv, id, 12.0, 14.5, 1.15);
        }
        Icon::Branch => {
            circ(cv, id, 7.0, 5.2, 2.4);
            circ(cv, id, 7.0, 18.8, 2.4);
            circ(cv, id, 17.0, 7.6, 2.4);
            line(cv, id, &[(7.0, 7.6), (7.0, 16.4)], false);
            let mut curve = quad_pts((7.0, 12.6), (7.0, 7.6), (12.0, 7.6));
            curve.push((14.6, 7.6));
            line(cv, id, &curve, false);
        }
        Icon::Plane => {
            line(cv, id, &[(21.0, 3.6), (10.8, 13.4)], false);
            line(cv, id, &[(21.0, 3.6), (14.6, 20.6), (10.8, 13.4), (3.4, 9.8)], true);
        }
        Icon::Heart => {
            let mut pts = quad_pts((12.0, 20.2), (4.2, 14.6), (4.2, 9.2));
            pts.extend(quad_pts((4.2, 9.2), (4.2, 5.4), (8.0, 5.4)));
            pts.extend(quad_pts((8.0, 5.4), (10.6, 5.4), (12.0, 7.8)));
            pts.extend(quad_pts((12.0, 7.8), (13.4, 5.4), (16.0, 5.4)));
            pts.extend(quad_pts((16.0, 5.4), (19.8, 5.4), (19.8, 9.2)));
            pts.extend(quad_pts((19.8, 9.2), (19.8, 14.6), (12.0, 20.2)));
            line(cv, id, &pts, true);
        }
        Icon::Code => {
            line(cv, id, &[(8.6, 6.8), (3.8, 12.0), (8.6, 17.2)], false);
            line(cv, id, &[(15.4, 6.8), (20.2, 12.0), (15.4, 17.2)], false);
            line(cv, id, &[(13.6, 4.8), (10.4, 19.2)], false);
        }
        Icon::Undo => {
            // rotate-ccw arrow, head at upper-left pointing back
            line(cv, id, &arc_pts(12.5, 12.5, 7.5, 235.0, 520.0), false);
            let a = 235.0f32.to_radians();
            let tip = (12.5 + 7.5 * a.cos(), 12.5 + 7.5 * a.sin());
            line(cv, id, &[(tip.0 + 4.4, tip.1 - 1.6), tip, (tip.0 + 2.4, tip.1 + 3.9)], false);
        }
        Icon::Copy => {
            line(cv, id, &rr_pts(8.6, 8.6, 20.2, 20.2, 2.2), true);
            let mut back = vec![(15.4, 8.6), (15.4, 5.8)];
            back.extend(quad_pts((15.4, 5.8), (15.4, 3.8), (13.4, 3.8)));
            back.push((5.8, 3.8));
            back.extend(quad_pts((5.8, 3.8), (3.8, 3.8), (3.8, 5.8)));
            back.push((3.8, 13.4));
            back.extend(quad_pts((3.8, 13.4), (3.8, 15.4), (5.8, 15.4)));
            back.push((8.6, 15.4));
            line(cv, id, &back, false);
        }
        Icon::Trash => {
            line(cv, id, &[(4.2, 6.4), (19.8, 6.4)], false);
            line(cv, id, &[(9.2, 6.4), (9.2, 4.4), (14.8, 4.4), (14.8, 6.4)], false);
            let mut bin = vec![(6.2, 6.4), (7.2, 19.2)];
            bin.extend(quad_pts((7.2, 19.2), (7.3, 20.4), (8.6, 20.4)));
            bin.push((15.4, 20.4));
            bin.extend(quad_pts((15.4, 20.4), (16.7, 20.4), (16.8, 19.2)));
            bin.push((17.8, 6.4));
            line(cv, id, &bin, false);
            line(cv, id, &[(10.0, 10.0), (10.4, 16.8)], false);
            line(cv, id, &[(14.0, 10.0), (13.6, 16.8)], false);
        }
        Icon::SaveCheck => {
            line(cv, id, &rr_pts(4.2, 4.2, 19.8, 19.8, 3.2), true);
            line(cv, id, &[(8.2, 12.4), (10.8, 15.0), (16.0, 9.2)], false);
        }
        Icon::Play => {
            let mut pts = vec![(8.4, 5.6), (18.6, 12.0), (8.4, 18.4)];
            pts.extend(quad_pts((8.4, 18.4), (7.6, 18.4), (7.6, 17.4)));
            pts.push((7.6, 6.6));
            pts.extend(quad_pts((7.6, 6.6), (7.6, 5.6), (8.4, 5.6)));
            fill(cv, id, &pts);
        }
        Icon::Stop => {
            fill(cv, id, &rr_pts(6.6, 6.6, 17.4, 17.4, 2.0));
        }
        Icon::Chevron => {
            line(cv, id, &[(9.5, 6.0), (15.5, 12.0), (9.5, 18.0)], false);
        }
        Icon::Back => {
            line(cv, id, &[(14.5, 5.5), (8.0, 12.0), (14.5, 18.5)], false);
        }
        Icon::Search => {
            circ(cv, id, 10.8, 10.8, 6.4);
            line(cv, id, &[(15.6, 15.6), (20.4, 20.4)], false);
        }
        Icon::Tag => {
            let mut pts = vec![(4.0, 4.0), (11.6, 4.0), (20.0, 12.4), (12.4, 20.0), (4.0, 11.6)];
            pts.push((4.0, 4.0));
            line(cv, id, &pts, true);
            dot(cv, id, 8.2, 8.2, 1.15);
        }
        Icon::Sparkle => {
            let mut pts = quad_pts((11.0, 3.8), (12.0, 10.2), (18.2, 11.0));
            pts.extend(quad_pts((18.2, 11.0), (12.0, 11.8), (11.0, 18.2)));
            pts.extend(quad_pts((11.0, 18.2), (10.0, 11.8), (3.8, 11.0)));
            pts.extend(quad_pts((3.8, 11.0), (10.0, 10.2), (11.0, 3.8)));
            line(cv, id, &pts, true);
            let mut small = quad_pts((18.6, 15.6), (19.1, 18.1), (21.4, 18.6));
            small.extend(quad_pts((21.4, 18.6), (19.1, 19.1), (18.6, 21.4)));
            small.extend(quad_pts((18.6, 21.4), (18.1, 19.1), (15.8, 18.6)));
            small.extend(quad_pts((15.8, 18.6), (18.1, 18.1), (18.6, 15.6)));
            line(cv, id, &small, true);
        }
        Icon::Cpu => {
            line(cv, id, &rr_pts(6.4, 6.4, 17.6, 17.6, 2.0), true);
            line(cv, id, &rr_pts(9.8, 9.8, 14.2, 14.2, 1.2), true);
            for t in [9.2, 12.0, 14.8] {
                line(cv, id, &[(t, 3.4), (t, 6.4)], false);
                line(cv, id, &[(t, 17.6), (t, 20.6)], false);
                line(cv, id, &[(3.4, t), (6.4, t)], false);
                line(cv, id, &[(17.6, t), (20.6, t)], false);
            }
        }
        Icon::Person => {
            circ(cv, id, 12.0, 8.4, 3.9);
            let mut pts = arc_pts(12.0, 20.6, 7.4, 180.0, 360.0);
            pts.retain(|p| p.1 <= 20.6);
            line(cv, id, &pts, false);
        }
        Icon::Lens => {
            // droplet / lens with highlight
            let mut pts = quad_pts((12.0, 3.6), (18.6, 11.4), (18.6, 15.0));
            pts.extend(arc_pts(12.0, 15.0, 6.6, 0.0, 180.0));
            pts.extend(quad_pts((5.4, 15.0), (5.4, 11.4), (12.0, 3.6)));
            line(cv, id, &pts, true);
            line(cv, id, &arc_pts(12.0, 15.0, 3.6, 115.0, 205.0), false);
        }
        Icon::Warning => {
            let mut pts = vec![(12.0, 4.6), (20.4, 19.0)];
            pts.extend(quad_pts((20.4, 19.0), (20.9, 20.0), (19.7, 20.0)));
            pts.push((4.3, 20.0));
            pts.extend(quad_pts((4.3, 20.0), (3.1, 20.0), (3.6, 19.0)));
            line(cv, id, &pts, true);
            line(cv, id, &[(12.0, 10.2), (12.0, 15.0)], false);
            dot(cv, id, 12.0, 17.6, 0.95);
        }
    }
}

/// ZED logo, model 33 (Carter's pick): dark navy->blue gradient squircle,
/// white->light-blue sharp Z. Real artwork (assets/logo-model33.png,
/// generated by scripts/make-icon.py from the model-33 source, black
/// corners removed), clipped to the hero squircle. Replaces the old coral
/// spring-Z everywhere the logo is drawn.
pub fn draw_z_logo(cv: &mut Canvas, cx: f32, cy: f32, r: f32) {
    use std::sync::OnceLock;
    static LOGO: OnceLock<(usize, usize, Vec<u8>)> = OnceLock::new();
    let (w, h, rgba) = LOGO.get_or_init(|| {
        let bytes: &[u8] = include_bytes!("../assets/logo-model33.png");
        let mut decoder = png::Decoder::new(bytes);
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().expect("logo png");
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).expect("logo frame");
        buf.truncate(info.buffer_size());
        // EXPAND may yield RGB; normalise to RGBA.
        let rgba = if info.color_type == png::ColorType::Rgba {
            buf
        } else {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for px in buf.chunks_exact(3) {
                out.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
            out
        };
        (info.width as usize, info.height as usize, rgba)
    });
    let rect = Rect::new(cx - r, cy - r, r * 2.0, r * 2.0);
    cv.image_rgba(rect, r * 0.54, *w, *h, rgba);
    cv.rrect_stroke(rect, r * 0.54, 0.8, Color::rgba(140, 180, 255, 70));
}

// ------------------------------------------------------------ app

pub struct App {
    pub tab: Tab,
    pub settings: Settings,
    pub conn: Conn,
    pub error: String,
    pub ca_installed: bool,
    pub log: LogBuffer,
    pub actions: Vec<Action>,
    pub simulate: bool,
    /// Desktop (Windows) shell: shows the Desktop settings section
    /// (system proxy + port) and desktop wording. False on Android.
    pub desktop: bool,
    /// Wide desktop layout (Windows v2): sidebar + multi-column
    /// content instead of the phone page + bottom navbar.
    pub wide: bool,
    hover: Option<(f32, f32)>,
    wide_dx: f32,
    wide_cx: f32,
    wide_head: f32,
    /// Wide sidebar width (dp) from the last draw; TabReveal origin
    /// and hover geometry are computed from it between draws.
    wide_side: f32,
    /// Sidebar hover glow amounts (0..1 per nav item + Start btn),
    /// eased in update() so hover fades instead of snapping.
    side_hover: [f32; 4],
    side_start_hover: f32,
    /// Scroll override while rasterising the TabReveal old page
    /// (its scroll is the previous tab's, not the new tab's).
    wide_scroll_override: Option<f32>,
    pub sysproxy: bool,
    pub port: u16,
    port_edit: String,
    editing_port: bool,
    sysproxy_pos: Phys,

    time: f32,
    uptime: f32,
    sim_timer: f32,
    scroll: [f32; 4],
    content_h: [f32; 4],
    hits: Vec<(Rect, Hit)>,
    toast: Option<(String, f32)>,

    // entrance / cascade clocks (ms)
    entrance_ms: f32,
    entrance_done: bool,
    page_ms: f32,
    cascade_base: f32,
    cascade_dy: f32,
    draw_idx: usize,
    draw_row: usize,
    // Motion.cascade accumulator: next child delay, current card delay
    cascade_d: f32,
    card_delay: f32,
    card_rows: usize,
    // Original cascade runs on the page column's direct children
    // (pinned, title, subtitle, content): the whole content column
    // reveals as ONE child, so every block/row shares its delay.
    cascade_fixed: Option<f32>,
    draw_scroll: f32,
    draw_dh: f32,

    // tab reveal
    prev_tab: Option<Tab>,
    reveal_ms: f32,
    reveal_cx: f32,
    /// Wave origin y (dp). Phone: navbar centre (dh-47, set at draw);
    /// wide: clicked sidebar item centre (set in select_tab).
    reveal_cy: f32,
    // previous page cascade clock at select time (rapid-tap interrupt:
    // original finish() ends the wave instantly, old page cascade
    // animators keep running)
    prev_page_ms: f32,
    prev_cascade_base: f32,
    prev_cascade_dy: f32,
    icon_gesture_ms: [f32; 4],

    // search push/pop: 0 closed, 1 open (animated)
    searching: bool,
    search_anim: f32, // 0..1 progress value
    search_from: f32,
    search_ms: f32,
    search_dur: f32,
    query: String,
    sni_edit: String,
    editing: bool,
    /// Live IME session kind, if any. Set when ShowKeyboard is
    /// emitted, cleared when HideKeyboard is. The user dismissing
    /// the IME (Back/gesture) does not clear it — the session is
    /// still ours, and a re-tap restarts it with the current text.
    /// `set_edit_text` routes by this, not by `editing`/`searching`
    /// (the SNI field also lives inside the search results, where
    /// both flags are set).
    ime_kind: Option<TextInputKind>,
    /// SNI field rect in screen dp from the last draw, so starting
    /// an edit can scroll it (and its Save button) above where the
    /// keyboard + navbar will sit after adjustResize shrinks the
    /// window.
    sni_field_rect: Option<Rect>,
    /// v12: Home SNI row tapped; once the first Settings draw has
    /// refreshed `sni_field_rect`, scroll the field above the
    /// keyboard (consumed in `update`).
    pending_sni_scroll: bool,

    // expandable rows: animated 0..1
    expand_sni: bool,
    expand_ca: bool,
    sni_anim: f32,
    ca_anim: f32,
    sni_anim_from: f32,
    ca_anim_from: f32,
    sni_anim_ms: f32,
    ca_anim_ms: f32,

    // navbar springs
    pill: Phys,
    lift_h: Phys,
    lift_v: Phys,
    bar_press: Phys,
    shift_x: Phys,
    shift_y: Phys,
    compact: Phys,
    stretch: f32,
    bar_drag: Option<(f32, f32, f32, bool, usize)>, // start x, start y, finger target (tabs), dragging, start index
    bar_finger: (f32, f32),
    scroll_accum: f32,

    // toggle
    toggle_pos: Phys,
    toggle_press: Phys,

    // accent cross-fade: mix 0 coral .. 1 icon blue (450ms EASE)
    accent_mix: f32,
    accent_from: f32,
    accent_ms: f32,

    // press sink
    press: Option<(Hit, Rect, f32, f32, bool)>, // hit, rect, x, y, down
    press_ms: f32,

    // scroll physics
    touch: Option<(f32, f32, f32, bool, f32)>, // sx, sy, last y, moved, last t
    scroll_vel: f32,
    flinging: bool,
    touch_glow: (f32, f32, f32, f32), // x, y, alpha, goal

    // Telegram card (v7): bottom glass sheet over About
    tg_open: bool,
    tg_anim: f32, // 0 closed .. 1 open (animated value)
    tg_from: f32,
    tg_ms: f32,
    tg_dur: f32,

    // search page has its own scroll (its content is taller than the
    // screen; v6 pinned it at 0, so bottom rows were unreachable)
    search_scroll: f32,
    search_content_h: f32,

    // Start/Stop pending guards (v7): the platform poll must not flip
    // an optimistic Starting back to Idle while the CA dialog / VPN
    // consent is still on screen, and Stop taps must not spam.
    pending_start: bool,
    pending_stop: bool,

    // marquee / logo
    marquee_x: f32,
    marquee_speed: f32,
    logo_spin_from: f32,
    logo_spin_ms: f32,

    // ---- render caches (perf; look/animation unchanged) ----
    /// Background+dots layers, most recent last, capped at 4 slots
    /// (main / old-page / new-page / search variants alternate).
    bg_cache: Vec<(BgKey, Vec<u32>)>,
    /// TabReveal old-page snapshot: rendered once on the first
    /// reveal frame and composited for every remaining frame. The
    /// old page's cascade clock is therefore frozen at its
    /// first-frame value during the 900ms wave (visually negligible:
    /// the old page is simultaneously pushed, blurred, scaled to
    /// 0.92 and faded to 0.45 alpha). Cleared on select_tab, when
    /// the reveal ends, and on settle. (w, h, pixels)
    reveal_snapshot: Option<(usize, usize, Vec<u32>)>,
    // Composited old-page layer (push+blur+scale+alpha over bg),
    // cached per quantized wave progress: the old page is blurred
    // and fading, so rebuilding it at ~40Hz while the disc/ring/
    // new page run at full frame rate is invisible and removes the
    // single most expensive per-frame pass from most reveal frames.
    reveal_old_cache: Option<(i32, usize, usize, Vec<u32>)>,
    /// Wrapped-text cache so row heights / descriptions / log lines
    /// are wrapped once, not on every frame. RefCell so height
    /// queries can stay `&self` (callers pass subs borrowed from
    /// `self`, e.g. log lines).
    wrap_cache: RefCell<HashMap<u64, WrapEntry>>,
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    pub fn new() -> App {
        let settings = Settings::default();
        App {
            tab: Tab::Home,
            sni_edit: settings.sni.clone(),
            settings,
            conn: Conn::Idle,
            error: String::new(),
            ca_installed: false,
            log: LogBuffer::default(),
            actions: Vec::new(),
            simulate: false,
            desktop: false,
            wide: false,
            hover: None,
            wide_dx: 0.0,
            wide_cx: 0.0,
            wide_head: 0.0,
            wide_side: 260.0,
            side_hover: [0.0; 4],
            side_start_hover: 0.0,
            wide_scroll_override: None,
            sysproxy: true,
            port: 8080,
            port_edit: "8080".to_string(),
            editing_port: false,
            sysproxy_pos: Phys::period(0.42, 0.72, 1.0),
            time: 0.0,
            uptime: 0.0,
            sim_timer: 0.0,
            scroll: [0.0; 4],
            content_h: [0.0; 4],
            hits: Vec::new(),
            toast: None,
            entrance_ms: 0.0,
            entrance_done: false,
            page_ms: 0.0,
            cascade_base: 0.0,
            cascade_dy: 22.0,
            draw_idx: 0,
            draw_row: 0,
            cascade_d: 0.0,
            card_delay: 0.0,
            card_rows: 0,
            cascade_fixed: None,
            draw_scroll: 0.0,
            draw_dh: 800.0,
            prev_tab: None,
            reveal_ms: 9999.0,
            reveal_cx: 61.5,
            reveal_cy: 0.0,
            prev_page_ms: 9999.0,
            prev_cascade_base: 90.0,
            prev_cascade_dy: 22.0,
            icon_gesture_ms: [9999.0; 4],
            searching: false,
            search_anim: 0.0,
            search_from: 0.0,
            search_ms: 9999.0,
            search_dur: 380.0,
            query: String::new(),
            editing: false,
            ime_kind: None,
            sni_field_rect: None,
            pending_sni_scroll: false,
            expand_sni: false,
            expand_ca: false,
            sni_anim: 0.0,
            ca_anim: 0.0,
            sni_anim_from: 0.0,
            ca_anim_from: 0.0,
            sni_anim_ms: 9999.0,
            ca_anim_ms: 9999.0,
            pill: Phys::period(0.4, 0.85, 0.0),
            lift_h: Phys::period(0.3, 0.55, 0.0),
            lift_v: Phys::period(0.3, 0.7, 0.0),
            bar_press: Phys::kc(500.0, 36.0, 0.0),
            shift_x: Phys::kc(260.0, 18.0, 0.0),
            shift_y: Phys::kc(260.0, 18.0, 0.0),
            compact: Phys::kc(220.0, 28.0, 0.0),
            stretch: 0.0,
            bar_drag: None,
            bar_finger: (0.0, 0.0),
            scroll_accum: 0.0,
            toggle_pos: Phys::period(0.42, 0.72, 1.0),
            toggle_press: Phys::period(0.3, 0.62, 0.0),
            accent_mix: 0.0,
            accent_from: 0.0,
            accent_ms: 9999.0,
            press: None,
            press_ms: 9999.0,
            touch: None,
            scroll_vel: 0.0,
            flinging: false,
            touch_glow: (0.0, 0.0, 0.0, 0.0),
            tg_open: false,
            tg_anim: 0.0,
            tg_from: 0.0,
            tg_ms: 9999.0,
            tg_dur: 420.0,
            search_scroll: 0.0,
            search_content_h: 0.0,
            pending_start: false,
            pending_stop: false,
            marquee_x: 0.0,
            marquee_speed: 42.0,
            logo_spin_from: 0.0,
            logo_spin_ms: 9999.0,
            bg_cache: Vec::new(),
            reveal_snapshot: None,
            reveal_old_cache: None,
            wrap_cache: RefCell::new(HashMap::new()),
        }
    }

    pub fn load_settings(&mut self, s: Settings) {
        self.sni_edit = s.sni.clone();
        self.toggle_pos.x = if s.dark { 1.0 } else { 0.0 };
        self.toggle_pos.target = self.toggle_pos.x;
        // Restored accent applies instantly, no cross-fade on launch.
        self.accent_mix = accent_mix_of(s.accent);
        self.accent_from = self.accent_mix;
        self.accent_ms = 9999.0;
        self.settings = s;
    }

    pub fn load_desktop(&mut self, sysproxy: bool, port: u16) {
        self.desktop = true;
        self.sysproxy = sysproxy;
        self.port = port;
        self.port_edit = port.to_string();
        self.sysproxy_pos.x = if sysproxy { 1.0 } else { 0.0 };
        self.sysproxy_pos.target = self.sysproxy_pos.x;
    }

    fn palette(&self) -> Palette {
        palette(self.settings.dark, self.accent_mix)
    }

    /// Enable the wide desktop layout (Windows). Phone layout and
    /// Android are untouched when false.
    pub fn set_wide(&mut self, wide: bool) {
        self.wide = wide;
        if wide {
            self.desktop = true;
        }
    }

    pub fn hover_move(&mut self, x: f32, y: f32) {
        self.hover = Some((x, y));
    }

    pub fn hover_clear(&mut self) {
        self.hover = None;
    }

    /// Any live hit under a point (desktop hand cursor).
    pub fn hit_at(&self, x: f32, y: f32) -> bool {
        self.hits.iter().any(|(r, _)| r.contains(x, y))
    }

    pub fn set_platform_state(&mut self, running: bool, starting: bool, ca: bool, error: &str, new_log: &str) {
        self.ca_installed = ca;
        if !new_log.is_empty() {
            // Follow the log tail only if the reader is already at
            // (near) the bottom of the Log tab; never yank them away
            // from lines they scrolled up to read.
            let follow = self.tab == Tab::Log
                && !self.searching
                && self.scroll[Tab::Log as usize] >= self.max_scroll(Tab::Log) - 90.0;
            self.log.push_block(new_log);
            if follow {
                self.scroll[Tab::Log as usize] = self.content_h[Tab::Log as usize];
            }
        }
        let next = if running {
            Conn::Running
        } else if starting {
            Conn::Starting
        } else {
            Conn::Idle
        };
        if next == Conn::Running && self.conn != Conn::Running {
            self.uptime = 0.0;
        }
        if next != Conn::Idle {
            self.pending_start = false;
        }
        if next == Conn::Idle {
            self.pending_stop = false;
            if self.pending_start && error.is_empty() {
                // CA dialog / VPN consent still on screen: the core
                // has not started yet, but the tap was accepted.
                // Stay in Starting instead of flipping back to Start
                // (which invited a second tap and a second dialog).
                self.conn = Conn::Starting;
                return;
            }
            self.pending_start = false;
        }
        self.conn = next;
        if next == Conn::Idle {
            // Mirror the platform error exactly: an empty error
            // clears a stale one instead of showing it forever.
            self.error = error.to_string();
        } else {
            self.error.clear();
        }
    }

    fn max_scroll(&self, tab: Tab) -> f32 {
        (self.content_h[tab as usize] - self.draw_dh).max(0.0)
    }

    pub fn update(&mut self, dt: f32) {
        let dt = dt.min(0.1);
        self.time += dt;
        // v12 Home->SNI jump: the first Settings draw after the tap
        // has refreshed sni_field_rect (it was cleared on the tap so
        // a stale rect from an earlier visit cannot scroll wrong);
        // now put the field + Save above the opening keyboard.
        if self.pending_sni_scroll && self.tab == Tab::Settings && self.sni_field_rect.is_some() {
            self.pending_sni_scroll = false;
            if self.editing {
                self.ensure_sni_field_visible();
            }
        }
        let ms = dt * 1000.0;
        if !self.entrance_done {
            self.entrance_ms += ms;
            if self.entrance_ms > 2600.0 {
                self.entrance_done = true;
            }
        }
        self.page_ms += ms;
        self.reveal_ms += ms;
        self.tg_ms += ms;
        {
            // Telegram card: open 420ms EXPO_OUT (search-push curve),
            // close 300ms EASE (expand-close curve).
            let goal = if self.tg_open { 1.0 } else { 0.0 };
            let t = clamp01(self.tg_ms / self.tg_dur);
            let e = if self.tg_open { expo_out(t) } else { ease_curve(t) };
            self.tg_anim = lerp(self.tg_from, goal, e);
        }
        self.search_ms += ms;
        self.sni_anim_ms += ms;
        self.ca_anim_ms += ms;
        self.press_ms += ms;
        self.logo_spin_ms += ms;
        for g in &mut self.icon_gesture_ms {
            *g += ms;
        }
        // search push/pop value
        {
            let goal = if self.searching { 1.0 } else { 0.0 };
            let t = clamp01(self.search_ms / self.search_dur);
            let e = if self.searching { expo_out(t) } else { ease_curve(t) };
            self.search_anim = lerp(self.search_from, goal, e);
        }
        // expand values (open 300 / close 240, EASE)
        let expand_val = |from: f32, open: bool, elapsed: f32| {
            let dur = if open { 300.0 } else { 240.0 };
            lerp(from, if open { 1.0 } else { 0.0 }, ease_curve(clamp01(elapsed / dur)))
        };
        self.sni_anim = expand_val(self.sni_anim_from, self.expand_sni, self.sni_anim_ms);
        self.ca_anim = expand_val(self.ca_anim_from, self.expand_ca, self.ca_anim_ms);

        // navbar springs
        let travelling = (self.pill.target - self.pill.x).abs() >= 0.12 || self.bar_drag.map(|d| d.3).unwrap_or(false);
        self.lift_h.target = if travelling { 1.0 } else { 0.0 };
        self.lift_v.target = self.lift_h.target;
        if self.bar_drag.map(|d| d.3).unwrap_or(false) {
            // GlassBar drag: pill follows finger with tau 40ms lag,
            // velocity tracked for stretch (original step()).
            let goal = self.bar_drag.unwrap().2;
            let before = self.pill.x;
            self.pill.x += (goal - self.pill.x) * (1.0 - (-dt / 0.04).exp());
            self.pill.target = self.pill.x;
            self.pill.v = if dt > 0.0 { (self.pill.x - before) / dt } else { 0.0 };
        } else {
            self.pill.step(dt);
        }
        self.lift_h.step(dt);
        self.lift_v.step(dt);
        self.bar_press.step(dt);
        self.shift_x.step(dt);
        self.shift_y.step(dt);
        self.compact.step(dt);
        // stretch from travel velocity, tau 60ms
        let seg = 79.0;
        let want = (self.pill.v.abs() * seg * 6e-5).min(0.12);
        self.stretch += (want - self.stretch) * (1.0 - (-dt / 0.06).exp());

        // Sidebar hover glow: ease toward hovered item / Start btn.
        if self.wide {
            let k = 1.0 - (-dt / 0.09).exp();
            for i in 0..4 {
                let rect = Rect::new(16.0, 122.0 + 62.0 * i as f32, self.wide_side - 32.0, 54.0);
                let goal = if self.hover.map(|(hx, hy)| rect.contains(hx, hy)).unwrap_or(false) {
                    1.0
                } else {
                    0.0
                };
                self.side_hover[i] += (goal - self.side_hover[i]) * k;
            }
            let vh = self.draw_dh;
            let btn = Rect::new(30.0, vh - 16.0 - 168.0 + 168.0 - 14.0 - 50.0, self.wide_side - 60.0, 50.0);
            let goal = if self.hover.map(|(hx, hy)| btn.contains(hx, hy)).unwrap_or(false) {
                1.0
            } else {
                0.0
            };
            self.side_start_hover += (goal - self.side_start_hover) * k;
        }

        self.toggle_pos.step(dt);
        self.sysproxy_pos.step(dt);
        self.toggle_press.step(dt);

        // accent cross-fade (450ms, EASE curve like expand rows)
        self.accent_ms += ms;
        {
            let goal = accent_mix_of(self.settings.accent);
            let t = ease_curve(clamp01(self.accent_ms / 450.0));
            self.accent_mix = lerp(self.accent_from, goal, t);
        }

        // search page scroll clamp (no fling there; direct drag only).
        // While editing, the scroll may legitimately sit past the
        // full-height max (ensure_sni_field_visible pre-scrolled
        // for the keyboard); clamping would undo that before
        // adjustResize shrinks the window and raises the max.
        if self.touch.is_none() && !self.editing {
            let max = (self.search_content_h - self.draw_dh).max(0.0);
            let clamped = self.search_scroll.clamp(0.0, max);
            if (self.search_scroll - clamped).abs() > 0.01 {
                self.search_scroll += (clamped - self.search_scroll) * (1.0 - (-dt * 10.0).exp());
            } else {
                self.search_scroll = clamped;
            }
        }
        // scroll fling + overscroll spring-back
        if self.flinging && self.touch.is_none() {
            let i = self.tab as usize;
            self.scroll[i] += self.scroll_vel * dt;
            self.scroll_vel *= (-dt * 2.4).exp();
            let max = self.max_scroll(self.tab);
            if self.scroll[i] < 0.0 || self.scroll[i] > max {
                self.scroll_vel *= (-dt * 8.0).exp();
            }
            if self.scroll_vel.abs() < 12.0 {
                self.flinging = false;
            }
            self.on_scroll_delta(self.scroll_vel * dt);
        }
        if self.touch.is_none() && !self.flinging && !self.editing {
            let i = self.tab as usize;
            let max = self.max_scroll(self.tab);
            let clamped = self.scroll[i].clamp(0.0, max);
            if (self.scroll[i] - clamped).abs() > 0.01 {
                self.scroll[i] += (clamped - self.scroll[i]) * (1.0 - (-dt * 10.0).exp());
            } else {
                self.scroll[i] = clamped;
            }
        }
        // touch glow fade (220 in / 700 out, POWER3_OUT approximated by rate)
        {
            let (x, y, a, goal) = self.touch_glow;
            let rate = if goal > a { dt / 0.22 } else { dt / 0.7 };
            let na = a + (goal - a) * (1.0 - (-rate * 3.0).exp());
            self.touch_glow = (x, y, na, goal);
        }
        // marquee: idle 42dp/s, scroll push decays
        // Marquee view exists only on About: fresh offset/speed each
        // entry, frozen while detached (original onAttached/onDetached)
        // and while hidden under the Telegram card / search.
        if self.tab == Tab::About && !self.searching && !self.tg_open {
            self.marquee_speed += (42.0 - self.marquee_speed) * (dt * 3.2).min(1.0);
            self.marquee_x += self.marquee_speed * dt;
        }

        if self.conn == Conn::Running {
            self.uptime += dt;
        }
        if let Some((_, t)) = &mut self.toast {
            *t -= dt;
            if *t <= 0.0 {
                self.toast = None;
            }
        }
        if self.simulate && self.sim_timer > 0.0 {
            self.sim_timer -= dt;
            if self.sim_timer <= 0.0 && self.conn == Conn::Starting {
                self.pending_start = false;
                self.conn = Conn::Running;
                self.uptime = 0.0;
                self.log.push_block(
                    "tunnel up (proxy 127.0.0.1:43117, CA ca.crt.pem)\nCONNECT example.com -> direct (SNI shield ready)",
                );
            }
        }
    }

    fn on_scroll_delta(&mut self, dy: f32) {
        // GlassBar compact: down >24 compacts, up <-12 expands.
        self.scroll_accum += dy;
        if self.scroll_accum > 24.0 {
            self.compact.target = 1.0;
        } else if self.scroll_accum < -12.0 {
            self.compact.target = 0.0;
            self.scroll_accum = 0.0;
        }
        if self.scroll[self.tab as usize] <= 0.0 {
            self.compact.target = 0.0;
            self.scroll_accum = 0.0;
        }
        // Marquee scroll push.
        self.marquee_speed = (self.marquee_speed + dy * 9.0).clamp(-924.0, 924.0);
    }

    fn toast(&mut self, msg: &str) {
        self.toast = Some((msg.to_string(), 2.6));
    }

    pub fn set_scroll(&mut self, tab: Tab, y: f32) {
        self.scroll[tab as usize] = y.max(0.0);
    }

    /// Skip entrance/cascade to settled state (proof renders).
    pub fn settle(&mut self) {
        self.reveal_snapshot = None;
        self.reveal_old_cache = None;
        self.entrance_done = true;
        self.entrance_ms = 9999.0;
        self.page_ms = 9999.0;
        self.reveal_ms = 9999.0;
        self.prev_tab = None;
        self.search_ms = 9999.0;
        self.sni_anim_ms = 9999.0;
        self.ca_anim_ms = 9999.0;
        self.sni_anim = if self.expand_sni { 1.0 } else { 0.0 };
        self.ca_anim = if self.expand_ca { 1.0 } else { 0.0 };
        self.pill.x = self.tab as usize as f32;
        self.pill.target = self.pill.x;
        self.pill.v = 0.0;
        self.lift_h.x = 0.0;
        self.lift_v.x = 0.0;
        self.stretch = 0.0;
        self.compact.x = 0.0;
        self.compact.target = 0.0;
        self.toggle_pos.x = if self.settings.dark { 1.0 } else { 0.0 };
        self.toggle_pos.target = self.toggle_pos.x;
        self.accent_mix = accent_mix_of(self.settings.accent);
        self.accent_from = self.accent_mix;
        self.accent_ms = 9999.0;
        self.tg_anim = if self.tg_open { 1.0 } else { 0.0 };
        self.tg_from = self.tg_anim;
        self.tg_ms = 9999.0;
        self.update(0.001);
        self.page_ms = 9999.0;
    }

    /// Whether anything beyond the always-on ambient motion (dot
    /// lights, pulse dot, logo float) is currently animating. The
    /// platform loop paces `Active` at 120fps and `AmbientOnly` at
    /// 60fps.
    pub fn anim_state(&self) -> AnimState {
        fn moving(s: &Phys) -> bool {
            (s.x - s.target).abs() > 0.001 || s.v.abs() > 0.005
        }
        let scroll_spring_back = {
            let i = self.tab as usize;
            let max = self.max_scroll(self.tab);
            self.scroll[i] < -0.01 || self.scroll[i] > max + 0.01
        };
        let search_spring_back = {
            let max = (self.search_content_h - self.draw_dh).max(0.0);
            self.search_scroll < -0.01 || self.search_scroll > max + 0.01
        };
        let glow_fading = (self.touch_glow.3 - self.touch_glow.2).abs() > 0.01;
        let active = !self.entrance_done
            || (self.prev_tab.is_some() && self.reveal_ms < 900.0)
            || self.search_ms < self.search_dur
            || self.tg_ms < self.tg_dur
            || self.press.is_some()
            || self.press_ms < 380.0
            || self.touch.is_some()
            || self.bar_drag.is_some()
            || self.flinging
            || scroll_spring_back
            || search_spring_back
            || moving(&self.pill)
            || moving(&self.lift_h)
            || moving(&self.lift_v)
            || moving(&self.bar_press)
            || moving(&self.shift_x)
            || moving(&self.shift_y)
            || moving(&self.compact)
            || moving(&self.toggle_pos)
            || moving(&self.sysproxy_pos)
            || moving(&self.toggle_press)
            || self.stretch > 0.001
            || self.accent_ms < 450.0
            || self.sni_anim_ms < 320.0
            || self.ca_anim_ms < 320.0
            || (self.tab == Tab::About && !self.searching && !self.tg_open) // marquee (hidden under the card)
            || self.logo_spin_ms < 1600.0
            || self.icon_gesture_ms.iter().any(|g| *g < 1400.0)
            || self.toast.is_some()
            || self.side_hover.iter().any(|h| *h > 0.01 && *h < 0.99)
            || (self.side_start_hover > 0.01 && self.side_start_hover < 0.99)
            || self.editing || self.editing_port // cursor blink
            || glow_fading;
        if active {
            AnimState::Active
        } else {
            AnimState::AmbientOnly
        }
    }

    /// Animations whose per-frame cost is dominated by full-screen
    /// passes (wave composite, modal backdrop blur, search push):
    /// the Android shell renders these at a lower internal scale.
    pub fn heavy_anim(&self) -> bool {
        (self.prev_tab.is_some() && self.reveal_ms < 900.0)
            || self.tg_anim > 0.001
            || (self.search_anim > 0.001 && self.search_anim < 0.999)
    }

    pub fn is_animating(&self) -> bool {
        self.anim_state() == AnimState::Active
    }

    pub fn select_tab(&mut self, tab: Tab) {
        if tab == self.tab && !self.searching {
            // Same tab: no wave (original), just the icon gesture.
            self.compact.target = 0.0;
            if self.wide {
                self.icon_gesture_ms[tab as usize] = 0.0;
            }
            return;
        }
        // A new reveal renders a fresh old-page snapshot.
        self.reveal_snapshot = None;
        self.reveal_old_cache = None;
        // TabReveal.finish(): a wave in flight ends instantly; the
        // current page becomes the old page with its cascade clock
        // preserved (its reveal animators keep running in original).
        self.prev_tab = Some(self.tab);
        self.prev_page_ms = self.page_ms;
        self.prev_cascade_base = self.cascade_base;
        self.prev_cascade_dy = self.cascade_dy;
        self.reveal_ms = 0.0;
        if self.wide {
            // Wave is born at the clicked sidebar item's centre and
            // reveals across the main content area; the sidebar
            // itself stays put (drawn over the wave).
            self.reveal_cx = self.wide_side / 2.0;
            self.reveal_cy = 122.0 + 62.0 * (tab as usize as f32) + 27.0;
        } else {
            self.reveal_cx = 22.0 + 79.0 * (tab as usize as f32) + 39.5;
            self.reveal_cy = 0.0; // phone: dh-47 at draw time
        }
        self.tab = tab;
        if tab == Tab::About {
            self.marquee_x = 0.0;
            self.marquee_speed = 42.0;
        }
        self.pill.target = tab as usize as f32;
        self.icon_gesture_ms[tab as usize] = 0.0;
        self.page_ms = 0.0;
        self.cascade_base = 90.0;
        self.cascade_dy = 22.0;
        self.scroll[tab as usize] = 0.0;
        self.scroll_accum = 0.0;
        self.compact.target = 0.0;
        self.flinging = false;
        if self.searching {
            self.searching = false;
            self.search_from = self.search_anim;
            self.search_ms = 0.0;
            self.search_dur = 320.0;
        }
        if self.editing {
            self.editing = false;
        }
        if self.ime_kind.is_some() {
            // Leaving via the navbar must not leave the IME up over
            // the new tab (search used to leak it exactly this way).
            self.hide_keyboard();
        }
        if self.tg_open {
            self.close_telegram();
        }
    }

    pub fn telegram_open(&self) -> bool {
        self.tg_open
    }

    fn open_telegram(&mut self) {
        if self.tg_open {
            return;
        }
        self.tg_open = true;
        self.tg_from = self.tg_anim;
        self.tg_ms = 0.0;
        self.tg_dur = 420.0;
        self.flinging = false;
    }

    fn close_telegram(&mut self) {
        if !self.tg_open {
            return;
        }
        self.tg_open = false;
        self.tg_from = self.tg_anim;
        self.tg_ms = 0.0;
        self.tg_dur = 300.0;
    }

    /// System Back. Returns true when consumed (card / search /
    /// editing dismissed); false lets the platform exit the app.
    /// v6 swallowed Back entirely, so none of these could be left
    /// and the app could not be exited with Back either.
    pub fn back(&mut self) -> bool {
        // Note: while the IME is visible, system Back hides the IME
        // and usually never reaches the app. That leaves `editing` /
        // `searching` set, which is consistent: the field still
        // shows the caret and a re-tap restarts the IME session.
        // This path is Back with the IME already down.
        if self.tg_open {
            self.close_telegram();
            true
        } else if self.editing && self.ime_kind == Some(TextInputKind::Sni) {
            // SNI edit inside the search results: Back ends the edit
            // first, the search page stays.
            self.editing = false;
            self.hide_keyboard();
            true
        } else if self.searching {
            self.on_hit(Hit::BackSearch);
            true
        } else if self.editing {
            self.editing = false;
            self.hide_keyboard();
            true
        } else {
            false
        }
    }

    /// Whether a text field is being edited/searched. The platform
    /// loop uses this (plus its own session flag) to gate the IME
    /// text poll and to keep hardware KeyEvents from double-typing
    /// alongside the hidden EditText.
    pub fn text_input_active(&self) -> bool {
        self.editing || self.searching
    }

    fn show_keyboard(&mut self, kind: TextInputKind, initial: String) {
        self.ime_kind = Some(kind);
        self.actions.push(Action::ShowKeyboard { initial, kind });
    }

    fn hide_keyboard(&mut self) {
        self.ime_kind = None;
        self.actions.push(Action::HideKeyboard);
    }

    /// Scroll Settings/search so the SNI field and its Save button
    /// stay visible once the keyboard opens. The manifest uses
    /// adjustResize, so the window (and `draw_dh`) shrinks to the
    /// area above the keyboard and the navbar rides up to just
    /// above it, covering the bottom ~96dp of the resized window.
    /// Anticipate that at tap time (keyboard height ~45% of the
    /// full window is a safe over-estimate) instead of reacting
    /// after the resize, when the field may already be covered.
    /// Capped so the field never scrolls under the pinned bar.
    fn ensure_sni_field_visible(&mut self) {
        let Some(r) = self.sni_field_rect else { return };
        // A tall window means the keyboard is still down and
        // adjustResize is about to shrink it; a short one is
        // already resized (re-tap with the keyboard up), so its
        // full height is the visible area and no anticipatory
        // scroll is wanted.
        let visible_h = if self.draw_dh > 600.0 {
            (self.draw_dh * 0.55).max(240.0)
        } else {
            self.draw_dh
        };
        // Field above the viewport / under the pinned bar (Home
        // jump after Settings was left scrolled far down): scroll
        // back up so the field sits below the bar.
        if r.y < 70.0 {
            let up = 70.0 - r.y;
            if self.searching {
                self.search_scroll = (self.search_scroll - up).max(0.0);
            } else {
                let i = self.tab as usize;
                self.scroll[i] = (self.scroll[i] - up).max(0.0);
            }
            self.flinging = false;
            return;
        }
        let limit = visible_h - 96.0; // navbar rides above keyboard
        let want = r.y + r.h + 57.0 - limit; // field + Save button
        if want <= 0.0 {
            return;
        }
        let delta = want.min((r.y - 70.0).max(0.0));
        if delta <= 0.0 {
            return;
        }
        if self.searching {
            let max = (self.search_content_h - visible_h).max(0.0);
            self.search_scroll = (self.search_scroll + delta).min(max.max(self.search_scroll));
        } else {
            let i = self.tab as usize;
            let max = (self.content_h[i] - visible_h).max(0.0);
            self.scroll[i] = (self.scroll[i] + delta).min(max.max(self.scroll[i]));
        }
        self.flinging = false;
    }

    /// Centre of a named hit rect from the last draw, in design dp.
    /// Proof-render / test support (the render tool taps real rects
    /// instead of hardcoding coordinates that rot when layout moves).
    pub fn hit_center(&self, name: &str) -> Option<(f32, f32)> {
        let want = match name {
            "telegram-row" => Hit::TelegramCard,
            "telegram-personal" => Hit::Telegram(0),
            "telegram-channel" => Hit::Telegram(1),
            "telegram-backdrop" => Hit::TelegramBackdrop,
            "connect" => Hit::Connect,
            "copy-log" => Hit::CopyLog,
            "clear-log" => Hit::ClearLog,
            "find-setting" => Hit::FindSetting,
            "sni-field" => Hit::SniField,
            "home-sni" => Hit::HomeSni,
            "save-sni" => Hit::SaveSni,
            _ => return None,
        };
        self.hits
            .iter()
            .rev()
            .find(|(_, h)| *h == want)
            .map(|(r, _)| (r.cx(), r.cy()))
    }

    pub fn tap_connect(&mut self) {
        match self.conn {
            // v12: a Stop is still draining in the shim (conn is
            // optimistically Idle after cancelling a start).
            // Starting again now races the old shutdown, which
            // could stop the new tunnel; wait for the poll to
            // confirm Idle (it clears pending_stop).
            Conn::Idle if self.pending_stop => {
                self.toast("Stopping\u{2026}");
            }
            Conn::Idle => match validate_sni(&self.settings.sni) {
                Ok(sni) => {
                    self.error.clear();
                    self.conn = Conn::Starting;
                    self.pending_start = true;
                    self.pending_stop = false;
                    if self.simulate {
                        self.sim_timer = 0.9;
                    } else {
                        self.actions.push(Action::StartVpn { sni });
                    }
                }
                Err(e) => self.error = e,
            },
            Conn::Starting => {
                // Cancel a start that is still in the CA dialog /
                // consent / core-startup phase.
                self.pending_start = false;
                if self.simulate {
                    self.sim_timer = 0.0;
                    self.conn = Conn::Idle;
                } else {
                    self.pending_stop = true;
                    self.actions.push(Action::StopVpn);
                    // Optimistic Idle: the poll confirms; pending_stop
                    // only guards against re-Start spam in between via
                    // the Starting state below if the core does come up.
                    self.conn = Conn::Idle;
                }
            }
            Conn::Running => {
                if self.pending_stop {
                    return; // already stopping; do not spam the shim
                }
                if self.simulate {
                    self.conn = Conn::Idle;
                    self.log.push_block("disconnected");
                } else {
                    self.pending_stop = true;
                    self.actions.push(Action::StopVpn);
                }
            }
        }
    }

    fn save_sni(&mut self) {
        if self.conn != Conn::Idle {
            self.toast("Stop first, then edit the SNI");
            return;
        }
        match validate_sni(&self.sni_edit) {
            Ok(sni) => {
                self.settings.sni = sni.clone();
                self.sni_edit = sni;
                self.editing = false;
                self.hide_keyboard();
                self.actions.push(Action::SaveSettings(self.settings.clone()));
                self.toast("SNI saved");
            }
            Err(e) => self.toast(&e),
        }
    }

    fn save_port(&mut self) {
        if self.conn != Conn::Idle {
            self.toast("Stop first, then edit the port");
            return;
        }
        match self.port_edit.trim().parse::<u16>() {
            Ok(p) if p != 0 => {
                self.port = p;
                self.port_edit = p.to_string();
                self.editing_port = false;
                self.hide_keyboard();
                self.actions.push(Action::SaveDesktop { sysproxy: self.sysproxy, port: p });
                self.toast("Port saved");
            }
            _ => self.toast("Invalid port (1-65535)"),
        }
    }

    fn set_accent(&mut self, accent: Accent) {
        if self.settings.accent == accent {
            return;
        }
        self.settings.accent = accent;
        // Cross-fade from wherever the mix currently is (mid-fade taps
        // reverse smoothly), then persist like the theme toggle does.
        self.accent_from = self.accent_mix;
        self.accent_ms = 0.0;
        self.actions.push(Action::SaveSettings(self.settings.clone()));
    }

    fn toggle_theme(&mut self) {
        self.settings.dark = !self.settings.dark;
        self.toggle_pos.target = if self.settings.dark { 1.0 } else { 0.0 };
        self.actions.push(Action::SaveSettings(self.settings.clone()));
    }

    fn on_hit(&mut self, hit: Hit) {
        match hit {
            Hit::Tab(t) => self.select_tab(t),
            Hit::Connect => self.tap_connect(),
            Hit::InstallCa => {
                if self.simulate {
                    self.toast("Certificate install opens Android settings");
                } else {
                    self.actions.push(Action::InstallCa);
                }
            }
            Hit::GoSettings => self.select_tab(Tab::Settings),
            Hit::GoLog => self.select_tab(Tab::Log),
            Hit::CopyLog => {
                if self.log.is_empty() {
                    self.toast("Log is empty");
                } else {
                    let text = self.log.as_text();
                    if !self.simulate {
                        self.actions.push(Action::CopyText(text));
                    }
                    self.toast("Log copied");
                }
            }
            Hit::ClearLog => {
                if self.log.is_empty() {
                    self.toast("Log is empty");
                } else {
                    self.log.clear();
                    self.scroll[Tab::Log as usize] = 0.0;
                    self.toast("Log cleared");
                }
            }
            Hit::HomeSni => {
                // v12: the Home "SNI shield host" row now leads to
                // the edit instead of doing nothing. Same rule as
                // the Settings field: no editing while running.
                if self.conn != Conn::Idle {
                    self.toast("Stop first, then edit the SNI");
                } else {
                    self.select_tab(Tab::Settings);
                    // select_tab ends any edit session; start the
                    // SNI one now, and scroll once the first
                    // Settings draw refreshes the field rect.
                    self.sni_field_rect = None;
                    self.pending_sni_scroll = true;
                    self.editing = true;
                    let initial = self.sni_edit.clone();
                    self.show_keyboard(TextInputKind::Sni, initial);
                }
            }
            Hit::SniField => {
                if self.conn == Conn::Idle {
                    self.editing = true;
                    self.ensure_sni_field_visible();
                    // Seed (or re-seed, after an IME dismissal) the
                    // hidden EditText with the current edit text.
                    let initial = self.sni_edit.clone();
                    self.show_keyboard(TextInputKind::Sni, initial);
                } else {
                    self.toast("Stop first, then edit the SNI");
                }
            }
            Hit::SaveSni => self.save_sni(),
            Hit::ToggleTheme => self.toggle_theme(),
            Hit::Accent(a) => self.set_accent(a),
            Hit::ResetSni => {
                if self.conn != Conn::Idle {
                    // Same rule as editing the field: the running
                    // tunnel keeps the SNI it started with, so Home
                    // must not show a different one mid-connection.
                    self.toast("Stop first, then edit the SNI");
                    return;
                }
                self.settings.sni = "google.com".to_string();
                self.sni_edit = self.settings.sni.clone();
                if self.editing {
                    // A live IME session still holds the old text;
                    // end it so the next keystroke cannot resurrect
                    // the pre-reset value over the reset.
                    self.editing = false;
                    self.hide_keyboard();
                }
                self.actions.push(Action::SaveSettings(self.settings.clone()));
                self.toast("SNI: google.com");
            }
            Hit::ExpandSni => {
                self.expand_sni = !self.expand_sni;
                self.sni_anim_from = self.sni_anim;
                self.sni_anim_ms = 0.0;
            }
            Hit::ExpandCa => {
                self.expand_ca = !self.expand_ca;
                self.ca_anim_from = self.ca_anim;
                self.ca_anim_ms = 0.0;
            }
            Hit::FindSetting => {
                self.searching = true;
                // Leaving an SNI edit for search: the unsaved edit
                // text is kept, the session switches to the query.
                self.editing = false;
                self.query.clear();
                self.search_scroll = 0.0;
                self.search_from = self.search_anim;
                self.search_ms = 0.0;
                self.search_dur = 380.0;
                self.page_ms = 0.0;
                self.cascade_base = 110.0;
                self.cascade_dy = 18.0;
                // Search field sits at the top of the page, already
                // above any keyboard; no scroll adjustment needed.
                self.show_keyboard(TextInputKind::Search, String::new());
            }
            Hit::BackSearch => {
                self.searching = false;
                self.editing = false;
                self.search_from = self.search_anim;
                self.search_ms = 0.0;
                self.search_dur = 320.0;
                self.hide_keyboard();
            }
            Hit::SearchField => {
                // Re-tap after Done / IME dismissal reopens with the
                // current query intact.
                let initial = self.query.clone();
                self.show_keyboard(TextInputKind::Search, initial);
            }
            Hit::Logo => {
                self.logo_spin_from = self.logo_angle();
                self.logo_spin_ms = 0.0;
            }
            Hit::Link(i) => {
                let url = [
                    "https://github.com/amirh00sain/zed",
                    "https://t.me/amirh00sain",
                    "https://daramet.com/spiderpanel",
                ][i];
                if !self.simulate {
                    self.actions.push(Action::OpenUrl(url.to_string()));
                } else {
                    self.toast(url);
                }
            }
            Hit::ToggleSysproxy => {
                self.sysproxy = !self.sysproxy;
                self.sysproxy_pos.target = if self.sysproxy { 1.0 } else { 0.0 };
                self.actions.push(Action::SaveDesktop { sysproxy: self.sysproxy, port: self.port });
                self.toast(if self.sysproxy { "System proxy on" } else { "System proxy off" });
            }
            Hit::PortField => {
                if self.conn == Conn::Idle {
                    self.editing_port = true;
                    self.editing = false;
                    let initial = self.port_edit.clone();
                    self.show_keyboard(TextInputKind::Port, initial);
                } else {
                    self.toast("Stop first, then edit the port");
                }
            }
            Hit::SavePort => self.save_port(),
            Hit::TelegramCard => self.open_telegram(),
            Hit::TelegramBackdrop => self.close_telegram(),
            Hit::Telegram(i) => {
                if !self.tg_open {
                    return; // exit animation: rows no longer live
                }
                let url = TELEGRAM_OPTIONS[i].2;
                self.close_telegram();
                if !self.simulate {
                    self.actions.push(Action::OpenUrl(url.to_string()));
                } else {
                    self.toast(url);
                }
            }
        }
    }

    fn logo_angle(&self) -> f32 {
        self.logo_spin_from + 360.0 * spring_prog(0.7, 0.6, self.logo_spin_ms / 1000.0)
    }

    /// Register a page-content hit rect. Content is drawn under a
    /// -scroll transform, so the rect stored for touch must be in
    /// screen coordinates (v6 stored content coordinates: after
    /// scrolling, taps landed on the wrong rows). Pinned-bar and
    /// navbar hits are already screen-space and push directly.
    fn push_hit(&mut self, rect: Rect, hit: Hit) {
        self.hits.push((Rect::new(rect.x, rect.y - self.draw_scroll, rect.w, rect.h), hit));
    }

    // ---- touch (design dp coordinates) ----

    fn bar_rect(&self) -> Rect {
        Rect::new(22.0, self.draw_dh - 80.0, 316.0, 66.0)
    }

    pub fn touch_down(&mut self, x: f32, y: f32) {
        if !self.entrance_done {
            self.entrance_done = true;
            self.entrance_ms = 9999.0;
            self.page_ms = 9999.0;
        }
        self.flinging = false;
        self.touch_glow = (x, y, self.touch_glow.2, 1.0);
        let bar = self.bar_rect();
        // While the Telegram card is up, the navbar underneath is
        // inert (its hits are cleared in draw; the drag must not
        // start either).
        if !self.wide && bar.contains(x, y) && self.tg_anim <= 0.001 {
            self.bar_drag = Some((x, y, self.pill.x, false, self.tab as usize));
            self.bar_finger = (x, y);
            self.bar_press.target = 1.0;
            self.compact.target = 0.0;
            self.update_bar_shift(x, y);
        }
        if let Some((r, hit)) = self.hits.iter().rev().find(|(r, _)| r.contains(x, y)) {
            let (r, hit) = (*r, *hit);
            // Press sink/ripple draw in content space; convert the
            // screen-space hit rect back by the page scroll (search,
            // card, navbar and pinned hits are screen-space already).
            let off = if self.wide {
                0.0 // wide hits/press are screen-space
            } else {
                match hit {
                    Hit::Tab(_) | Hit::BackSearch | Hit::Telegram(_) | Hit::TelegramBackdrop => 0.0,
                    _ if self.searching => self.search_scroll,
                    _ => self.scroll[self.tab as usize],
                }
            };
            let r = Rect::new(r.x, r.y + off, r.w, r.h);
            self.press = Some((hit, r, x, y + off, true));
            self.press_ms = 0.0;
            if hit == Hit::ToggleTheme {
                self.toggle_press = Phys::period(0.3, 0.62, self.toggle_press.x);
                self.toggle_press.target = 1.0;
            }
        }
        self.touch = Some((x, y, y, false, self.time));
        self.scroll_vel = 0.0;
    }

    fn update_bar_shift(&mut self, x: f32, y: f32) {
        if let Some((sx, sy, _, _, _)) = self.bar_drag {
            let rubber = |d: f32, max: f32| {
                d.signum() * max * (1.0 - 1.0 / (d.abs() / max * 0.55 + 1.0))
            };
            self.shift_x.target = rubber(x - sx, 5.0);
            self.shift_y.target = rubber(y - sy, 2.5);
        }
    }

    pub fn touch_move(&mut self, x: f32, y: f32) {
        self.touch_glow.0 = x;
        self.touch_glow.1 = y;
        if self.tg_anim > 0.001 {
            // Card is modal: dragging must not scroll the page behind.
            if let Some((sx, sy, _last, _, last_t)) = self.touch {
                let moved = (y - sy).abs() > 8.0;
                if moved {
                    self.press = None;
                }
                self.touch = Some((sx, sy, y, moved, last_t));
            }
            return;
        }
        if let Some((sx, sy, finger, dragging, start_index)) = self.bar_drag {
            self.bar_finger = (x, y);
            self.update_bar_shift(x, y);
            let dx = x - sx;
            let dy = y - sy;
            let now_drag = dragging || (dx.abs() > 8.0 && dx.abs() > dy.abs());
            if now_drag {
                // GlassBar: pos = startIndex + dx/seg; beyond the first/
                // last tab the whole drag is resisted by 1/3; finger
                // target clamped to [0, n-1].
                let mut d = dx;
                if (d > 0.0 && start_index == 3) || (d < 0.0 && start_index == 0) {
                    d *= 0.33;
                }
                let pos = start_index as f32 + d / 79.0;
                let finger = pos.clamp(0.0, 3.0);
                self.bar_drag = Some((sx, sy, finger, true, start_index));
                self.press = None;
            } else {
                self.bar_drag = Some((sx, sy, finger, false, start_index));
            }
            return;
        }
        if let Some((sx, sy, last, moved, last_t)) = self.touch {
            let dy = y - last;
            let is_moved = moved || (y - sy).abs() > 8.0;
            if is_moved {
                self.press = None;
                if self.searching {
                    let max = (self.search_content_h - self.draw_dh).max(0.0);
                    let mut next = self.search_scroll - dy;
                    if next < 0.0 {
                        next *= 0.45;
                    } else if next > max {
                        next = max + (next - max) * 0.45;
                    }
                    self.search_scroll = next;
                    self.touch = Some((sx, sy, y, is_moved, self.time));
                    return;
                }
                let i = self.tab as usize;
                let max = self.max_scroll(self.tab);
                let mut next = self.scroll[i] - dy;
                // overscroll resistance
                if next < 0.0 {
                    next = next * 0.45;
                } else if next > max {
                    next = max + (next - max) * 0.45;
                }
                let delta = next - self.scroll[i];
                self.scroll[i] = next;
                self.on_scroll_delta(delta);
                // Velocity sample: `time` only advances in update(),
                // so moves batched into one frame share a timestamp.
                // Dividing their dy by a clamped ~0 dt spiked the
                // fling velocity (a 10dp batched move read as
                // 10000dp/s); skip untimed samples and cap the rest.
                let dt = self.time - last_t;
                if dt >= 0.004 {
                    let vel = (-dy / dt).clamp(-8_000.0, 8_000.0);
                    self.scroll_vel = self.scroll_vel * 0.6 + vel * 0.4;
                }
            }
            let _ = sx;
            self.touch = Some((sx, sy, y, is_moved, self.time));
        }
    }

    pub fn touch_up(&mut self, x: f32, y: f32) {
        self.touch_glow.3 = 0.0;
        self.bar_press.target = 0.0;
        self.shift_x.target = 0.0;
        self.shift_y.target = 0.0;
        if self.toggle_press.target > 0.0 {
            self.toggle_press = Phys::period(0.4, 0.8, self.toggle_press.x);
            self.toggle_press.target = 0.0;
        }
        if let Some(p) = &mut self.press {
            p.4 = false;
            self.press_ms = 0.0;
        }
        if let Some((sx, _, _, dragging, start_index)) = self.bar_drag.take() {
            if dragging {
                // GlassBar release: >30% of a segment changes tab;
                // jump = max(1, round(steps)) in the drag direction.
                let steps = (x - sx) / 79.0;
                let jump: i32 = if steps > 0.3 {
                    (steps.round() as i32).max(1)
                } else if steps < -0.3 {
                    (steps.round() as i32).min(-1)
                } else {
                    0
                };
                let i = (start_index as i32 + jump).clamp(0, 3) as usize;
                let tab = TABS[i].0;
                if tab != self.tab {
                    self.select_tab(tab);
                } else {
                    // back to the same tab: pill springs home, no wave
                    self.pill.target = i as f32;
                }
            } else if (x - sx).abs() < 24.0 && self.bar_rect().contains(x, y) {
                // Only a tab segment can fire from a navbar touch:
                // sliding off the bar onto a page row must not
                // trigger that row (v6 could start the VPN this way).
                if let Some((_, hit)) = self.hits.iter().rev().find(|(r, _)| r.contains(x, y)) {
                    let hit = *hit;
                    if matches!(hit, Hit::Tab(_)) {
                        self.on_hit(hit);
                    }
                }
            }
            self.touch = None;
            return;
        }
        if let Some((_, _, _, moved, last_t)) = self.touch.take() {
            if moved {
                // A finger that paused before lifting has no fling
                // velocity left, whatever the last move sample said.
                if self.time - last_t > 0.08 {
                    self.scroll_vel = 0.0;
                }
                if self.scroll_vel.abs() > 60.0 && !self.searching {
                    self.flinging = true;
                }
            } else if let Some((_, hit)) = self.hits.iter().rev().find(|(r, _)| r.contains(x, y)) {
                let hit = *hit;
                // Fire only the control the finger went down on:
                // sliding sideways from Copy to Clear (or between
                // card rows) must not trigger the neighbour.
                if self.press.map(|p| p.0) == Some(hit) {
                    self.on_hit(hit);
                }
            }
        }
    }

    /// ACTION_CANCEL: original selects nothing; pill springs back to
    /// the current tab, press/shift release.
    pub fn touch_cancel(&mut self) {
        self.touch_glow.3 = 0.0;
        self.bar_press.target = 0.0;
        self.shift_x.target = 0.0;
        self.shift_y.target = 0.0;
        if let Some(p) = &mut self.press {
            p.4 = false;
            self.press_ms = 0.0;
        }
        if self.bar_drag.take().is_some() {
            self.pill.target = self.tab as usize as f32;
        }
        self.touch = None;
    }

    /// Desktop mouse-wheel scroll (design dp; positive = down).
    pub fn wheel_scroll(&mut self, dy: f32) {
        if self.tg_open {
            return;
        }
        self.flinging = false;
        self.scroll_vel = 0.0;
        if self.searching {
            let max = (self.search_content_h - self.draw_dh).max(0.0);
            self.search_scroll = (self.search_scroll + dy).clamp(0.0, max);
        } else {
            let max = self.max_scroll(self.tab);
            let i = self.tab as usize;
            self.scroll[i] = (self.scroll[i] + dy).clamp(0.0, max);
        }
    }

    pub fn key_char(&mut self, ch: char) {
        if self.tg_open {
            return;
        }
        if self.searching {
            if (ch.is_ascii_alphanumeric() || ch == ' ') && self.query.len() < 40 {
                if !(ch == ' ' && (self.query.is_empty() || self.query.ends_with(' '))) {
                    self.query.push(ch.to_ascii_lowercase());
                    self.search_scroll = 0.0;
                }
            }
        } else if self.editing_port {
            if ch.is_ascii_digit() && self.port_edit.len() < 5 {
                self.port_edit.push(ch);
            }
        } else if self.editing && (ch.is_ascii_alphanumeric() || ch == '.' || ch == '-') && self.sni_edit.len() < 253 {
            self.sni_edit.push(ch.to_ascii_lowercase());
        }
    }
    pub fn key_backspace(&mut self) {
        if self.tg_open {
            return;
        }
        if self.searching {
            if self.query.pop().is_some() {
                self.search_scroll = 0.0;
            }
        } else if self.editing_port {
            self.port_edit.pop();
        } else if self.editing {
            self.sni_edit.pop();
        }
    }
    pub fn key_enter(&mut self) {
        if self.editing_port {
            self.save_port();
        } else if self.editing && !self.searching {
            self.save_sni();
        }
    }

    /// Apply the hidden EditText's full current text (polled from
    /// the Java shim; the soft keyboard's committed/composing text
    /// never reaches NativeActivity as key events, which is why
    /// the SNI could not be changed at all before this bridge).
    /// Filtered/lowercased/limited exactly like the hardware
    /// `key_char` path, so both input routes agree. `done` is the
    /// IME editor action: SNI saves (invalid keeps editing with
    /// the keyboard up so it can be fixed), search just drops the
    /// keyboard and keeps the search page. Returns true when
    /// anything changed, so the platform loop wakes a frame and
    /// typing feedback lands the same frame it was polled.
    pub fn set_edit_text(&mut self, text: &str, done: bool) -> bool {
        if self.tg_open {
            return false;
        }
        let kind = match self.ime_kind {
            Some(k) => k,
            None if self.editing_port => TextInputKind::Port,
            None if self.editing && !self.searching => TextInputKind::Sni,
            None if self.searching => TextInputKind::Search,
            None => return false,
        };
        let mut changed = false;
        match kind {
            TextInputKind::Sni => {
                let filtered: String = text
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
                    .map(|c| c.to_ascii_lowercase())
                    .take(253)
                    .collect();
                if filtered != self.sni_edit {
                    self.sni_edit = filtered;
                    changed = true;
                }
                if done {
                    // save_sni hides the keyboard + persists on
                    // success; on invalid it toasts and the session
                    // (and keyboard) stay up for correction.
                    self.save_sni();
                    changed = true;
                }
            }
            TextInputKind::Port => {
                let filtered: String = text.chars().filter(|c| c.is_ascii_digit()).take(5).collect();
                if filtered != self.port_edit {
                    self.port_edit = filtered;
                    changed = true;
                }
                if done {
                    self.save_port();
                    changed = true;
                }
            }
            TextInputKind::Search => {
                // Same alphabet as key_char, with its no-leading /
                // no-double space rule applied to the whole string.
                // A single trailing space is kept (typing the next
                // word); the matcher splits on whitespace anyway.
                let mut filtered = String::new();
                for c in text.chars() {
                    if filtered.len() >= 40 {
                        break;
                    }
                    if c.is_ascii_alphanumeric() {
                        filtered.push(c.to_ascii_lowercase());
                    } else if c == ' ' && !filtered.is_empty() && !filtered.ends_with(' ') {
                        filtered.push(' ');
                    }
                }
                if filtered != self.query {
                    self.query = filtered;
                    self.search_scroll = 0.0;
                    changed = true;
                }
                if done {
                    self.hide_keyboard();
                    changed = true;
                }
            }
        }
        changed
    }

}

// ------------------------------------------------------------ drawing

const PAGE_X: f32 = 16.0;
const PAGE_W: f32 = 328.0;

fn wrap_lines(cv: &Canvas, text: &str, max_w: f32, size: f32, weight: Weight) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.split('\n') {
        if para.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut cur = String::new();
        for word in para.split(' ') {
            let cand = if cur.is_empty() { word.to_string() } else { format!("{} {}", cur, word) };
            if cv.text_width(&cand, size, weight, 0.0) <= max_w || cur.is_empty() {
                cur = cand;
            } else {
                lines.push(cur);
                cur = word.to_string();
            }
        }
        lines.push(cur);
    }
    lines
}

/// Draw already-wrapped lines (from the wrap cache).
#[allow(clippy::too_many_arguments)]
fn draw_lines(cv: &mut Canvas, lines: &[String], x: f32, y_top: f32, max_w: f32, size: f32, weight: Weight, c: Color, line_h: f32, max_lines: usize) -> f32 {
    let n = lines.len().min(max_lines);
    for (i, line) in lines.iter().take(n).enumerate() {
        if i == n - 1 && lines.len() > max_lines {
            let mut shown = line.clone();
            while cv.text_width(&shown, size, weight, 0.0) > max_w - size * 0.7 && shown.len() > 1 {
                shown.pop();
            }
            shown.push('…');
            cv.text(&shown, x, y_top + size * 0.93 + i as f32 * line_h, size, weight, c, 0.0);
        } else {
            cv.text(line, x, y_top + size * 0.93 + i as f32 * line_h, size, weight, c, 0.0);
        }
    }
    lines.len() as f32 * line_h
}

/// Single-line text fitted to max_w with a trailing ellipsis
/// (status pill errors, field tails). Borrows when it already fits.
fn ellipsize<'a>(cv: &Canvas, text: &'a str, max_w: f32, size: f32, weight: Weight, spacing: f32) -> Cow<'a, str> {
    if cv.text_width(text, size, weight, spacing) <= max_w {
        return Cow::Borrowed(text);
    }
    let mut out = text.to_string();
    while out.len() > 1 && cv.text_width(&format!("{out}…"), size, weight, spacing) > max_w {
        out.pop();
    }
    out.push('…');
    Cow::Owned(out)
}

/// Composite a cached background layer onto the canvas.
/// `src` is a same-size packed-RGBA buffer (key guarantees w/h).
fn blit_bg(cv: &mut Canvas, src: &[u32], blit: BgBlit) {
    let (w, h) = (cv.w, cv.h);
    if src.len() != w * h || cv.px.len() != w * h {
        return;
    }
    match blit {
        BgBlit::Full => {
            cv.px.copy_from_slice(src);
        }
        BgBlit::Shift { dx } => {
            // Search overlay page shifted right by dx dp; the layer
            // is opaque, so a row-wise offset copy is exact (dot
            // centres start at 11dp, nothing spills left of dx).
            let dx_px = (dx * cv.scale).round() as i32;
            if dx_px <= 0 {
                cv.px.copy_from_slice(src);
                return;
            }
            let dx_px = dx_px as usize;
            if dx_px >= w {
                return;
            }
            for y in 0..h {
                let row = y * w;
                cv.px[row + dx_px..row + w].copy_from_slice(&src[row..row + w - dx_px]);
            }
        }
        BgBlit::Disc { cx, cy, r } => {
            // TabReveal disc: copy each row's in-circle span, with a
            // 1px coverage blend on the span edges (the original
            // clip AA). The accent ring + rim cover the edge anyway.
            let s = cv.scale;
            let (cx_px, cy_px, r_px) = (cx * s, cy * s, r * s);
            let y0 = ((cy_px - r_px).floor() as i32).max(0);
            let y1 = ((cy_px + r_px).ceil() as i32).min(h as i32);
            for iy in y0..y1 {
                let dy = iy as f32 + 0.5 - cy_px;
                let rem = r_px * r_px - dy * dy;
                if rem <= 0.0 {
                    continue;
                }
                let half = rem.sqrt();
                let xa = cx_px - half;
                let xb = cx_px + half;
                let row = iy as usize * w;
                // Interior span: pixels fully inside [xa, xb].
                let ix0 = (xa.ceil() as i32).max(0);
                let ix1 = (xb.floor() as i32).min(w as i32);
                if ix1 > ix0 {
                    let (a, b) = (ix0 as usize, ix1 as usize);
                    cv.px[row + a..row + b].copy_from_slice(&src[row + a..row + b]);
                }
                // Edge pixels with partial coverage.
                for (ix, cov) in [
                    (ix0 - 1, ix0 as f32 - xa),
                    (ix1, xb - ix1 as f32),
                ] {
                    if ix < 0 || ix >= w as i32 {
                        continue;
                    }
                    let cov = cov.clamp(0.0, 1.0);
                    if cov <= 0.0 {
                        continue;
                    }
                    if cov >= 1.0 {
                        cv.px[row + ix as usize] = src[row + ix as usize];
                        continue;
                    }
                    let sp = src[row + ix as usize];
                    let dp = cv.px[row + ix as usize];
                    let blend = |sh: u32| -> u32 {
                        let sv = ((sp >> sh) & 0xff) as f32;
                        let dv = ((dp >> sh) & 0xff) as f32;
                        (dv + (sv - dv) * cov).round() as u32
                    };
                    cv.px[row + ix as usize] =
                        blend(0) | (blend(8) << 8) | (blend(16) << 16) | (0xff << 24);
                }
            }
        }
    }
}

impl App {
    /// Wrapped lines for `text`, from the cache when possible. The
    /// same subs/descriptions/log lines are measured and drawn every
    /// frame; wrapping (a text_width per word) now happens once.
    fn wrapped(&self, cv: &Canvas, text: &str, max_w: f32, size: f32, weight: Weight) -> Rc<Vec<String>> {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        max_w.to_bits().hash(&mut hasher);
        size.to_bits().hash(&mut hasher);
        (weight as u8).hash(&mut hasher);
        let key = hasher.finish();
        {
            let cache = self.wrap_cache.borrow();
            if let Some(e) = cache.get(&key) {
                if &*e.text == text
                    && e.max_w_bits == max_w.to_bits()
                    && e.size_bits == size.to_bits()
                    && e.weight == weight as u8
                {
                    return Rc::clone(&e.lines);
                }
            }
        }
        let lines = Rc::new(wrap_lines(cv, text, max_w, size, weight));
        let mut cache = self.wrap_cache.borrow_mut();
        if cache.len() >= 768 {
            cache.clear();
        }
        cache.insert(
            key,
            WrapEntry {
                text: Box::from(text),
                max_w_bits: max_w.to_bits(),
                size_bits: size.to_bits(),
                weight: weight as u8,
                lines: Rc::clone(&lines),
            },
        );
        lines
    }

    fn wrap_count(&self, cv: &Canvas, text: &str, max_w: f32, size: f32, weight: Weight) -> usize {
        self.wrapped(cv, text, max_w, size, weight).len()
    }

    /// draw_wrapped via the wrap cache.
    #[allow(clippy::too_many_arguments)]
    fn draw_wrapped(&self, cv: &mut Canvas, text: &str, x: f32, y_top: f32, max_w: f32, size: f32, weight: Weight, c: Color, line_h: f32, max_lines: usize) -> f32 {
        let lines = self.wrapped(cv, text, max_w, size, weight);
        draw_lines(cv, &lines, x, y_top, max_w, size, weight, c, line_h, max_lines)
    }

    /// True when a block at content `y` (height `h`) is fully outside
    /// the viewport (80dp margin for cascade dy / press scale).
    /// Culled blocks still advance their cascade counters via
    /// begin_block/begin_row, but skip rasterising and hit
    /// registration.
    fn culled(&self, y: f32, h: f32) -> bool {
        y + h < self.draw_scroll - 80.0 || y > self.draw_scroll + self.draw_dh + 80.0
    }

    /// Reveal transform for a block at content y (height h). Pushes a
    /// transform; caller must pop. `tile` = card-like (entrance scale).
    fn begin_block(&mut self, cv: &mut Canvas, y: f32, h: f32, tile: bool) {
        let _idx = self.draw_idx;
        self.draw_idx += 1;
        let (mut alpha, mut dy, mut sx, mut sy) = (1.0f32, 0.0f32, 1.0f32, 1.0f32);
        if !self.entrance_done && self.tab == Tab::Home && self.prev_tab.is_none() {
            // AppEntrance distance cascade from title origin.
            let (ox, oy) = (43.0f32, 106.0f32);
            let max_r = (317.0f32).hypot(self.draw_dh - oy) + 90.0;
            let d = (180.0 - ox).hypot(y - oy);
            let p = 1.0 - (1.0 - (d / max_r).min(1.0)).sqrt();
            let at = 220.0 + p * 1050.0;
            let elapsed = self.entrance_ms - at;
            if elapsed < 620.0 {
                let e = power4_out(clamp01(elapsed / 620.0));
                alpha = clamp01(elapsed / 240.0);
                dy = 26.0 * (1.0 - e);
                if tile {
                    let s = lerp(0.9, 1.0, e);
                    let r = rubber(elapsed - 150.0);
                    sx = s * (1.0 + 0.06 * r);
                    sy = s * (1.0 - 0.08 * r);
                }
            }
        } else if self.page_ms < 2200.0 {
            // Motion.cascade: d accumulates +55 per child, +min(rows,8)*30
            // after a CASCADE card, capped at base+700. reveal(): alpha
            // and dy both POWER4_OUT over 760ms.
            let delay = if let Some(fixed) = self.cascade_fixed {
                fixed
            } else {
                if self.card_rows > 0 {
                    self.cascade_d += (self.card_rows.min(8) as f32) * 30.0;
                    self.card_rows = 0;
                }
                let d = self.cascade_d;
                self.cascade_d += 55.0;
                if self.cascade_d - self.cascade_base > 700.0 {
                    self.cascade_d = self.cascade_base + 700.0;
                }
                d
            };
            if tile {
                self.card_delay = delay;
            }
            let t = clamp01((self.page_ms - delay) / 760.0);
            if t < 1.0 {
                let e = power4_out(t);
                alpha = e;
                dy = self.cascade_dy * (1.0 - e);
            }
        }
        cv.push_transform(0.0, dy, sx, sy, 180.0, y + h / 2.0, alpha);
    }

    /// Row reveal inside a cascade card (+70 + j*38, dy/2).
    fn begin_row(&mut self, cv: &mut Canvas, y: f32, h: f32) {
        // Rows of a CASCADE card: card delay + 70 + j*38, dy/2,
        // alpha+dy POWER4_OUT 760ms (Motion.cascade/reveal).
        let j = self.card_rows;
        self.card_rows += 1;
        self.draw_row += 1;
        let (mut alpha, mut dy) = (1.0f32, 0.0f32);
        if self.entrance_done && self.page_ms < 2200.0 {
            // Content column is one cascade child: rows share its
            // delay/dy (card row stagger only applies to direct
            // CASCADE children, which page cards are not).
            let (delay, dy_full) = if let Some(fixed) = self.cascade_fixed {
                (fixed, self.cascade_dy)
            } else {
                (self.card_delay + 70.0 + j as f32 * 38.0, self.cascade_dy / 2.0)
            };
            let t = clamp01((self.page_ms - delay) / 760.0);
            if t < 1.0 {
                let e = power4_out(t);
                alpha = e;
                dy = dy_full * (1.0 - e);
            }
        }
        cv.push_transform(0.0, dy, 1.0, 1.0, 180.0, y + h / 2.0, alpha);
    }

    /// Press sink transform if this hit is being pressed/released.
    fn begin_press(&mut self, cv: &mut Canvas, hit: Hit, rect: Rect) {
        let mut scale = 1.0f32;
        if let Some((h, _, _, _, down)) = self.press {
            if h == hit {
                scale = if down {
                    lerp(1.0, 0.96, ease_curve(clamp01(self.press_ms / 140.0)))
                } else {
                    lerp(0.96, 1.0, overshoot(clamp01(self.press_ms / 380.0)))
                };
            }
        }
        cv.push_transform(0.0, 0.0, scale, scale, rect.cx(), rect.cy(), 1.0);
    }

    fn ripple(&mut self, cv: &mut Canvas, hit: Hit, rect: Rect, p: &Palette) {
        if let Some((h, _, x, y, down)) = self.press {
            if h == hit && down {
                let t = clamp01(self.press_ms / 420.0);
                let r = (rect.w.max(rect.h)) * 0.75 * power3_out(t);
                cv.push_clip_rrect(rect, 18.0);
                cv.circle(x, y, r, p.pressed.alpha(0.8 * (1.0 - t * 0.5)));
                cv.pop_clip();
            }
        }
    }

    fn split_title(&mut self, cv: &mut Canvas, text: &str, x: f32, y_top: f32, size: f32, weight: Weight, color: Color, delay: f32, centered: bool) -> f32 {
        let line_h = size * 1.17 * 1.02;
        let spacing = -0.025f32;
        let total_w = cv.text_width(text, size, weight, spacing);
        let start_x = if centered { 180.0 - total_w / 2.0 } else { x };
        // entrance: whole title drops + rubber squash (Home cold start)
        let mut extra_dy = 0.0f32;
        let mut alpha_mul = 1.0f32;
        let (mut tsx, mut tsy) = (1.0f32, 1.0f32);
        if !self.entrance_done && self.tab == Tab::Home && !centered {
            let f = clamp01(self.entrance_ms / 300.0);
            alpha_mul = (3.0 * f).min(1.0);
            extra_dy = -(line_h * 1.8 + 40.0) * (1.0 - f * f);
            let r = rubber(self.entrance_ms - 300.0);
            tsx = 1.0 + 0.16 * r;
            tsy = 1.0 - 0.30 * r;
        }
        cv.push_transform(0.0, extra_dy, tsx, tsy, start_x + total_w * 0.3, y_top + line_h * 0.85, alpha_mul);
        cv.push_clip_rect(Rect::new(0.0, y_top - 0.2 * line_h, 360.0, line_h * 1.2));
        let mut pen = start_x;
        for (i, ch) in text.chars().enumerate() {
            let mut buf = [0u8; 4];
            let s = ch.encode_utf8(&mut buf);
            let w = cv.text_width(s, size, weight, spacing);
            let elapsed = if self.entrance_done { self.page_ms - delay } else { 9999.0 };
            let p = clamp01((elapsed - i as f32 * 26.0) / 820.0);
            let e = expo_out(p);
            let dy = (1.0 - e) * line_h;
            let a = (p * 2.5).min(1.0);
            let rot = 14.0 * (1.0 - e);
            let baseline = y_top + size * 0.93 + dy;
            if rot.abs() < 0.05 {
                cv.text(s, pen, baseline, size, weight, color.alpha(a), spacing);
            } else {
                cv.text_rotated(s, pen, baseline, size, weight, color.alpha(a), spacing, pen + w / 2.0, baseline, rot);
            }
            pen += w;
        }
        cv.pop_clip();
        cv.pop_transform();
        line_h
    }

    fn label(&mut self, cv: &mut Canvas, p: &Palette, text: &str, y: f32) -> f32 {
        self.label_icon(cv, p, text, y, None)
    }

    fn label_icon(&mut self, cv: &mut Canvas, p: &Palette, text: &str, y: f32, icon: Option<Icon>) -> f32 {
        // pad 8/22/8/8, accent dash 14x2 + label 11.5 medium ls 0.14 caps
        self.begin_block(cv, y, 45.5, false);
        if self.culled(y, 45.5) {
            cv.pop_transform();
            return y + 45.5;
        }
        let dash_t = if self.entrance_done {
            expo_out(clamp01((self.page_ms - self.cascade_base - 320.0) / 900.0))
        } else {
            expo_out(clamp01((self.entrance_ms - 640.0) / 900.0))
        };
        let ty = y + 22.0;
        cv.rrect(Rect::new(PAGE_X + 8.0, ty + 5.5, 14.0 * dash_t.max(0.001), 2.0), 1.0, p.accent);
        let mut tx = PAGE_X + 8.0 + 22.0;
        if let Some(icon) = icon {
            draw_icon(cv, icon, tx + 8.0, ty + 6.0, 16.0, p.accent, None);
            tx += 22.0;
        }
        // Uppercase into a stack buffer (labels are short ASCII);
        // no per-frame String allocation.
        let mut buf = [0u8; 40];
        let upper: Cow<str> = if text.is_ascii() && text.len() <= buf.len() {
            for (i, b) in text.bytes().enumerate() {
                buf[i] = b.to_ascii_uppercase();
            }
            Cow::Borrowed(std::str::from_utf8(&buf[..text.len()]).unwrap_or(text))
        } else {
            Cow::Owned(text.to_uppercase())
        };
        cv.text(
            &upper,
            tx,
            ty + 11.5 * 0.93,
            11.5,
            Weight::Medium,
            p.text2,
            0.14,
        );
        cv.pop_transform();
        y + 45.5
    }

    fn card_bg(&mut self, cv: &mut Canvas, p: &Palette, rect: Rect) {
        if self.culled(rect.y, rect.h) {
            return;
        }
        cv.rrect(rect, 18.0, p.card);
        cv.rrect_stroke(rect, 18.0, 0.8, p.hairline);
    }

    fn row_h(&self, cv: &Canvas, sub: &str, sub_w: f32) -> f32 {
        if sub.is_empty() {
            return 52.0;
        }
        // Cached wrap: row heights are recomputed every frame for
        // card sizing, then again inside row().
        let lines = self.wrap_count(cv, sub, sub_w, 12.5, Weight::Regular) as f32;
        (20.0 + 20.5 + 1.0 + lines * 17.5).max(52.0)
    }

    /// One row inside a card. Returns height used.
    fn row(
        &mut self,
        cv: &mut Canvas,
        p: &Palette,
        y: f32,
        icon: Icon,
        title: &str,
        sub: &str,
        chevron: bool,
        hit: Option<Hit>,
        last: bool,
    ) -> f32 {
        let sub_w = PAGE_W - 28.0 - 45.0 - if chevron { 28.0 } else { 0.0 };
        let h = self.row_h(cv, sub, sub_w);
        let rect = Rect::new(PAGE_X, y, PAGE_W, h);
        self.begin_row(cv, y, h);
        if self.culled(y, h) {
            // Off-screen: cascade counters advanced in begin_row;
            // no rasterising, no hit rect, no press transform.
            cv.pop_transform();
            return h;
        }
        if let Some(hit) = hit {
            self.begin_press(cv, hit, rect);
            self.push_hit(rect, hit);
        }
        // icon chip 32 r9, glyph 18
        let chip = Rect::new(PAGE_X + 14.0, y + (h - 32.0) / 2.0, 32.0, 32.0);
        cv.rrect(chip, 9.0, p.chip);
        cv.rrect_stroke(chip, 9.0, 0.7, p.hairline);
        draw_icon(cv, icon, chip.cx(), chip.cy(), 18.0, p.icon, None);
        let tx = PAGE_X + 14.0 + 45.0;
        let content_h = 20.5 + if sub.is_empty() { 0.0 } else { 1.0 + self.wrap_count(cv, sub, sub_w, 12.5, Weight::Regular) as f32 * 17.5 };
        let ty = y + (h - content_h) / 2.0;
        cv.text(title, tx, ty + 15.5 * 0.93, 15.5, Weight::Medium, p.fg, 0.0);
        if !sub.is_empty() {
            self.draw_wrapped(cv, sub, tx, ty + 20.5 + 1.0, sub_w, 12.5, Weight::Regular, p.text2, 17.5, 99);
        }
        if chevron {
            draw_icon(cv, Icon::Chevron, PAGE_X + PAGE_W - 14.0 - 10.0, y + h / 2.0, 20.0, p.text3, None);
        }
        if !last {
            cv.line(PAGE_X + 14.0 + 45.0, y + h - 0.4, PAGE_X + PAGE_W - 14.0, y + h - 0.4, 0.8, p.hairline);
        }
        if let Some(hit) = hit {
            self.ripple(cv, hit, rect, p);
            cv.pop_transform();
        }
        cv.pop_transform();
        h
    }

    fn button(&mut self, cv: &mut Canvas, p: &Palette, rect: Rect, text: &str, primary: bool, hit: Hit, icon: Option<Icon>) {
        if self.culled(rect.y, rect.h) {
            return;
        }
        self.begin_press(cv, hit, rect);
        self.push_hit(rect, hit);
        let fg = if primary { p.accent_fg } else { p.fg };
        if primary {
            cv.rrect(rect, rect.h / 2.0, p.accent);
        } else {
            cv.rrect(rect, rect.h / 2.0, p.card);
            cv.rrect_stroke(rect, rect.h / 2.0, 0.8, p.btn_stroke);
        }
        // capability glyph + label as one centred group
        let tw = cv.text_width(text, 15.0, Weight::SemiBold, 0.0);
        let group = tw + if icon.is_some() { 26.0 } else { 0.0 };
        let gx = rect.cx() - group / 2.0;
        if let Some(icon) = icon {
            draw_icon(cv, icon, gx + 9.0, rect.cy(), 18.0, fg, None);
        }
        cv.text(text, gx + if icon.is_some() { 26.0 } else { 0.0 }, rect.cy() + 15.0 * 0.36, 15.0, Weight::SemiBold, fg, 0.0);
        self.ripple(cv, hit, rect, p);
        cv.pop_transform();
    }

    fn warning(&mut self, cv: &mut Canvas, p: &Palette, text: &str, y: f32) -> f32 {
        let tw = PAGE_W - 14.0 - 16.0 - 32.0;
        let lines = self.wrap_count(cv, text, tw, 13.0, Weight::Regular) as f32;
        let h = 12.0 + lines * 18.3 + 12.0;
        let rect = Rect::new(PAGE_X, y + 14.0, PAGE_W, h);
        self.begin_block(cv, rect.y, h, true);
        if self.culled(rect.y, h) {
            cv.pop_transform();
            return y + 14.0 + h;
        }
        cv.rrect(rect, 18.0, p.card);
        cv.rrect_stroke(rect, 18.0, 0.8, p.accent.alpha(0.3));
        draw_icon(cv, Icon::Warning, PAGE_X + 14.0 + 10.0, rect.y + 13.0 + 10.0, 20.0, p.accent, None);
        self.draw_wrapped(cv, text, PAGE_X + 14.0 + 32.0, rect.y + 12.0, tw, 13.0, Weight::Regular, p.text2, 18.3, 99);
        cv.pop_transform();
        y + 14.0 + h
    }

    fn page_head(&mut self, cv: &mut Canvas, p: &Palette, title: &str, subtitle: Option<&str>) -> f32 {
        // pinned 52 + title pad-top 8; title x = 16+6
        let scroll = self.draw_scroll;
        let f = (scroll / 130.0).min(1.0);
        let title_y = 68.0;
        // cascade children order: pinned bar (base), SplitTitle
        // (base+55, play(delay)), subtitle, content...
        self.cascade_d += 55.0;
        let delay = self.cascade_d;
        self.cascade_d += 55.0;
        if self.cascade_d - self.cascade_base > 700.0 {
            self.cascade_d = self.cascade_base + 700.0;
        }
        // Fully scrolled away (alpha 0): skip rasterising the title
        // glyphs; height formula matches split_title's line_h.
        let lh = if f >= 1.0 {
            40.0 * 1.17 * 1.02
        } else {
            cv.push_transform(0.0, scroll * 0.45, 1.0 - 0.12 * f, 1.0 - 0.12 * f, PAGE_X, title_y, 1.0 - f);
            let lh = self.split_title(cv, title, PAGE_X + 6.0, title_y, 40.0, Weight::Bold, p.fg, delay, false);
            cv.pop_transform();
            lh
        };
        let mut y = title_y + lh;
        // subtitle child delay = cascade_d; content child next (+55)
        let content_delay = self.cascade_d + if subtitle.is_some() { 55.0 } else { 0.0 };
        if let Some(sub) = subtitle {
            self.begin_block(cv, y, 48.0, false);
            if self.culled(y, 48.0) {
                // Height from the cached wrap; no rasterising.
                let h = self.wrap_count(cv, sub, 312.0, 14.0, Weight::Regular) as f32 * 21.0;
                cv.pop_transform();
                y += 8.0 + h;
            } else {
                // scrub: subtitle fades/shrinks leaving under top bar
                let screen_y = y - scroll;
                let out = clamp01((8.0 + 120.0 - (screen_y + 48.0)) / 120.0);
                if out > 0.0 {
                    cv.push_transform(0.0, 0.0, 1.0 - 0.06 * out, 1.0 - 0.06 * out, 180.0, y + 48.0, 1.0 - 0.85 * out);
                }
                let h = self.draw_wrapped(cv, sub, PAGE_X + 8.0, y + 8.0, 312.0, 14.0, Weight::Regular, p.text2, 21.0, 99);
                if out > 0.0 {
                    cv.pop_transform();
                }
                cv.pop_transform();
                y += 8.0 + h;
            }
        }
        self.cascade_fixed = Some(content_delay);
        y
    }

    fn status_text(&self, p: &Palette) -> (Cow<'static, str>, Color) {
        if !self.error.is_empty() && self.conn == Conn::Idle {
            (Cow::Owned(self.error.clone()), p.accent)
        } else {
            match self.conn {
                Conn::Running => (Cow::Borrowed("Connected: all apps go through zed"), p.ok),
                Conn::Starting => (Cow::Borrowed("Connecting..."), p.amber),
                Conn::Idle => (Cow::Borrowed("Disconnected"), p.text3),
            }
        }
    }
    fn ca_text(&self) -> &'static str {
        if self.ca_installed {
            "Certificate: installed"
        } else {
            "Certificate: NOT installed (HTTPS will not work in browsers)"
        }
    }

    fn draw_home(&mut self, cv: &mut Canvas, p: &Palette) -> f32 {
        let mut y = self.page_head(
            cv,
            p,
            "ZED",
            Some("Local proxy with DoH resolution and an SNI shield. Tap Start to connect."),
        );
        // status pill: wrap pad 8/14/8/2, pill pad 8/5/12/5, PulseDot 18
        let (status, dot_color) = self.status_text(p);
        self.begin_block(cv, y + 14.0, 28.0, false);
        if !self.culled(y + 14.0, 28.0) {
        let tw = cv.text_width(&status, 12.0, Weight::Medium, 0.02);
        let pill_w = (8.0 + 18.0 + 6.0 + tw + 12.0).min(PAGE_W - 16.0);
        let pill = Rect::new(PAGE_X + 8.0, y + 14.0, pill_w, 28.0);
        cv.rrect(pill, 14.0, p.card);
        cv.rrect_stroke(pill, 14.0, 0.8, p.hairline);
        // PulseDot: 1600ms decelerate, core r4, halo r*(1+1.4t) alpha .51(1-t)
        let phase = (self.time % 1.6) / 1.6;
        let t = 1.0 - (1.0 - phase) * (1.0 - phase);
        let dcx = pill.x + 8.0 + 9.0;
        let dcy = pill.cy();
        cv.circle(dcx, dcy, 4.0 * (1.0 + 1.4 * t), dot_color.alpha(0.51 * (1.0 - t)));
        cv.circle(dcx, dcy, 4.0, dot_color);
        // Long platform errors must not spill out of the pill.
        let status_shown = ellipsize(cv, &status, pill_w - 8.0 - 18.0 - 6.0 - 12.0, 12.0, Weight::Medium, 0.02);
        cv.text(&status_shown, pill.x + 8.0 + 18.0 + 6.0, dcy + 12.0 * 0.36, 12.0, Weight::Medium, p.fg, 0.02);
        }
        cv.pop_transform();
        y += 14.0 + 28.0 + 2.0;

        y = self.label(cv, p, "Connection", y);
        let rows: [(Icon, &str, Cow<str>); 5] = [
            (Icon::ShieldCheck, "Status", status),
            (Icon::SniShield, "SNI shield host", Cow::Owned(self.settings.sni.clone())),
            (Icon::Certificate, "Certificate", Cow::Borrowed(self.ca_text())),
            (Icon::Uptime, "Uptime", Cow::Owned(format_uptime(self.uptime as u64))),
            (Icon::Route, "Mode", Cow::Borrowed("Local proxy · DoH · SNI shield")),
        ];
        let card_h: f32 = 4.0 + rows.iter().map(|r| self.row_h(cv, &r.2, PAGE_W - 73.0)).sum::<f32>();
        self.begin_block(cv, y, card_h, true);
        self.card_bg(cv, p, Rect::new(PAGE_X, y, PAGE_W, card_h));
        self.draw_row = 0;
        let mut ry = y + 2.0;
        for (i, (icon, title, sub)) in rows.iter().enumerate() {
            // v12: only the SNI row is tappable (to Settings edit);
            // chevron stays off so the Home look is unchanged.
            let hit = if i == 1 { Some(Hit::HomeSni) } else { None };
            ry += self.row(cv, p, ry, *icon, title, sub, false, hit, i == 4);
        }
        cv.pop_transform();
        y += card_h;

        // primary button, pad-top 12
        self.begin_block(cv, y + 12.0, 45.0, false);
        let (label, btn_icon) = match self.conn {
            Conn::Running if self.pending_stop => ("Stopping…", None),
            Conn::Running => ("Stop", Some(Icon::Stop)),
            Conn::Starting => ("Connecting…", None),
            Conn::Idle => ("Start", Some(Icon::Play)),
        };
        self.button(cv, p, Rect::new(PAGE_X, y + 12.0, PAGE_W, 45.0), label, true, Hit::Connect, btn_icon);
        cv.pop_transform();
        y += 12.0 + 45.0;

        y = self.label(cv, p, "Actions", y);
        let actions: [(Icon, &str, &str, Hit); 3] = [
            (Icon::Terminal, "Log", "Live output from the ZED core", Hit::GoLog),
            (Icon::Gear, "Settings", "Fallback SNI and the certificate", Hit::GoSettings),
            (Icon::InstallCert, "Install certificate", "Needed so browsers trust ZED for HTTPS", Hit::InstallCa),
        ];
        let ah: f32 = 4.0 + actions.iter().map(|a| self.row_h(cv, a.2, PAGE_W - 101.0)).sum::<f32>();
        self.begin_block(cv, y, ah, true);
        self.card_bg(cv, p, Rect::new(PAGE_X, y, PAGE_W, ah));
        self.draw_row = 0;
        let mut ry = y + 2.0;
        for (i, (icon, title, sub, hit)) in actions.iter().enumerate() {
            ry += self.row(cv, p, ry, *icon, title, sub, true, Some(*hit), i == 2);
        }
        cv.pop_transform();
        y += ah;

        y = self.label_icon(cv, p, "Activity", y, Some(Icon::Pulse));
        // Recent lines straight from the log buffer (no join into a
        // fresh String every frame); wraps come from the cache.
        let act_count = self.log.recent(6).len();
        let act_lines: usize = if act_count == 0 {
            self.wrap_count(cv, "No activity yet.", PAGE_W - 28.0, 11.0, Weight::Mono)
        } else {
            self.log
                .recent(6)
                .iter()
                .map(|l| self.wrap_count(cv, l, PAGE_W - 28.0, 11.0, Weight::Mono))
                .sum()
        };
        let act_h = 12.0 + act_lines as f32 * 16.1 + 14.0;
        self.begin_block(cv, y, act_h, true);
        self.card_bg(cv, p, Rect::new(PAGE_X, y, PAGE_W, act_h));
        if !self.culled(y, act_h) {
            let mut ly = y + 12.0;
            if act_count == 0 {
                self.draw_wrapped(cv, "No activity yet.", PAGE_X + 14.0, ly, PAGE_W - 28.0, 11.0, Weight::Mono, p.text2, 16.1, 99);
            } else {
                for i in 0..act_count {
                    let lines = {
                        let line = &self.log.recent(6)[i];
                        self.wrapped(cv, line, PAGE_W - 28.0, 11.0, Weight::Mono)
                    };
                    ly += draw_lines(cv, &lines, PAGE_X + 14.0, ly, PAGE_W - 28.0, 11.0, Weight::Mono, p.text2, 16.1, 99);
                }
            }
        }
        cv.pop_transform();
        y += act_h;

        y = self.warning(
            cv,
            p,
            "ZED runs on this phone: no server, no account, and your public IP does not change. When a site name is blocked, ZED hides it behind the SNI shield host.",
            y,
        );
        y
    }

    fn draw_log(&mut self, cv: &mut Canvas, p: &Palette) -> f32 {
        let mut y = self.page_head(cv, p, "Log", Some("Live output from the ZED core, exactly as it writes it."));
        y = self.label(cv, p, "Core log", y);
        // Lines straight from the buffer (no as_text() join of up to
        // 400 lines per frame); per-line wraps are cached, so the
        // height pass and the draw pass share one wrap per line.
        let log_count = self.log.all().len();
        let n_lines: usize = if log_count == 0 {
            self.wrap_count(cv, "No log yet. Press Start and ZED will write here.", PAGE_W - 28.0, 11.0, Weight::Mono)
        } else {
            self.log
                .all()
                .iter()
                .map(|l| self.wrap_count(cv, l, PAGE_W - 28.0, 11.0, Weight::Mono))
                .sum()
        };
        let card_h = 12.0 + n_lines as f32 * 16.1 + 14.0;
        self.begin_block(cv, y, card_h, true);
        self.card_bg(cv, p, Rect::new(PAGE_X, y, PAGE_W, card_h));
        let mut ly = y + 12.0;
        if log_count == 0 {
            if !self.culled(ly, 16.1) {
                self.draw_wrapped(cv, "No log yet. Press Start and ZED will write here.", PAGE_X + 14.0, ly, PAGE_W - 28.0, 11.0, Weight::Mono, p.text2, 16.1, 99);
            }
        } else {
            for i in 0..log_count {
                let lines = {
                    let line = &self.log.all()[i];
                    self.wrapped(cv, line, PAGE_W - 28.0, 11.0, Weight::Mono)
                };
                // Cull off-screen lines: a full 400-line log must not
                // rasterise every glyph on every frame.
                let lh = lines.len() as f32 * 16.1;
                let screen_y = ly - self.draw_scroll;
                if screen_y + lh > -40.0 && screen_y < self.draw_dh + 40.0 {
                    draw_lines(cv, &lines, PAGE_X + 14.0, ly, PAGE_W - 28.0, 11.0, Weight::Mono, p.text2, 16.1, 99);
                }
                ly += lh;
                if ly - self.draw_scroll > self.draw_dh + 80.0 {
                    // Everything below is off-screen; heights are
                    // already accounted in card_h.
                    break;
                }
            }
        }
        cv.pop_transform();
        y += card_h;
        self.begin_block(cv, y + 12.0, 45.0, false);
        let bw = (PAGE_W - 10.0) / 2.0;
        self.button(cv, p, Rect::new(PAGE_X, y + 12.0, bw, 45.0), "Copy", false, Hit::CopyLog, Some(Icon::Copy));
        self.button(cv, p, Rect::new(PAGE_X + bw + 10.0, y + 12.0, bw, 45.0), "Clear", false, Hit::ClearLog, Some(Icon::Trash));
        cv.pop_transform();
        y + 12.0 + 45.0
    }

    /// Expandable description height at current anim value.
    fn desc_h(&self, cv: &Canvas, text: &str, w: f32, anim: f32) -> f32 {
        let lines = self.wrap_count(cv, text, w, 12.5, Weight::Regular) as f32;
        let closed = lines.min(2.0) * 18.6;
        let open = lines * 18.6;
        lerp(closed, open, anim)
    }

    fn theme_row(&mut self, cv: &mut Canvas, p: &Palette, y: f32, last: bool) -> f32 {
        let h = self.row_h(cv, if self.settings.dark { "Dark" } else { "Light" }, PAGE_W - 73.0 - 62.0);
        let rect = Rect::new(PAGE_X, y, PAGE_W, h);
        self.begin_row(cv, y, h);
        if self.culled(y, h) {
            cv.pop_transform();
            return h;
        }
        self.begin_press(cv, Hit::ToggleTheme, rect);
        self.push_hit(rect, Hit::ToggleTheme);
        let chip = Rect::new(PAGE_X + 14.0, y + (h - 32.0) / 2.0, 32.0, 32.0);
        cv.rrect(chip, 9.0, p.chip);
        cv.rrect_stroke(chip, 9.0, 0.7, p.hairline);
        draw_icon(cv, Icon::Appearance, chip.cx(), chip.cy(), 18.0, p.icon, None);
        let tx = PAGE_X + 59.0;
        let ty = y + (h - 37.0) / 2.0;
        cv.text("Dark theme", tx, ty + 15.5 * 0.93, 15.5, Weight::Medium, p.fg, 0.0);
        cv.text(if self.settings.dark { "Dark" } else { "Light" }, tx, ty + 20.5 + 12.5 * 0.93, 12.5, Weight::Regular, p.text2, 0.0);
        // Controls.Toggle 62x40, track 50x30, knob d25, glass on press
        let tw = 62.0;
        let tx0 = PAGE_X + PAGE_W - 14.0 - tw;
        let cy = y + h / 2.0;
        let track = Rect::new(tx0 + 6.0, cy - 15.0, 50.0, 30.0);
        let pos = self.toggle_pos.x;
        let t = clamp01(pos);
        let track_color = p.track.lerp(p.accent, t);
        cv.rrect(track, 15.0, track_color);
        let press = self.toggle_press.x.max(0.0);
        let mid = t;
        let stretch = 4.0 * mid * (1.0 - mid);
        let kw = 25.0 * (1.0 + 0.55 * press + 0.5 * stretch);
        let kh = 25.0 * (1.0 + 0.3 * press - 0.1 * stretch);
        let kx = lerp(track.x + 15.0, track.x + track.w - 15.0, pos);
        let knob = Rect::new(kx - kw / 2.0, cy - kh / 2.0, kw, kh);
        if press > 0.01 {
            cv.glass_rrect(knob, kh / 2.0);
            cv.rrect_stroke(knob, kh / 2.0, 0.8, Color::rgba(255, 255, 255, 90));
        }
        let solid = (1.0 - press * 1.4).max(0.0);
        if solid > 0.0 {
            cv.rrect(knob, kh / 2.0, Color::rgb(255, 255, 255).alpha(solid));
            cv.rrect_stroke(knob, kh / 2.0, 0.6, Color::rgba(0, 0, 0, 40).alpha(solid));
        }
        if !last {
            cv.line(PAGE_X + 59.0, y + h - 0.4, PAGE_X + PAGE_W - 14.0, y + h - 0.4, 0.8, p.hairline);
        }
        self.ripple(cv, Hit::ToggleTheme, rect, p);
        cv.pop_transform();
        cv.pop_transform();
        h
    }

    fn sysproxy_row(&mut self, cv: &mut Canvas, p: &Palette, y: f32) -> f32 {
        let h = 56.0;
        let rect = Rect::new(PAGE_X, y, PAGE_W, h);
        self.begin_row(cv, y, h);
        if self.culled(y, h) {
            cv.pop_transform();
            return h;
        }
        self.begin_press(cv, Hit::ToggleSysproxy, rect);
        self.push_hit(rect, Hit::ToggleSysproxy);
        let chip = Rect::new(PAGE_X + 14.0, y + (h - 32.0) / 2.0, 32.0, 32.0);
        cv.rrect(chip, 9.0, p.chip);
        cv.rrect_stroke(chip, 9.0, 0.7, p.hairline);
        draw_icon(cv, Icon::Apps, chip.cx(), chip.cy(), 18.0, p.icon, None);
        let tx = PAGE_X + 59.0;
        let ty = y + (h - 37.0) / 2.0;
        cv.text("System proxy", tx, ty + 15.5 * 0.93, 15.5, Weight::Medium, p.fg, 0.0);
        cv.text(if self.sysproxy { "On while ZED is running" } else { "Set app proxy by hand" }, tx, ty + 20.5 + 12.5 * 0.93, 12.5, Weight::Regular, p.text2, 0.0);
        let tw = 62.0;
        let tx0 = PAGE_X + PAGE_W - 14.0 - tw;
        let cy = y + h / 2.0;
        let track = Rect::new(tx0 + 6.0, cy - 15.0, 50.0, 30.0);
        let pos = self.sysproxy_pos.x;
        let t = clamp01(pos);
        cv.rrect(track, 15.0, p.track.lerp(p.accent, t));
        let kx = lerp(track.x + 15.0, track.x + track.w - 15.0, pos);
        let knob = Rect::new(kx - 12.5, cy - 12.5, 25.0, 25.0);
        cv.rrect(knob, 12.5, Color::rgb(255, 255, 255));
        cv.rrect_stroke(knob, 12.5, 0.6, Color::rgba(0, 0, 0, 40));
        cv.line(PAGE_X + 59.0, y + h - 0.4, PAGE_X + PAGE_W - 14.0, y + h - 0.4, 0.8, p.hairline);
        self.ripple(cv, Hit::ToggleSysproxy, rect, p);
        cv.pop_transform();
        cv.pop_transform();
        h
    }

    /// One accent option row (v6 picker, Settings -> Appearance).
    /// Swatch + check use the option's exact colour; the selected row
    /// gets an accent-soft inset (same material as the version chip).
    fn accent_row(&mut self, cv: &mut Canvas, p: &Palette, y: f32, accent: Accent, last: bool) -> f32 {
        let h = 56.0;
        let rect = Rect::new(PAGE_X, y, PAGE_W, h);
        let hit = Hit::Accent(accent);
        let selected = self.settings.accent == accent;
        let (name, sub, swatch, on_swatch) = match accent {
            Accent::Coral => ("Coral", "#FF5F45 \u{b7} original accent", ACCENT_CORAL, Color::rgb(0, 0, 0)),
            Accent::IconBlue => ("Icon Blue", "#0B50CE \u{b7} model 33 icon", ACCENT_ICON_BLUE, Color::rgb(255, 255, 255)),
        };
        self.begin_row(cv, y, h);
        if self.culled(y, h) {
            cv.pop_transform();
            return h;
        }
        self.begin_press(cv, hit, rect);
        self.push_hit(rect, hit);
        if selected {
            let inset = Rect::new(PAGE_X + 8.0, y + 4.0, PAGE_W - 16.0, h - 8.0);
            cv.rrect(inset, 14.0, p.accent_soft);
            cv.rrect_stroke(inset, 14.0, 0.8, p.accent.alpha(0.35));
        }
        // swatch: 32dp circle in the icon-chip slot
        let scx = PAGE_X + 14.0 + 16.0;
        let scy = y + h / 2.0;
        cv.circle(scx, scy, 16.0, swatch);
        cv.ring(scx, scy, 16.0, 0.8, p.hairline);
        let tx = PAGE_X + 59.0;
        let ty = y + (h - 37.0) / 2.0;
        cv.text(name, tx, ty + 15.5 * 0.93, 15.5, Weight::Medium, p.fg, 0.0);
        cv.text(sub, tx, ty + 20.5 + 12.5 * 0.93, 12.5, Weight::Regular, p.text2, 0.0);
        // selected check: filled accent circle; unselected: hollow ring
        let ccx = PAGE_X + PAGE_W - 14.0 - 12.0;
        if selected {
            cv.circle(ccx, scy, 12.0, swatch);
            cv.line(ccx - 5.5, scy + 0.5, ccx - 1.8, scy + 4.2, 2.2, on_swatch);
            cv.line(ccx - 1.8, scy + 4.2, ccx + 5.8, scy - 4.2, 2.2, on_swatch);
        } else {
            cv.ring(ccx, scy, 11.5, 1.2, p.text3.alpha(0.6));
        }
        if !last {
            cv.line(PAGE_X + 59.0, y + h - 0.4, PAGE_X + PAGE_W - 14.0, y + h - 0.4, 0.8, p.hairline);
        }
        self.ripple(cv, hit, rect, p);
        cv.pop_transform();
        cv.pop_transform();
        h
    }

    fn sni_row(&mut self, cv: &mut Canvas, p: &Palette, y: f32, last: bool) -> f32 {
        let desc = "Fallback SNI (used when the real site name is blocked). Used only when the real site name is blocked; the site itself still answers. Changing it takes effect on the next Start.";
        let desc_w = PAGE_W - 73.0;
        let dh = self.desc_h(cv, desc, desc_w, self.sni_anim);
        let head_h = (20.0 + 20.5 + 2.0 + dh).max(52.0);
        let body_h = 2.0 + 38.0 + 12.0 + 45.0 + 14.0;
        let total = head_h + body_h;
        self.begin_row(cv, y, total);
        if self.culled(y, total) {
            // Still record the field rect (screen space, possibly
            // off-screen): the v12 Home->SNI jump waits for this
            // rect to scroll the field into view.
            self.sni_field_rect = Some(Rect::new(
                PAGE_X + 14.0,
                y + head_h + 2.0 - self.draw_scroll,
                PAGE_W - 28.0,
                38.0,
            ));
            cv.pop_transform();
            return total;
        }
        let head = Rect::new(PAGE_X, y, PAGE_W, head_h);
        self.begin_press(cv, Hit::ExpandSni, head);
        self.push_hit(head, Hit::ExpandSni);
        let chip = Rect::new(PAGE_X + 14.0, y + 10.0, 32.0, 32.0);
        cv.rrect(chip, 9.0, p.chip);
        cv.rrect_stroke(chip, 9.0, 0.7, p.hairline);
        draw_icon(cv, Icon::SniShield, chip.cx(), chip.cy(), 18.0, p.icon, None);
        cv.text("Fallback SNI", PAGE_X + 59.0, y + 10.0 + 15.5 * 0.93, 15.5, Weight::Medium, p.fg, 0.0);
        let alpha = if self.sni_anim_ms < 320.0 { lerp(0.6, 1.0, self.sni_anim) } else { 1.0 };
        let max_lines = if self.sni_anim > 0.98 { 99 } else if self.sni_anim < 0.02 { 2 } else { 99 };
        cv.push_clip_rect(Rect::new(PAGE_X + 59.0, y + 31.5, desc_w, dh + 4.0));
        self.draw_wrapped(cv, desc, PAGE_X + 59.0, y + 31.5, desc_w, 12.5, Weight::Regular, p.text2.alpha(alpha), 18.6, max_lines);
        cv.pop_clip();
        cv.pop_transform();
        // body: field + Save SNI
        let by = y + head_h + 2.0;
        let field = Rect::new(PAGE_X + 14.0, by, PAGE_W - 28.0, 38.0);
        self.push_hit(field, Hit::SniField);
        // Screen-space copy for ensure_sni_field_visible (push_hit
        // stores the same conversion for touch).
        self.sni_field_rect = Some(Rect::new(field.x, field.y - self.draw_scroll, field.w, field.h));
        cv.rrect(field, 12.0, p.bg);
        cv.rrect_stroke(field, 12.0, 0.8, p.hairline);
        let shown = if self.sni_edit.is_empty() { "google.com" } else { &self.sni_edit };
        let col = if self.sni_edit.is_empty() { p.text3 } else { p.fg };
        // Long hosts scroll inside the field (tail visible, caret at
        // the end); v6 drew them straight over the card edge. The
        // caret sits at the real edit position, not after the
        // placeholder when the field is empty.
        let inner_w = field.w - 24.0;
        let tw = cv.text_width(shown, 14.0, Weight::Regular, 0.0);
        let shift = (tw - inner_w).max(0.0);
        cv.push_clip_rrect(field, 12.0);
        cv.text(shown, field.x + 12.0 - shift, field.cy() + 14.0 * 0.36, 14.0, Weight::Regular, col, 0.0);
        if self.editing && (self.time % 1.0) < 0.55 {
            let caret_x = if self.sni_edit.is_empty() {
                field.x + 13.0
            } else {
                field.x + 13.0 + tw - shift
            };
            cv.line(caret_x, field.cy() - 8.0, caret_x, field.cy() + 8.0, 1.4, p.accent);
        }
        cv.pop_clip();
        self.button(cv, p, Rect::new(PAGE_X + 14.0, by + 38.0 + 12.0, PAGE_W - 28.0, 45.0), "Save SNI", true, Hit::SaveSni, Some(Icon::SaveCheck));
        if !last {
            cv.line(PAGE_X + 59.0, y + total - 0.4, PAGE_X + PAGE_W - 14.0, y + total - 0.4, 0.8, p.hairline);
        }
        cv.pop_transform();
        total
    }

    fn ca_row(&mut self, cv: &mut Canvas, p: &Palette, y: f32, last: bool) -> f32 {
        let desc = "ZED decrypts port 443 locally with its own CA so the real SNI can be hidden when it is blocked. Browsers such as Chrome trust a user-installed CA; apps that refuse it are detected and tunnelled untouched, so they still work without the shield.";
        let desc_w = PAGE_W - 73.0;
        let dh = self.desc_h(cv, desc, desc_w, self.ca_anim);
        let val_lines = self.wrap_count(cv, self.ca_text(), desc_w, 12.5, Weight::Regular) as f32;
        let head_h = (20.0 + 20.5 + 1.0 + val_lines * 17.5 + 2.0 + dh).max(52.0);
        let body_h = 2.0 + 45.0 + 14.0;
        let total = head_h + body_h;
        self.begin_row(cv, y, total);
        if self.culled(y, total) {
            cv.pop_transform();
            return total;
        }
        let head = Rect::new(PAGE_X, y, PAGE_W, head_h);
        self.begin_press(cv, Hit::ExpandCa, head);
        self.push_hit(head, Hit::ExpandCa);
        let chip = Rect::new(PAGE_X + 14.0, y + 10.0, 32.0, 32.0);
        cv.rrect(chip, 9.0, p.chip);
        cv.rrect_stroke(chip, 9.0, 0.7, p.hairline);
        draw_icon(cv, Icon::Certificate, chip.cx(), chip.cy(), 18.0, p.icon, None);
        cv.text("Certificate", PAGE_X + 59.0, y + 10.0 + 15.5 * 0.93, 15.5, Weight::Medium, p.fg, 0.0);
        self.draw_wrapped(cv, self.ca_text(), PAGE_X + 59.0, y + 31.5, desc_w, 12.5, Weight::Regular, p.text2, 17.5, 99);
        let dy = y + 31.5 + val_lines * 17.5 + 2.0;
        let alpha = if self.ca_anim_ms < 320.0 { lerp(0.6, 1.0, self.ca_anim) } else { 1.0 };
        let max_lines = if self.ca_anim > 0.98 { 99 } else if self.ca_anim < 0.02 { 2 } else { 99 };
        cv.push_clip_rect(Rect::new(PAGE_X + 59.0, dy, desc_w, dh + 4.0));
        self.draw_wrapped(cv, desc, PAGE_X + 59.0, dy, desc_w, 12.5, Weight::Regular, p.text2.alpha(alpha), 18.6, max_lines);
        cv.pop_clip();
        cv.pop_transform();
        self.button(
            cv,
            p,
            Rect::new(PAGE_X + 14.0, y + head_h + 2.0, PAGE_W - 28.0, 45.0),
            "Install certificate",
            true,
            Hit::InstallCa,
            Some(Icon::InstallCert),
        );
        if !last {
            cv.line(PAGE_X + 59.0, y + total - 0.4, PAGE_X + PAGE_W - 14.0, y + total - 0.4, 0.8, p.hairline);
        }
        cv.pop_transform();
        total
    }

    fn info_card(&mut self, cv: &mut Canvas, p: &Palette, y: f32, rows: &[(Icon, &str, &str, Option<Hit>, bool)]) -> f32 {
        let h: f32 = 4.0
            + rows
                .iter()
                .map(|r| self.row_h(cv, r.2, PAGE_W - 73.0 - if r.4 { 28.0 } else { 0.0 }))
                .sum::<f32>();
        self.begin_block(cv, y, h, true);
        self.card_bg(cv, p, Rect::new(PAGE_X, y, PAGE_W, h));
        self.draw_row = 0;
        let mut ry = y + 2.0;
        for (i, (icon, title, sub, hit, chev)) in rows.iter().enumerate() {
            ry += self.row(cv, p, ry, *icon, title, sub, *chev, *hit, i == rows.len() - 1);
        }
        cv.pop_transform();
        y + h
    }

    fn draw_settings(&mut self, cv: &mut Canvas, p: &Palette) -> f32 {
        let mut y = self.page_head(cv, p, "Settings", Some("ZED's real settings. Tap a row to expand it."));
        // Find a setting card
        let fh = 4.0 + self.row_h(cv, "Every ZED setting in one place", PAGE_W - 101.0);
        self.begin_block(cv, y, fh, true);
        self.card_bg(cv, p, Rect::new(PAGE_X, y, PAGE_W, fh));
        self.draw_row = 0;
        self.row(cv, p, y + 2.0, Icon::FindSetting, "Find a setting", "Every ZED setting in one place", true, Some(Hit::FindSetting), true);
        cv.pop_transform();
        y += fh;

        y = self.label(cv, p, "Appearance", y);
        // Dark theme toggle + accent picker (exactly two options)
        let th = 4.0 + self.row_h(cv, "Dark", PAGE_W - 135.0) + 56.0 + 56.0;
        self.begin_block(cv, y, th, true);
        self.card_bg(cv, p, Rect::new(PAGE_X, y, PAGE_W, th));
        self.draw_row = 0;
        let mut ry = y + 2.0;
        ry += self.theme_row(cv, p, ry, false);
        ry += self.accent_row(cv, p, ry, Accent::Coral, false);
        self.accent_row(cv, p, ry, Accent::IconBlue, true);
        cv.pop_transform();
        y += th;

        if self.desktop {
            y = self.label(cv, p, "Desktop", y);
            let dh2 = 4.0 + 56.0 + 18.0 + 38.0 + 12.0 + 45.0 + 14.0 + 52.0;
            self.begin_block(cv, y, dh2, true);
            self.card_bg(cv, p, Rect::new(PAGE_X, y, PAGE_W, dh2));
            self.draw_row = 0;
            let mut ry = y + 2.0;
            ry += self.sysproxy_row(cv, p, ry);
            // port field + save
            let field = Rect::new(PAGE_X + 14.0, ry + 24.0, PAGE_W - 28.0 - 118.0, 38.0);
            self.push_hit(field, Hit::PortField);
            cv.rrect(field, 12.0, p.bg);
            cv.rrect_stroke(field, 12.0, 0.8, if self.editing_port { p.accent } else { p.hairline });
            cv.text("Proxy port", field.x, field.y - 6.0, 11.5, Weight::Medium, p.text2, 0.0);
            let shown = if self.port_edit.is_empty() { "8080" } else { &self.port_edit };
            cv.text(shown, field.x + 12.0, field.cy() + 14.0 * 0.36, 14.0, Weight::Regular, p.fg, 0.0);
            if self.editing_port && (self.time % 1.0) < 0.55 {
                let tw = cv.text_width(shown, 14.0, Weight::Regular, 0.0);
                cv.line(field.x + 13.0 + tw, field.cy() - 8.0, field.x + 13.0 + tw, field.cy() + 8.0, 1.4, p.accent);
            }
            self.button(cv, p, Rect::new(PAGE_X + PAGE_W - 14.0 - 108.0, ry + 24.0, 108.0, 38.0), "Save port", true, Hit::SavePort, Some(Icon::SaveCheck));
            ry += 18.0 + 38.0 + 12.0 + 14.0;
            cv.text("Proxy address", PAGE_X + 59.0, ry + 15.5 * 0.93, 15.5, Weight::Medium, p.fg, 0.0);
            let addr = format!("127.0.0.1:{}", self.port);
            cv.text(&addr, PAGE_X + 59.0, ry + 20.5 + 12.5 * 0.93, 12.5, Weight::Regular, p.text2, 0.0);
            let chip = Rect::new(PAGE_X + 14.0, ry + 4.0, 32.0, 32.0);
            cv.rrect(chip, 9.0, p.chip);
            cv.rrect_stroke(chip, 9.0, 0.7, p.hairline);
            draw_icon(cv, Icon::Route, chip.cx(), chip.cy(), 18.0, p.icon, None);
            cv.pop_transform();
            y += dh2;
        }

        y = self.label(cv, p, "SNI shield", y);
        // measure via dry heights
        let sni_h = {
            let desc = "Fallback SNI (used when the real site name is blocked). Used only when the real site name is blocked; the site itself still answers. Changing it takes effect on the next Start.";
            let dh = self.desc_h(cv, desc, PAGE_W - 73.0, self.sni_anim);
            (20.0 + 20.5 + 2.0 + dh).max(52.0) + 111.0 + 4.0
        };
        self.begin_block(cv, y, sni_h, true);
        self.card_bg(cv, p, Rect::new(PAGE_X, y, PAGE_W, sni_h));
        self.draw_row = 0;
        self.sni_row(cv, p, y + 2.0, true);
        cv.pop_transform();
        y += sni_h;

        y = self.label(cv, p, "Certificate", y);
        let ca_h = {
            let desc = "ZED decrypts port 443 locally with its own CA so the real SNI can be hidden when it is blocked. Browsers such as Chrome trust a user-installed CA; apps that refuse it are detected and tunnelled untouched, so they still work without the shield.";
            let dh = self.desc_h(cv, desc, PAGE_W - 73.0, self.ca_anim);
            let vl = self.wrap_count(cv, self.ca_text(), PAGE_W - 73.0, 12.5, Weight::Regular) as f32;
            (20.0 + 20.5 + 1.0 + vl * 17.5 + 2.0 + dh).max(52.0) + 61.0 + 4.0
        };
        self.begin_block(cv, y, ca_h, true);
        self.card_bg(cv, p, Rect::new(PAGE_X, y, PAGE_W, ca_h));
        self.draw_row = 0;
        self.ca_row(cv, p, y + 2.0, true);
        cv.pop_transform();
        y += ca_h;

        y = self.label(cv, p, "Help", y);
        y = self.info_card(
            cv,
            p,
            y,
            &[(Icon::Help, "Help", if self.desktop { "1. Press Install certificate and confirm in Windows.\n2. Press Start; the system proxy is set for you.\n3. To change the SNI, stop first, then edit it in Settings." } else { "1. Press Install certificate and follow the steps.\n2. Press Start and allow the VPN.\n3. To change the SNI, stop first, then edit it in Settings." }, None, false)],
        );

        y = self.label(cv, p, "How ZED works", y);
        y = self.info_card(
            cv,
            p,
            y,
            &[
                (Icon::Route, "Mode", "Local proxy · DoH resolution · SNI-shield fallback", None, false),
                (Icon::PublicIp, "Public IP", "Does not change — there is no server and no account", None, false),
                (Icon::Apps, "Apps", if self.desktop { "Apps using the Windows system proxy go through ZED" } else { "All apps go through ZED; ZED itself is excluded, so it never loops" }, None, false),
                (Icon::Gauge, "Limits", if self.desktop { "UDP is not carried (QUIC falls back to TCP)" } else { "UDP is not carried (QUIC falls back to TCP); IPv6 is not routed" }, None, false),
            ],
        );
        y
    }

    fn draw_search(&mut self, cv: &mut Canvas, p: &Palette) -> f32 {
        let mut y = self.page_head(cv, p, "Search", None);
        y += 16.0;
        self.begin_block(cv, y, 42.0, true);
        let field = Rect::new(PAGE_X, y, PAGE_W, 42.0);
        self.push_hit(field, Hit::SearchField);
        cv.rrect(field, 18.0, p.card);
        cv.rrect_stroke(field, 18.0, 0.8, p.hairline);
        draw_icon(cv, Icon::Search, PAGE_X + 21.0, field.cy(), 18.0, p.text3, None);
        if self.query.is_empty() {
            cv.text("SNI, certificate, IP…", PAGE_X + 38.0, field.cy() + 15.0 * 0.36, 15.0, Weight::Regular, p.text3, 0.0);
        } else {
            let inner_w = field.w - 38.0 - 14.0;
            let tw = cv.text_width(&self.query, 15.0, Weight::Regular, 0.0);
            let shift = (tw - inner_w).max(0.0);
            cv.push_clip_rrect(field, 18.0);
            cv.text(&self.query, PAGE_X + 38.0 - shift, field.cy() + 15.0 * 0.36, 15.0, Weight::Regular, p.fg, 0.0);
            if (self.time % 1.0) < 0.55 {
                let cx = PAGE_X + 39.0 + tw - shift;
                cv.line(cx, field.cy() - 9.0, cx, field.cy() + 9.0, 1.4, p.accent);
            }
            cv.pop_clip();
        }
        cv.pop_transform();
        y += 42.0 + 12.0;

        // Empty query (the common case) needs no allocation.
        let q: Cow<str> = if self.query.trim().is_empty() {
            Cow::Borrowed("")
        } else {
            Cow::Owned(self.query.trim().to_lowercase())
        };
        // Every typed word must match ("dark theme" finds Appearance;
        // v6 required the whole phrase as one substring).
        let show = |words: &str| q.split_whitespace().all(|w| words.contains(w));
        // measure rows first for card height (fixed array, no alloc)
        let mut kinds_buf = [0u8; 8];
        let mut kinds_len = 0usize;
        let mut push_kind = |k: u8| {
            kinds_buf[kinds_len] = k;
            kinds_len += 1;
        };
        if show("appearance theme dark light mode accent color coral blue") { push_kind(0); }
        if show("fallback sni shield host google blocked name") { push_kind(1); }
        if show("certificate ca install https browser trust") { push_kind(2); }
        if show("mode local proxy doh dns resolution") { push_kind(3); }
        if show("public ip address server account") { push_kind(4); }
        if show("help certificate start sni steps") { push_kind(5); }
        if show("limits udp quic ipv6 tcp") { push_kind(6); }
        if show("apps applications phone tunnel excluded loop") { push_kind(7); }
        let kinds = &kinds_buf[..kinds_len];
        if kinds.is_empty() {
            let h = 18.0 + 20.0 + 18.0;
            self.begin_block(cv, y, h, true);
            self.card_bg(cv, p, Rect::new(PAGE_X, y, PAGE_W, h));
            let msg: Cow<str> = if q.is_empty() {
                Cow::Borrowed("Type to search every setting.")
            } else {
                Cow::Owned(format!("No setting matches \u{201c}{q}\u{201d}."))
            };
            let msg = ellipsize(cv, &msg, PAGE_W - 36.0, 14.0, Weight::Regular, 0.0);
            cv.text(&msg, PAGE_X + 18.0, y + 18.0 + 14.0 * 0.93, 14.0, Weight::Regular, p.text3, 0.0);
            cv.pop_transform();
            return y + h;
        }
        // heights (approx via same formulas as rows)
        let mut total = 4.0f32;
        for k in kinds {
            total += match k {
                0 => self.row_h(cv, "Dark", PAGE_W - 135.0) + 56.0 + 56.0,
                1 => {
                    // Same formula as sni_row (v6 was 1dp short, so
                    // the row spilled past the search card edge).
                    let desc = "Fallback SNI (used when the real site name is blocked). Used only when the real site name is blocked; the site itself still answers. Changing it takes effect on the next Start.";
                    (20.0 + 20.5 + 2.0 + self.desc_h(cv, desc, PAGE_W - 73.0, self.sni_anim)).max(52.0) + 111.0
                }
                2 => {
                    let desc = "ZED decrypts port 443 locally with its own CA so the real SNI can be hidden when it is blocked. Browsers such as Chrome trust a user-installed CA; apps that refuse it are detected and tunnelled untouched, so they still work without the shield.";
                    let vl = self.wrap_count(cv, self.ca_text(), PAGE_W - 73.0, 12.5, Weight::Regular) as f32;
                    (20.0 + 20.5 + 1.0 + vl * 17.5 + 2.0 + self.desc_h(cv, desc, PAGE_W - 73.0, self.ca_anim)).max(52.0) + 61.0
                }
                3 => self.row_h(cv, "Local proxy · DoH resolution · SNI-shield fallback", PAGE_W - 73.0),
                4 => self.row_h(cv, "Does not change — there is no server and no account", PAGE_W - 73.0),
                5 => self.row_h(cv, if self.desktop { "1. Press Install certificate and confirm in Windows.\n2. Press Start; the system proxy is set for you.\n3. To change the SNI, stop first, then edit it in Settings." } else { "1. Press Install certificate and follow the steps.\n2. Press Start and allow the VPN.\n3. To change the SNI, stop first, then edit it in Settings." }, PAGE_W - 73.0),
                7 => self.row_h(cv, if self.desktop { "Apps using the Windows system proxy go through ZED" } else { "All apps go through ZED; ZED itself is excluded, so it never loops" }, PAGE_W - 73.0),
                _ => self.row_h(cv, if self.desktop { "UDP is not carried (QUIC falls back to TCP)" } else { "UDP is not carried (QUIC falls back to TCP); IPv6 is not routed" }, PAGE_W - 73.0),
            };
        }
        self.begin_block(cv, y, total, true);
        self.card_bg(cv, p, Rect::new(PAGE_X, y, PAGE_W, total));
        self.draw_row = 0;
        let mut ry = y + 2.0;
        let n = kinds.len();
        for (i, k) in kinds.iter().enumerate() {
            let last = i == n - 1;
            ry += match k {
                0 => {
                    let mut h = self.theme_row(cv, p, ry, false);
                    h += self.accent_row(cv, p, ry + h, Accent::Coral, false);
                    h + self.accent_row(cv, p, ry + h, Accent::IconBlue, last)
                }
                1 => self.sni_row(cv, p, ry, last),
                2 => self.ca_row(cv, p, ry, last),
                3 => self.row(cv, p, ry, Icon::Route, "Mode", "Local proxy · DoH resolution · SNI-shield fallback", false, None, last),
                4 => self.row(cv, p, ry, Icon::PublicIp, "Public IP", "Does not change — there is no server and no account", false, None, last),
                5 => self.row(cv, p, ry, Icon::Help, "Help", if self.desktop { "1. Press Install certificate and confirm in Windows.\n2. Press Start; the system proxy is set for you.\n3. To change the SNI, stop first, then edit it in Settings." } else { "1. Press Install certificate and follow the steps.\n2. Press Start and allow the VPN.\n3. To change the SNI, stop first, then edit it in Settings." }, false, None, last),
                7 => self.row(cv, p, ry, Icon::Apps, "Apps", if self.desktop { "Apps using the Windows system proxy go through ZED" } else { "All apps go through ZED; ZED itself is excluded, so it never loops" }, false, None, last),
                _ => self.row(cv, p, ry, Icon::Gauge, "Limits", if self.desktop { "UDP is not carried (QUIC falls back to TCP)" } else { "UDP is not carried (QUIC falls back to TCP); IPv6 is not routed" }, false, None, last),
            };
        }
        cv.pop_transform();
        y + total
    }

    fn draw_about(&mut self, cv: &mut Canvas, p: &Palette) -> f32 {
        // hero: pad top 56 (+ list pad 8), logo 84, name 50/800, sub, ver, marquee
        let mut y = 8.0 + 56.0;
        self.begin_block(cv, y, 84.0, false);
        if self.culled(y, 84.0) {
            cv.pop_transform();
        } else {
        let float_y = -5.0 * (2.0 * std::f32::consts::PI * self.time / 5.2).cos();
        let logo_rect = Rect::new(180.0 - 42.0, y + float_y, 84.0, 84.0);
        self.push_hit(logo_rect, Hit::Logo);
        self.begin_press(cv, Hit::Logo, logo_rect);
        let angle = self.logo_angle() % 360.0;
        cv.push_transform(0.0, float_y, 1.0, 1.0, 180.0, y + 42.0, 1.0);
        if angle.abs() > 0.1 {
            // rotate via shear slices: draw logo rotated by transforming points is
            // approximated with scaleX cos + skew from canvas transform
            let c = angle.to_radians().cos();
            cv.push_transform(0.0, 0.0, c, 1.0, 180.0, y + 42.0, 1.0);
            draw_z_logo(cv, 180.0, y + 42.0, 42.0);
            cv.pop_transform();
        } else {
            draw_z_logo(cv, 180.0, y + 42.0, 42.0);
        }
        cv.pop_transform();
        cv.pop_transform();
        cv.pop_transform();
        }
        y += 84.0 + 18.0;
        let lh = if self.culled(y, 50.0 * 1.17 * 1.02) {
            50.0 * 1.17 * 1.02
        } else {
            self.split_title(cv, "ZED", 0.0, y, 50.0, Weight::Black, p.fg, 220.0, true)
        };
        y += lh + 6.0;
        self.begin_block(cv, y, 20.0, false);
        if !self.culled(y, 20.0) {
            cv.text_centered("Local proxy · DoH · SNI shield", 180.0, y + 14.0 * 0.93, 14.0, Weight::Regular, p.text2, 0.0);
        }
        cv.pop_transform();
        y += 20.0 + 14.0;
        self.begin_block(cv, y, 24.0, false);
        if !self.culled(y, 24.0) {
            let vw = cv.text_width("v2.1.2", 12.0, Weight::MonoBold, 0.0) + 20.0;
            let ver = Rect::new(180.0 - vw / 2.0, y, vw, 24.0);
            cv.rrect(ver, 12.0, p.accent_soft);
            cv.rrect_stroke(ver, 12.0, 0.8, p.accent.alpha(0.35));
            cv.text_centered("v2.1.2", 180.0, ver.cy() + 12.0 * 0.36, 12.0, Weight::MonoBold, p.accent, 0.0);
        }
        cv.pop_transform();
        y += 24.0 + 34.0;
        // marquee 48dp/800 ls -0.03, gap 26, diamond, alternate solid/ghost
        let mh = 64.0;
        self.begin_block(cv, y, mh, false);
        if !self.culled(y, mh) {
        let words = ["Local proxy", "DoH", "SNI shield", "Liquid glass"];
        let widths = [
            cv.text_width(words[0], 48.0, Weight::Black, -0.03),
            cv.text_width(words[1], 48.0, Weight::Black, -0.03),
            cv.text_width(words[2], 48.0, Weight::Black, -0.03),
            cv.text_width(words[3], 48.0, Weight::Black, -0.03),
        ];
        let period: f32 = widths.iter().map(|w| w + 52.0).sum();
        let mut x = -(self.marquee_x.rem_euclid(period));
        let baseline = y + mh / 2.0 + 48.0 * 0.36;
        let mut rep = 0;
        while x < 360.0 {
            for (i, w) in words.iter().enumerate() {
                if x + widths[i] > -60.0 && x < 420.0 {
                    if i % 2 == 0 {
                        cv.text(w, x, baseline, 48.0, Weight::Black, p.fg, -0.03);
                    } else {
                        // Ghost outline follows the theme (v6 hardcoded
                        // white, invisible on the light background).
                        cv.text_stroke(w, x, baseline, 48.0, Weight::Black, p.fg.alpha(0.5), -0.03);
                    }
                }
                x += widths[i] + 26.0;
                // diamond: 7dp square rotated 45
                let dcy = y + mh / 2.0;
                cv.polygon(
                    &[(x, dcy - 5.0), (x + 5.0, dcy), (x, dcy + 5.0), (x - 5.0, dcy)],
                    p.accent,
                );
                x += 26.0;
            }
            rep += 1;
            if rep > 4 {
                break;
            }
        }
        }
        cv.pop_transform();
        y += mh + 20.0;

        y = self.warning(
            cv,
            p,
            "No server, no account, and your public IP does not change. Browsers trust ZED's certificate; apps that refuse it connect directly, without the SNI shield.",
            y,
        );
        y = self.label(cv, p, "About", y);
        y = self.info_card(
            cv,
            p,
            y,
            &[
                (Icon::Tag, "Version", "ZED 2.1.2", None, false),
                (Icon::Sparkle, "Interface", "Liquid-glass bar, dot network, springs and expandable settings rows.", None, false),
                (Icon::Cpu, "Engine", "Local HTTP/HTTPS proxy with DoH resolution and an SNI-shielding fallback.", None, false),
            ],
        );
        y = self.label(cv, p, "Links", y);
        y = self.info_card(
            cv,
            p,
            y,
            &[
                (Icon::Person, "Author", "amirh00sain (amir shayanfar)", None, false),
                (Icon::Branch, "GitHub", "github.com/amirh00sain/zed", Some(Hit::Link(0)), true),
                (Icon::Plane, "Telegram", "@amirh00sain \u{b7} @spider_vpn1", Some(Hit::TelegramCard), true),
                (Icon::Heart, "Support", "daramet.com/spiderpanel", Some(Hit::Link(2)), true),
            ],
        );
        y = self.label(cv, p, "Credits", y);
        y = self.info_card(
            cv,
            p,
            y,
            &[
                (Icon::Lens, "Edge refraction", "Lens from Kyant0/AndroidLiquidGlass (Apache-2.0).", None, false),
                (Icon::Code, "Original interface", "HyperSpring by olilio3 (Apache-2.0): design and animation.", None, false),
            ],
        );
        y = self.label(cv, p, "Settings", y);
        y = self.info_card(
            cv,
            p,
            y,
            &[(Icon::Undo, "Reset SNI", "Fallback SNI goes back to google.com", Some(Hit::ResetSni), true)],
        );
        y
    }

    /// Dot network. All time-dependent inputs arrive pre-quantized
    /// (see BgKey) so the result can be cached as a background layer.
    /// `t` = quantized ambient time, `wave_ms` = quantized entrance
    /// clock when the entrance wave is active, `glow` = quantized
    /// touch glow (hero only), `accent` = quantized accent colour.
    #[allow(clippy::too_many_arguments)]
    fn draw_dots(&self, cv: &mut Canvas, p: &Palette, dh: f32, hero: bool, t: f32, wave_ms: Option<f32>, glow: Option<(f32, f32, f32)>, accent: Color) {
        let dim = if hero { 0x2A } else { 0x1A } as f32 / 255.0;
        let base = if p.dark { Color::rgb(255, 255, 255) } else { Color::rgb(0, 0, 0) };
        // ambient lights (main pages) / touch glow (hero); fixed
        // array, no per-frame Vec allocation. (cx, cy, r, alpha)
        let fade_in = (t / 1.6).min(1.0);
        let mut lights = [(0.0f32, 0.0f32, 1.0f32, 0.0f32); 2];
        let mut n_lights = 0usize;
        if hero {
            if let Some((gx, gy, ga)) = glow {
                lights[0] = (gx, gy, 120.0, ga);
                n_lights = 1;
            }
        } else {
            let p1 = 2.0 * std::f32::consts::PI * t / 31.0;
            lights[0] = (
                360.0 * (0.5 + 0.38 * p1.sin()),
                dh * (0.22 + 0.12 * (2.0 * p1 + 0.7).sin()),
                190.0,
                (0.30 + 0.10 * (2.0 * std::f32::consts::PI * t / 7.0).sin()) * fade_in,
            );
            let p2 = 2.0 * std::f32::consts::PI * t / 23.0;
            lights[1] = (
                360.0 * (0.5 + 0.42 * (1.3 * p2).cos()),
                dh * (0.68 + 0.16 * p2.sin()),
                150.0,
                (0.20 + 0.08 * (2.0 * std::f32::consts::PI * t / 9.0 + 1.3).sin()) * fade_in,
            );
            n_lights = 2;
        }
        // entrance wave band
        let wave = wave_ms.map(|ms| {
            let pp = clamp01((ms - 300.0) / 1050.0);
            let max_r = 317.0f32.hypot(dh - 106.0) + 90.0;
            let r = max_r * (1.0 - (1.0 - pp) * (1.0 - pp));
            let a = if ms < 300.0 { 0.0 } else { 0.9 * (1.0 - seg(pp, 0.55, 1.0)) };
            (43.0f32, 106.0f32, r, a)
        });
        let mut y = 11.0;
        while y < dh + 11.0 {
            let mut x = 11.0;
            while x < 371.0 {
                cv.circle(x, y, 0.9, base.alpha(dim));
                let mut lit = 0.0f32;
                for (lx, ly, lr, la) in &lights[..n_lights] {
                    // dist2 compare first; sqrt only inside the light.
                    let dx = x - lx;
                    let dy = y - ly;
                    let d2 = dx * dx + dy * dy;
                    if d2 < lr * lr {
                        let d = d2.sqrt() / lr;
                        let m = if d < 0.45 {
                            lerp(1.0, 0.4, d / 0.45)
                        } else {
                            lerp(0.4, 0.0, (d - 0.45) / 0.55)
                        };
                        lit = lit.max(la * m);
                    }
                }
                if let Some((ox, oy, r, a)) = wave {
                    let dx = x - ox;
                    let dy = y - oy;
                    let d2 = dx * dx + dy * dy;
                    let outer = r + 6.0;
                    if d2 < outer * outer {
                        let d = d2.sqrt();
                        if d > r - 90.0 {
                            lit = lit.max(a * (1.0 - (r - d) / 90.0).clamp(0.0, 1.0));
                        }
                    }
                }
                if lit > 0.02 {
                    cv.circle(x, y, 1.7, accent.alpha(lit.min(1.0)));
                }
                x += 22.0;
            }
            y += 22.0;
        }
    }

    /// Quantized background parameters + cache key for the current
    /// frame. Returns (key, t_q, wave_ms_q, glow_q, accent_q).
    fn bg_params(&self, cv: &Canvas, p: &Palette, hero: bool) -> (BgKey, f32, Option<f32>, Option<(f32, f32, f32)>, Color) {
        // Ambient lights: ~33ms buckets (30Hz). Hero has no ambient
        // lights, so its layer is time-independent.
        let t_bucket = if hero { 0 } else { (self.time * 30.0).floor() as i64 };
        let t_q = t_bucket as f32 / 30.0;
        // Entrance wave: finer 16ms buckets.
        let (wave_bucket, wave_ms) = if !self.entrance_done && self.tab == Tab::Home {
            let b = (self.entrance_ms / 16.0).floor() as i64;
            (b, Some(b as f32 * 16.0))
        } else {
            (-1, None)
        };
        // Touch glow (hero only): 4dp position, 1/32 alpha steps.
        let (glow_key, glow) = if hero && self.touch_glow.2 > 0.01 {
            let (gx, gy, ga, _) = self.touch_glow;
            let qx = (gx / 4.0).round() as i32;
            let qy = (gy / 4.0).round() as i32;
            let qa = ((ga * 32.0).round() as i32).clamp(1, 32);
            ((qx, qy, qa), Some((qx as f32 * 4.0, qy as f32 * 4.0, qa as f32 / 32.0)))
        } else {
            ((0, 0, 0), None)
        };
        // Accent cross-fade: 1/32 mix steps, drawn with the
        // quantized colour so cache hits are exact.
        let mix_q = (self.accent_mix * 32.0).round() / 32.0;
        let accent_q = ACCENT_CORAL.lerp(ACCENT_ICON_BLUE, mix_q);
        let accent_packed = (accent_q.0 as u32)
            | ((accent_q.1 as u32) << 8)
            | ((accent_q.2 as u32) << 16)
            | ((accent_q.3 as u32) << 24);
        let _ = p;
        (
            BgKey {
                w: cv.w,
                h: cv.h,
                dark: p.dark,
                hero,
                accent_packed,
                t_bucket,
                wave_bucket,
                glow: glow_key,
            },
            t_q,
            wave_ms,
            glow,
            accent_q,
        )
    }

    fn bg_slot(&self, key: &BgKey) -> Option<usize> {
        self.bg_cache.iter().position(|(k, px)| k == key && px.len() == key.w * key.h)
    }

    /// Render the background layer into the canvas and store a copy
    /// in the cache (clone only on rebuild). Caller must treat the
    /// canvas contents as disposable.
    fn render_bg_to_cache(&mut self, cv: &mut Canvas, p: &Palette, dh: f32, hero: bool) {
        let (key, t_q, wave_ms, glow, accent_q) = self.bg_params(cv, p, hero);
        if self.bg_slot(&key).is_some() {
            return;
        }
        cv.clear(p.bg);
        self.draw_dots(cv, p, dh, hero, t_q, wave_ms, glow, accent_q);
        let px = cv.px.clone();
        self.bg_cache.retain(|(k, _)| !(k.w == key.w && k.h == key.h && k.dark == key.dark && k.hero == key.hero && k.t_bucket != key.t_bucket && k.wave_bucket == -1 && key.wave_bucket == -1));
        self.bg_cache.push((key, px));
        while self.bg_cache.len() > 4 {
            self.bg_cache.remove(0);
        }
    }

    /// Make sure the background layer for `hero` is cached, rendering
    /// it into the (disposable) canvas on a miss. Used before
    /// compositing steps that need a Disc/Shift blit, which cannot
    /// render in place.
    fn ensure_bg(&mut self, cv: &mut Canvas, p: &Palette, dh: f32, hero: bool) {
        let (key, ..) = self.bg_params(cv, p, hero);
        if self.bg_slot(&key).is_none() {
            self.render_bg_to_cache(cv, p, dh, hero);
        }
    }

    /// Composite the background layer (clear + dots) onto the canvas,
    /// from cache when possible.
    fn draw_bg(&mut self, cv: &mut Canvas, p: &Palette, dh: f32, hero: bool, blit: BgBlit) {
        let (key, t_q, wave_ms, glow, accent_q) = self.bg_params(cv, p, hero);
        if let Some(slot) = self.bg_slot(&key) {
            // Move hit to the back (most-recent) so eviction keeps
            // the variants that alternate every frame.
            let entry = self.bg_cache.remove(slot);
            self.bg_cache.push(entry);
            let src = &self.bg_cache.last().unwrap().1;
            blit_bg(cv, src, blit);
            return;
        }
        match blit {
            BgBlit::Full => {
                self.render_bg_to_cache(cv, p, dh, hero);
                // render_bg_to_cache left the layer on the canvas.
            }
            BgBlit::Disc { cx, cy, r } => {
                // Fallback (callers pre-ensure): original clipped draw.
                cv.push_clip_circle(cx, cy, r);
                cv.fill_rect(Rect::new(0.0, 0.0, 360.0, dh), p.bg);
                self.draw_dots(cv, p, dh, hero, t_q, wave_ms, glow, accent_q);
                cv.pop_clip();
            }
            BgBlit::Shift { dx } => {
                cv.push_transform(dx, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0);
                cv.rrect(Rect::new(0.0, 0.0, 360.0, dh), 0.0, p.bg);
                self.draw_dots(cv, p, dh, hero, t_q, wave_ms, glow, accent_q);
                cv.pop_transform();
            }
        }
    }

    fn draw_page(&mut self, cv: &mut Canvas, p: &Palette, tab: Tab, search: bool) -> f32 {
        self.draw_idx = 0;
        self.draw_row = 0;
        self.cascade_d = self.cascade_base;
        self.card_delay = self.cascade_base;
        self.card_rows = 0;
        self.cascade_fixed = if tab == Tab::About && !search {
            Some(self.cascade_base)
        } else {
            None
        };
        let saved_tab = self.tab;
        self.tab = tab;
        self.draw_scroll = if search { self.search_scroll } else { self.scroll[tab as usize] };
        cv.push_transform(0.0, -self.draw_scroll, 1.0, 1.0, 0.0, 0.0, 1.0);
        let end = if search {
            self.draw_search(cv, p)
        } else {
            match tab {
                Tab::Home => self.draw_home(cv, p),
                Tab::Log => self.draw_log(cv, p),
                Tab::Settings => self.draw_settings(cv, p),
                Tab::About => self.draw_about(cv, p),
            }
        };
        cv.pop_transform();
        self.tab = saved_tab;
        if search {
            self.search_content_h = end + 110.0;
        }
        end
    }

    fn pinned_bar(&mut self, cv: &mut Canvas, p: &Palette, title: &str, back: bool) {
        let scroll = if self.searching { self.search_scroll } else { self.scroll[self.tab as usize] };
        let g = if back {
            1.0
        } else {
            clamp01((scroll - 130.0 * 0.55) / (130.0 * 0.35))
        };
        // TopBlur veil: blur + gradient (sigma 11, alpha .55/.25/0)
        cv.blur_rrect(Rect::new(0.0, 0.0, 360.0, 44.0), 0.0, 5.0);
        let veil = if p.dark { Color::rgb(0, 0, 0) } else { Color::rgb(245, 245, 247) };
        cv.gradient_rect(
            Rect::new(0.0, 0.0, 360.0, 44.0),
            veil.alpha(0.55),
            veil.alpha(0.25),
            veil.alpha(0.0),
        );
        if g > 0.01 {
            cv.rrect(Rect::new(0.0, 0.0, 360.0, 52.0), 0.0, p.bg.alpha(g));
            cv.line(0.0, 51.6, 360.0, 51.6, 0.8, p.hairline.alpha(g));
        }
        let mut tx = PAGE_X + 8.0;
        if back {
            let btn = Rect::new(PAGE_X, 4.0, 44.0, 44.0);
            self.hits.push((btn, Hit::BackSearch));
            self.begin_press(cv, Hit::BackSearch, btn);
            draw_icon(cv, Icon::Back, btn.cx(), btn.cy(), 24.0, p.fg, None);
            cv.pop_transform();
            tx = PAGE_X + 44.0 + 4.0;
        }
        if g > 0.01 {
            cv.text(title, tx, 26.0 + 17.0 * 0.36 + 8.0 * (1.0 - g), 17.0, Weight::Bold, p.fg.alpha(g), 0.0);
        }
    }

    fn draw_navbar(&mut self, cv: &mut Canvas, p: &Palette, dh: f32) {
        // entrance rise: delay 950ms, 140dp, spring 0.6/0.7
        let rise = if !self.entrance_done {
            let s = spring_prog(0.6, 0.7, (self.entrance_ms - 950.0) / 1000.0);
            140.0 * (1.0 - s)
        } else {
            0.0
        };
        let bar = Rect::new(22.0, dh - 80.0 + rise, 316.0, 66.0);
        let press = self.bar_press.x;
        let compact = self.compact.x;
        let f = lerp(1.0, 0.86, compact);
        let drop = compact * (66.0 * 0.14 / 2.0 + 4.0);
        let st_x = (self.shift_x.x.abs() / 5.0) * 0.015;
        let st_y = (self.shift_y.x.abs() / 2.5) * 0.006;
        let scale_x = f * (1.0 + 0.02 * press + st_x - 0.5 * st_y);
        let scale_y = f * (1.0 + 0.02 * press + st_y - 0.25 * st_x);
        cv.push_transform(
            self.shift_x.x,
            self.shift_y.x + drop,
            scale_x,
            scale_y,
            bar.cx(),
            bar.cy(),
            1.0,
        );
        // glass material
        cv.glass_rrect(bar, 33.0);
        cv.rrect(bar, 33.0, p.glass_tint);
        // press glow radius 64 alpha .25*press under finger
        if press > 0.01 {
            cv.push_clip_rrect(bar, 33.0);
            cv.glow(self.bar_finger.0, self.bar_finger.1, 64.0, Color::rgb(255, 255, 255).alpha(0.25 * press));
            cv.pop_clip();
        }
        // edge + rim (45deg): brighter top-left
        cv.rrect_stroke(bar, 33.0, 0.6, Color::rgba(255, 255, 255, if p.dark { 31 } else { 90 }));
        cv.line(bar.x + 34.0, bar.y + 0.9, bar.x + bar.w - 34.0, bar.y + 0.9, 1.0, Color::rgba(255, 255, 255, if p.dark { 90 } else { 150 }));
        // pill
        let seg = 79.0;
        let pill_cx = bar.x + seg * self.pill.x + seg / 2.0;
        let lift_h = self.lift_h.x;
        let lift_v = self.lift_v.x;
        let rest_w = seg - 8.0;
        let rest_h = 58.0;
        let mut pw = rest_w * (1.0 + 6.0 * lift_h / rest_h);
        let mut ph = rest_h + 6.0 * lift_v;
        pw *= 1.0 + self.stretch;
        ph *= 1.0 - self.stretch;
        let pill = Rect::new(pill_cx - pw / 2.0, bar.cy() - ph / 2.0, pw, ph);
        cv.rrect(pill, ph / 2.0, p.pill);
        // tabs
        let icons = [Icon::Home, Icon::Terminal, Icon::Gear, Icon::Info];
        for (i, (tab, name)) in TABS.iter().enumerate() {
            let cx = bar.x + seg * i as f32 + seg / 2.0;
            let near = (1.0 - (self.pill.x - i as f32).abs()).max(0.0);
            let color = p.text2.lerp(p.accent, near);
            let gesture = if self.icon_gesture_ms[i] < 1400.0 {
                Some(self.icon_gesture_ms[i])
            } else {
                None
            };
            draw_icon(cv, icons[i], cx, bar.cy() - 8.0, 24.0, color, gesture);
            cv.text_centered(name, cx, bar.cy() + 19.0, 12.0, Weight::Medium, color, 0.0);
            self.hits.push((Rect::new(bar.x + seg * i as f32, bar.y, seg, 66.0), Hit::Tab(*tab)));
        }
        cv.pop_transform();
    }

    /// Telegram card (v7): modal glass bottom sheet over About.
    /// Backdrop blur + dim (tap dismisses), sheet rises 56dp with a
    /// 0.96 -> 1 scale about its bottom centre on the app's EXPO_OUT
    /// curve (420ms, like the search push) and leaves on EASE
    /// (300ms, like expand-close). Accent-aware: plane chips, header
    /// dash and ripple follow Coral / Icon Blue in both themes.
    fn draw_telegram_card(&mut self, cv: &mut Canvas, p: &Palette, dh: f32, backdrop: bool) {
        let a = self.tg_anim.clamp(0.0, 1.0);
        if backdrop {
            // Software path: CPU backdrop blur + dim. The GPU path
            // passes backdrop=false and does this in the fragment
            // shader over the cached main-scene texture instead.
            cv.blur_rrect(Rect::new(0.0, 0.0, 360.0, dh), 0.0, 6.0 * a);
            let dim = if p.dark { 0.55 } else { 0.38 };
            cv.rrect(Rect::new(0.0, 0.0, 360.0, dh), 0.0, Color::rgb(0, 0, 0).alpha(dim * a));
        }
        self.hits.push((Rect::new(0.0, 0.0, 360.0, dh), Hit::TelegramBackdrop));

        // sheet geometry: floating card above the navbar, clamped so
        // short windows (split-screen / keyboard) still fit it.
        let card_w = PAGE_W;
        let card_h = 252.0f32.min(dh - 120.0).max(190.0);
        let card_x = PAGE_X;
        let card_y = (dh - 96.0 - card_h).max(56.0);
        let dy = (1.0 - a) * 56.0;
        let scale = lerp(0.96, 1.0, a);
        cv.push_transform(0.0, dy, scale, scale, 180.0, card_y + card_h, a);
        let card = Rect::new(card_x, card_y, card_w, card_h);
        cv.glass_rrect(card, 26.0);
        let fill = if p.dark {
            Color::rgb(20, 20, 23).alpha(0.88)
        } else {
            Color::rgb(255, 255, 255).alpha(0.92)
        };
        cv.rrect(card, 26.0, fill);
        cv.rrect_stroke(card, 26.0, 0.8, p.hairline);
        // top rim light, same material language as the navbar
        cv.line(card.x + 30.0, card.y + 0.9, card.x + card.w - 30.0, card.y + 0.9, 1.0,
                Color::rgba(255, 255, 255, if p.dark { 70 } else { 160 }));
        // grab handle
        let handle = Rect::new(180.0 - 19.0, card.y + 10.0, 38.0, 4.5);
        cv.rrect(handle, 2.25, p.text3.alpha(0.55));

        // header: accent dash + Telegram + hint
        let hy = card.y + 26.0;
        cv.rrect(Rect::new(card.x + 20.0, hy + 6.0, 14.0, 2.0), 1.0, p.accent);
        cv.text("Telegram", card.x + 42.0, hy + 19.0 * 0.93, 19.0, Weight::Bold, p.fg, -0.01);
        cv.text("Choose where to open", card.x + 42.0, hy + 24.0 + 12.5 * 0.93, 12.5, Weight::Regular, p.text2, 0.0);

        // option rows
        let row_h = 68.0;
        let rows_y = card.y + card_h - 16.0 - row_h * 2.0 - 8.0;
        for (i, (id, sub, _url)) in TELEGRAM_OPTIONS.iter().enumerate() {
            let ry = rows_y + i as f32 * (row_h + 8.0);
            let rect = Rect::new(card.x + 12.0, ry, card.w - 24.0, row_h);
            let hit = Hit::Telegram(i);
            self.begin_press(cv, hit, rect);
            // hit rect in screen space (sheet transform at rest is
            // identity; during the 420ms entrance taps still land on
            // the resting rect, which is where the sheet ends up)
            self.hits.push((rect, hit));
            cv.rrect(rect, 18.0, p.chip);
            cv.rrect_stroke(rect, 18.0, 0.8, p.hairline);
            // plane chip, accent-soft like the version chip
            let chip = Rect::new(rect.x + 12.0, ry + (row_h - 44.0) / 2.0, 44.0, 44.0);
            cv.rrect(chip, 14.0, p.accent_soft);
            cv.rrect_stroke(chip, 14.0, 0.8, p.accent.alpha(0.35));
            draw_icon(cv, Icon::Plane, chip.cx(), chip.cy(), 22.0, p.accent, None);
            let tx = rect.x + 12.0 + 44.0 + 14.0;
            cv.text(id, tx, ry + 16.0 + 16.0 * 0.93, 16.0, Weight::Medium, p.fg, 0.0);
            cv.text(sub, tx, ry + 16.0 + 21.0 + 12.5 * 0.93, 12.5, Weight::Regular, p.text2, 0.0);
            draw_icon(cv, Icon::Chevron, rect.x + rect.w - 22.0, ry + row_h / 2.0, 20.0, p.text3, None);
            self.ripple(cv, hit, rect, p);
            cv.pop_transform();
        }
        cv.pop_transform();
    }

    pub fn draw(&mut self, cv: &mut Canvas) {
        if self.wide {
            self.draw_wide(cv);
            return;
        }
        let p = self.palette();
        let dh = cv.dh();
        self.draw_dh = dh;
        self.hits.clear();
        let hero = self.tab == Tab::About;
        let revealing = self.prev_tab.is_some() && self.reveal_ms < 900.0;
        let search_overlay = self.search_anim > 0.001 || self.searching;
        if search_overlay {
            // Pre-render the search page's background layer into the
            // cache while the canvas is still disposable; the overlay
            // itself composites it with a Shift blit.
            self.ensure_bg(cv, &p, dh, false);
        }

        if revealing {
            // TabReveal.java, faithfully: 900ms WAVE bezier(0.4,0.1,
            // 0.15,1); disc born at tapped segment centre r=26dp ->
            // hypot(farthest corner)+40; new page scale 1.04->1 about
            // pivot, RIM glass edge (34dp, amount 26*force, shine);
            // old page PUSH shader (40dp, amount 48*force) then blur
            // 10dp*t, scale 1->0.92, alpha 1->0.45; force=1-t^3;
            // ring glow 16dp alpha 55(1-t) + line 2dp alpha 200(1-t).
            let prev = self.prev_tab.unwrap();
            let t = wave_curve(clamp01(self.reveal_ms / 900.0));
            let force = 1.0 - t * t * t;
            let cx = self.reveal_cx;
            let cy = dh - 47.0;
            let max_r = (cx.max(360.0 - cx)).hypot(cy.max(dh - cy)) + 40.0;
            let r = lerp(26.0, max_r, t);
            let s_new = lerp(1.04, 1.0, t);
            let k_old = 1.0 - 0.08 * t;
            // 1) old page snapshot at scale 1 (own bg + dots + cascade
            //    clock preserved from select time). Rendered ONCE on
            //    the first reveal frame and reused for every remaining
            //    frame: the old cascade clock is frozen at its
            //    first-frame value instead of advancing through the
            //    wave. Visually negligible (the old page is pushed,
            //    blurred, scaled to 0.92 and faded to 0.45 alpha), and
            //    it removes a full page redraw from every reveal frame.
            let snapshot_ok = matches!(
                &self.reveal_snapshot,
                Some((w, h, px)) if *w == cv.w && *h == cv.h && px.len() == cv.w * cv.h
            );
            if !snapshot_ok {
                self.draw_bg(cv, &p, dh, prev == Tab::About, BgBlit::Full);
                let saved_hits = std::mem::take(&mut self.hits);
                let (saved_ms, saved_base, saved_dy) =
                    (self.page_ms, self.cascade_base, self.cascade_dy);
                self.page_ms = self.prev_page_ms + self.reveal_ms;
                self.cascade_base = self.prev_cascade_base;
                self.cascade_dy = self.prev_cascade_dy;
                self.draw_page(cv, &p, prev, false);
                self.page_ms = saved_ms;
                self.cascade_base = saved_base;
                self.cascade_dy = saved_dy;
                self.hits = saved_hits;
                self.reveal_snapshot = Some((cv.w, cv.h, cv.px.clone()));
            }
            // New page's background layer must be cached before the
            // composite, so the disc can be filled with a blit.
            self.ensure_bg(cv, &p, dh, hero);
            // 2) composite old over root bg: push -> blur -> scale/alpha.
            // Cached per quantized t (24 steps over the wave); the
            // cached skip-disc is never larger than the current disc,
            // which the disc blit below covers completely.
            let t_q = (t * 24.0) as i32;
            let cache_ok = matches!(
                &self.reveal_old_cache,
                Some((q, w, h, px)) if *q == t_q && *w == cv.w && *h == cv.h && px.len() == cv.w * cv.h
            );
            if cache_ok {
                let px = &self.reveal_old_cache.as_ref().unwrap().3;
                cv.px.copy_from_slice(px);
            } else {
                cv.clear(p.bg);
                {
                    let snapshot = &self.reveal_snapshot.as_ref().unwrap().2;
                    cv.composite_old_wave(
                        snapshot,
                        cx,
                        cy,
                        k_old,
                        1.0 - 0.55 * t,
                        10.0 * t,
                        48.0 * force,
                        r / k_old,
                        (r * s_new - 2.0).max(0.0),
                    );
                }
                self.reveal_old_cache = Some((t_q, cv.w, cv.h, cv.px.clone()));
            }
            // 3) new page inside the disc: opaque bg + dots first
            //    (original page background, here a disc blit of the
            //    cached layer), then cascade content, scaled about
            //    pivot; clip radius scales with the page.
            self.draw_bg(cv, &p, dh, hero, BgBlit::Disc { cx, cy, r: r * s_new });
            cv.push_clip_circle(cx, cy, r * s_new);
            cv.push_transform(0.0, 0.0, s_new, s_new, cx, cy, 1.0);
            let end = self.draw_page(cv, &p, self.tab, false);
            self.content_h[self.tab as usize] = end + 110.0;
            cv.pop_transform();
            cv.pop_clip();
            // 4) RIM glass edge + accent ring (ring unscaled, as original).
            cv.rim_wave(cx, cy, r * s_new, 34.0 * s_new, 26.0 * force * s_new);
            cv.ring(cx, cy, r, 16.0, p.accent.alpha(55.0 / 255.0 * (1.0 - t)));
            cv.ring(cx, cy, r, 2.0, p.accent.alpha(200.0 / 255.0 * (1.0 - t)));
        } else {
            self.prev_tab = None;
            self.reveal_snapshot = None;
            self.reveal_old_cache = None;
        self.reveal_old_cache = None;
            self.draw_bg(cv, &p, dh, hero, BgBlit::Full);
            let end = self.draw_page(cv, &p, self.tab, false);
            self.content_h[self.tab as usize] = end + 110.0;
        }
        if revealing {
            // Mid-wave the new page is scaled/clipped; its rows are
            // not where their rects say. Only the navbar (drawn
            // below) stays live, so rapid tab taps still work.
            self.hits.clear();
        }

        // search push/pop overlay
        if search_overlay {
            let a = self.search_anim;
            // under page already drawn; dim/shrink illusion via bg veil
            cv.rrect(Rect::new(0.0, 0.0, 360.0, dh), 0.0, p.bg.alpha(0.55 * a));
            // The page underneath is covered: its hit rects must not
            // fire through the search page (v6 leak). Pinned back +
            // navbar hits are registered after this.
            self.hits.clear();
            let dx = (1.0 - a) * 360.0;
            // Opaque page background + dots, shifted (cached layer).
            self.draw_bg(cv, &p, dh, false, BgBlit::Shift { dx });
            cv.push_transform(dx, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0);
            self.draw_page(cv, &p, Tab::Settings, true);
            cv.pop_transform();
        }

        let (title, back) = if self.searching || self.search_anim > 0.5 {
            ("Search", true)
        } else {
            (TABS[self.tab as usize].1, false)
        };
        let title = if self.tab == Tab::Home && !back { "ZED" } else { title };
        self.pinned_bar(cv, &p, title, back);
        self.draw_navbar(cv, &p, dh);

        if self.tg_anim > 0.001 {
            self.hits.clear();
            self.draw_telegram_card(cv, &p, dh, true);
        }

        if let Some((msg, _)) = &self.toast {
            let w = cv.text_width(msg, 13.0, Weight::Medium, 0.0) + 32.0;
            let rect = Rect::new(180.0 - w / 2.0, dh - 140.0, w, 40.0);
            cv.rrect(rect, 20.0, if p.dark { Color::rgb(38, 38, 43) } else { Color::rgb(17, 17, 20) });
            cv.text_centered(msg, 180.0, rect.cy() + 13.0 * 0.36, 13.0, Weight::Medium, Color::rgb(245, 245, 247), 0.0);
        }
    }

    // ------------------------------------------------ GPU layers (v10)
    //
    // The GPU presenter (gpu.rs) composites cached scene textures.
    // These entry points rasterise one layer each with the exact
    // same code `draw` uses, so the look is unchanged; only the
    // compositing (wave clip/push/blur/ring, backdrop blur, search
    // slide, upscale) moved to fragment shaders.

    /// Background colour (clear colour for the GPU frame).
    pub fn bg_rgb(&self) -> (f32, f32, f32) {
        let c = self.palette().bg;
        (c.0 as f32 / 255.0, c.1 as f32 / 255.0, c.2 as f32 / 255.0)
    }

    /// Current accent colour (wave ring in the shader).
    pub fn accent_rgb(&self) -> (f32, f32, f32) {
        let c = self.palette().accent;
        (c.0 as f32 / 255.0, c.1 as f32 / 255.0, c.2 as f32 / 255.0)
    }

    /// TabReveal wave parameters for the shader, if a wave is live.
    /// Same numbers as the software composite in `draw`.
    pub fn wave_info(&self, dh: f32) -> Option<WaveInfo> {
        if self.prev_tab.is_none() || self.reveal_ms >= 900.0 {
            return None;
        }
        let t = wave_curve(clamp01(self.reveal_ms / 900.0));
        let cx = self.reveal_cx;
        let cy = dh - 47.0;
        let max_r = (cx.max(360.0 - cx)).hypot(cy.max(dh - cy)) + 40.0;
        Some(WaveInfo {
            t,
            cx,
            cy,
            r: lerp(26.0, max_r, t),
            s_new: lerp(1.04, 1.0, t),
            k_old: 1.0 - 0.08 * t,
            force: 1.0 - t * t * t,
            old_alpha: 1.0 - 0.55 * t,
            blur_dp: 10.0 * t,
        })
    }

    /// Search overlay progress + theme, if the overlay is visible.
    pub fn search_info(&self) -> Option<(f32, bool)> {
        if self.search_anim > 0.001 || self.searching {
            Some((self.search_anim, self.settings.dark))
        } else {
            None
        }
    }

    /// Telegram card progress + theme, if the card is visible.
    pub fn telegram_info(&self) -> Option<(f32, bool)> {
        if self.tg_anim > 0.001 {
            Some((self.tg_anim, self.settings.dark))
        } else {
            None
        }
    }

    /// Hash of everything that affects the main scene's pixels,
    /// with continuous values quantized to sub-pixel steps. The GPU
    /// presenter re-rasterises the cached main-scene texture only
    /// when this changes (plus every frame while actively animating,
    /// where the caller forces a redraw). Wave progress and the
    /// Telegram card are excluded: both are shader/layer effects
    /// over the scene, so the scene under them stays cached.
    pub fn visual_key(&self) -> u64 {
        use std::collections::hash_map::DefaultHasher;
        let mut h = DefaultHasher::new();
        let q = |h: &mut DefaultHasher, v: f32, step: f32| {
            ((v / step).round() as i64).hash(h);
        };
        (self.tab as u8).hash(&mut h);
        (self.conn as u8).hash(&mut h);
        self.settings.dark.hash(&mut h);
        self.settings.sni.hash(&mut h);
        self.ca_installed.hash(&mut h);
        self.error.hash(&mut h);
        self.log.all().len().hash(&mut h);
        if let Some(last) = self.log.all().last() {
            last.hash(&mut h);
        }
        q(&mut h, self.uptime, 1.0);
        // ambient motion (dot lights / pulse / logo float): 33ms
        // buckets, matching the background-layer cache quantization
        q(&mut h, self.time, 0.033);
        for s in self.scroll {
            q(&mut h, s, 0.5);
        }
        q(&mut h, self.search_scroll, 0.5);
        self.searching.hash(&mut h);
        self.query.hash(&mut h);
        self.sni_edit.hash(&mut h);
        self.editing.hash(&mut h);
        self.expand_sni.hash(&mut h);
        self.expand_ca.hash(&mut h);
        q(&mut h, self.sni_anim, 0.01);
        q(&mut h, self.ca_anim, 0.01);
        q(&mut h, self.entrance_ms.min(2600.0), 8.0);
        q(&mut h, self.page_ms.min(2000.0), 8.0);
        q(&mut h, self.accent_mix, 0.01);
        q(&mut h, self.marquee_x, 1.0);
        q(&mut h, self.logo_spin_ms.min(1600.0), 16.0);
        for g in self.icon_gesture_ms {
            q(&mut h, g.min(1400.0), 16.0);
        }
        for s in [
            &self.pill, &self.lift_h, &self.lift_v, &self.bar_press,
            &self.shift_x, &self.shift_y, &self.compact,
            &self.toggle_pos, &self.toggle_press,
        ] {
            q(&mut h, s.x, 0.002);
        }
        q(&mut h, self.stretch, 0.002);
        q(&mut h, self.press_ms.min(400.0), 8.0);
        self.press.is_some().hash(&mut h);
        q(&mut h, self.touch_glow.0, 4.0);
        q(&mut h, self.touch_glow.1, 4.0);
        q(&mut h, self.touch_glow.2, 0.03);
        match &self.toast {
            Some((msg, _)) => msg.hash(&mut h),
            None => 0u8.hash(&mut h),
        }
        h.finish()
    }

    /// Main scene layer: background + current page + pinned bar +
    /// navbar + toast. No wave composite, no search overlay, no
    /// Telegram card (those are GPU effects/layers over this).
    /// With `navbar_only_hits`, page hit rects are dropped (mid-wave
    /// the page is clipped/scaled; only the bar stays live, exactly
    /// as in the software `draw`).
    pub fn draw_gpu_main(&mut self, cv: &mut Canvas, navbar_only_hits: bool) {
        let p = self.palette();
        let dh = cv.dh();
        self.draw_dh = dh;
        self.hits.clear();
        let hero = self.tab == Tab::About;
        self.draw_bg(cv, &p, dh, hero, BgBlit::Full);
        let end = self.draw_page(cv, &p, self.tab, false);
        self.content_h[self.tab as usize] = end + 110.0;
        if navbar_only_hits {
            self.hits.clear();
        }
        let title = if self.tab == Tab::Home {
            "ZED"
        } else {
            TABS[self.tab as usize].1
        };
        self.pinned_bar(cv, &p, title, false);
        if navbar_only_hits {
            // pinned_bar may register a back hit; mid-wave only the
            // navbar segments are live.
            self.hits.retain(|(_, hit)| matches!(hit, Hit::Tab(_)));
        }
        self.draw_navbar(cv, &p, dh);
        if let Some((msg, _)) = &self.toast {
            let w = cv.text_width(msg, 13.0, Weight::Medium, 0.0) + 32.0;
            let rect = Rect::new(180.0 - w / 2.0, dh - 140.0, w, 40.0);
            cv.rrect(rect, 20.0, if p.dark { Color::rgb(38, 38, 43) } else { Color::rgb(17, 17, 20) });
            cv.text_centered(msg, 180.0, rect.cy() + 13.0 * 0.36, 13.0, Weight::Medium, Color::rgb(245, 245, 247), 0.0);
        }
    }

    /// TabReveal old-page layer: background + previous page with its
    /// cascade clock preserved, no pinned bar / navbar (matching the
    /// software snapshot). Rasterised once per wave; the shader does
    /// push + blur + scale + fade per frame. Hit rects untouched.
    pub fn draw_gpu_old(&mut self, cv: &mut Canvas) {
        let Some(prev) = self.prev_tab else { return };
        let p = self.palette();
        let dh = cv.dh();
        let saved_hits = std::mem::take(&mut self.hits);
        let (saved_ms, saved_base, saved_dy) =
            (self.page_ms, self.cascade_base, self.cascade_dy);
        self.page_ms = self.prev_page_ms + self.reveal_ms;
        self.cascade_base = self.prev_cascade_base;
        self.cascade_dy = self.prev_cascade_dy;
        self.draw_bg(cv, &p, dh, prev == Tab::About, BgBlit::Full);
        self.draw_page(cv, &p, prev, false);
        self.page_ms = saved_ms;
        self.cascade_base = saved_base;
        self.cascade_dy = saved_dy;
        self.hits = saved_hits;
    }

    /// Search scene layer at rest position; the GPU slides it over
    /// the dimmed main scene. Hit rects are the search page's.
    pub fn draw_gpu_search(&mut self, cv: &mut Canvas) {
        let p = self.palette();
        let dh = cv.dh();
        self.draw_dh = dh;
        self.hits.clear();
        self.ensure_bg(cv, &p, dh, false);
        self.draw_bg(cv, &p, dh, false, BgBlit::Full);
        self.draw_page(cv, &p, Tab::Settings, true);
        self.pinned_bar(cv, &p, "Search", true);
        self.draw_navbar(cv, &p, dh);
    }

    /// Telegram card layer on a transparent canvas (backdrop blur is
    /// a shader effect over the main scene). Hit rects become the
    /// card's (backdrop + two options), modal as in `draw`.
    pub fn draw_gpu_card(&mut self, cv: &mut Canvas) {
        let p = self.palette();
        let dh = cv.dh();
        self.draw_dh = dh;
        self.hits.clear();
        // Transparent, but with the bg rgb so glass/fill blending
        // inside the sheet resolves toward the page background.
        cv.clear(Color(p.bg.0, p.bg.1, p.bg.2, 0));
        self.draw_telegram_card(cv, &p, dh, false);
    }

    /// Card layer rasterised at rest (anim = 1) once and cached as a
    /// texture; the GPU applies the rise/scale/fade transform per
    /// frame. Hit rects are the resting rects, as in `draw`.
    pub fn draw_gpu_card_rest(&mut self, cv: &mut Canvas) {
        let saved = self.tg_anim;
        self.tg_anim = 1.0;
        self.draw_gpu_card(cv);
        self.tg_anim = saved;
    }

    /// Re-register the Telegram card's modal hit rects without
    /// rasterising (cached-texture frames where the main scene was
    /// redrawn underneath). Geometry mirrors `draw_telegram_card`.
    pub fn register_card_hits(&mut self, dh: f32) {
        self.hits.clear();
        self.hits.push((Rect::new(0.0, 0.0, 360.0, dh), Hit::TelegramBackdrop));
        let card_h = 252.0f32.min(dh - 120.0).max(190.0);
        let card_y = (dh - 96.0 - card_h).max(56.0);
        let row_h = 68.0;
        let rows_y = card_y + card_h - 16.0 - row_h * 2.0 - 8.0;
        for i in 0..TELEGRAM_OPTIONS.len() {
            let ry = rows_y + i as f32 * (row_h + 8.0);
            self.hits.push((
                Rect::new(PAGE_X + 12.0, ry, PAGE_W - 24.0, row_h),
                Hit::Telegram(i),
            ));
        }
    }

    /// Cache key for the Telegram card layer texture.
    pub fn card_key(&self) -> u64 {
        use std::collections::hash_map::DefaultHasher;
        let mut h = DefaultHasher::new();
        self.settings.dark.hash(&mut h);
        ((self.accent_mix / 0.01).round() as i64).hash(&mut h);
        self.press.is_some().hash(&mut h);
        ((self.press_ms.min(400.0) / 8.0).round() as i64).hash(&mut h);
        h.finish()
    }

    /// Cache key for the search scene layer texture (excludes the
    /// ambient clock and the slide progress, both GPU-side).
    pub fn search_key(&self) -> u64 {
        use std::collections::hash_map::DefaultHasher;
        let mut h = DefaultHasher::new();
        self.settings.dark.hash(&mut h);
        ((self.accent_mix / 0.01).round() as i64).hash(&mut h);
        self.query.hash(&mut h);
        ((self.search_scroll / 0.5).round() as i64).hash(&mut h);
        self.editing.hash(&mut h);
        self.sni_edit.hash(&mut h);
        // Caret blink phase: without it the cached search texture
        // never re-rasterises and the caret is frozen on/off.
        ((self.time % 1.0) < 0.55).hash(&mut h);
        ((self.sni_anim / 0.01).round() as i64).hash(&mut h);
        ((self.ca_anim / 0.01).round() as i64).hash(&mut h);
        self.ca_installed.hash(&mut h);
        self.press.is_some().hash(&mut h);
        ((self.press_ms.min(400.0) / 8.0).round() as i64).hash(&mut h);
        // navbar pill/spring state is part of the search scene
        for s in [&self.pill, &self.compact, &self.toggle_pos] {
            ((s.x / 0.002).round() as i64).hash(&mut h);
        }
        h.finish()
    }
}

/// TabReveal wave parameters shared by the software composite and
/// the GPU shader (single source of truth for the numbers).
#[derive(Clone, Copy, Debug)]
pub struct WaveInfo {
    pub t: f32,
    pub cx: f32,
    pub cy: f32,
    pub r: f32,
    pub s_new: f32,
    pub k_old: f32,
    pub force: f32,
    pub old_alpha: f32,
    pub blur_dp: f32,
}

// ------------------------------------------------------------ wide desktop layout (Windows v2)
//
// Same Hyper/ZED style, state, hits and actions as the phone UI;
// only the geometry changes: left sidebar navigation, wide
// multi-column content, hover states. Content is drawn in
// content coordinates (x: 0..content_w, y: 0..content_h) under a
// translate; hits are registered in screen coordinates.

impl App {
    fn w_scroll(&self) -> f32 {
        if let Some(s) = self.wide_scroll_override {
            s
        } else if self.searching {
            self.search_scroll
        } else {
            self.scroll[self.tab as usize]
        }
    }

    fn w_screen(&self, r: Rect) -> Rect {
        Rect::new(
            r.x + self.wide_cx + self.wide_dx,
            r.y + self.wide_head - self.w_scroll(),
            r.w,
            r.h,
        )
    }

    fn w_hit(&mut self, r: Rect, hit: Hit) {
        let s = self.w_screen(r);
        self.hits.push((s, hit));
    }

    fn w_hover(&self, r: Rect) -> bool {
        match self.hover {
            Some((x, y)) => self.w_screen(r).contains(x, y),
            None => false,
        }
    }

    fn w_culled(&self, y: f32, h: f32) -> bool {
        y + h < self.w_scroll() - 90.0 || y > self.w_scroll() + self.draw_dh + 90.0
    }

    fn w_card(&mut self, cv: &mut Canvas, p: &Palette, r: Rect) {
        if self.w_culled(r.y, r.h) {
            return;
        }
        cv.rrect(r, 18.0, p.card);
        cv.rrect_stroke(r, 18.0, 0.8, p.hairline);
    }

    fn w_label(&mut self, cv: &mut Canvas, p: &Palette, x: f32, y: f32, text: &str) -> f32 {
        if !self.w_culled(y, 40.0) {
            cv.rrect(Rect::new(x + 2.0, y + 16.0, 14.0, 2.0), 1.0, p.accent);
            cv.text(
                &text.to_uppercase(),
                x + 24.0,
                y + 11.0 + 11.5 * 0.93,
                11.5,
                Weight::Medium,
                p.text2,
                0.14,
            );
        }
        y + 40.0
    }

    /// Wide row inside a card at content rect (x, y, w).
    #[allow(clippy::too_many_arguments)]
    fn w_row(
        &mut self,
        cv: &mut Canvas,
        p: &Palette,
        x: f32,
        y: f32,
        w: f32,
        icon: Icon,
        title: &str,
        sub: &str,
        chevron: bool,
        hit: Option<Hit>,
        last: bool,
    ) -> f32 {
        let sub_w = w - 28.0 - 45.0 - if chevron { 28.0 } else { 0.0 };
        let h = self.row_h(cv, sub, sub_w).max(58.0);
        if self.w_culled(y, h) {
            return h;
        }
        let rect = Rect::new(x, y, w, h);
        if let Some(hit) = hit {
            self.w_hit(rect, hit);
            if self.w_hover(rect) {
                let inset = Rect::new(x + 6.0, y + 4.0, w - 12.0, h - 8.0);
                cv.rrect(inset, 13.0, p.chip);
            }
        }
        let chip = Rect::new(x + 14.0, y + (h - 34.0) / 2.0, 34.0, 34.0);
        cv.rrect(chip, 10.0, p.chip);
        cv.rrect_stroke(chip, 10.0, 0.7, p.hairline);
        draw_icon(cv, icon, chip.cx(), chip.cy(), 19.0, p.icon, None);
        let tx = x + 14.0 + 47.0;
        let lines = if sub.is_empty() {
            0
        } else {
            self.wrap_count(cv, sub, sub_w, 12.5, Weight::Regular)
        };
        let content_h = 20.5 + if sub.is_empty() { 0.0 } else { 1.0 + lines as f32 * 17.5 };
        let ty = y + (h - content_h) / 2.0;
        cv.text(title, tx, ty + 15.5 * 0.93, 15.5, Weight::Medium, p.fg, 0.0);
        if !sub.is_empty() {
            self.draw_wrapped(cv, sub, tx, ty + 21.5, sub_w, 12.5, Weight::Regular, p.text2, 17.5, 99);
        }
        if chevron {
            draw_icon(cv, Icon::Chevron, x + w - 24.0, y + h / 2.0, 20.0, p.text3, None);
        }
        if !last {
            cv.line(x + 61.0, y + h - 0.4, x + w - 14.0, y + h - 0.4, 0.8, p.hairline);
        }
        h
    }

    fn w_button(
        &mut self,
        cv: &mut Canvas,
        p: &Palette,
        rect: Rect,
        text: &str,
        primary: bool,
        hit: Hit,
        icon: Option<Icon>,
    ) {
        if self.w_culled(rect.y, rect.h) {
            return;
        }
        self.w_hit(rect, hit);
        let hover = self.w_hover(rect);
        let fg = if primary { p.accent_fg } else { p.fg };
        if primary {
            cv.rrect(rect, rect.h / 2.0, p.accent);
            if hover {
                cv.rrect(rect, rect.h / 2.0, Color::rgb(255, 255, 255).alpha(0.10));
            }
        } else {
            cv.rrect(rect, rect.h / 2.0, if hover { p.chip } else { p.card });
            cv.rrect_stroke(rect, rect.h / 2.0, 0.8, p.btn_stroke);
        }
        let tw = cv.text_width(text, 15.0, Weight::SemiBold, 0.0);
        let group = tw + if icon.is_some() { 26.0 } else { 0.0 };
        let gx = rect.cx() - group / 2.0;
        if let Some(icon) = icon {
            draw_icon(cv, icon, gx + 9.0, rect.cy(), 18.0, fg, None);
        }
        cv.text(
            text,
            gx + if icon.is_some() { 26.0 } else { 0.0 },
            rect.cy() + 15.0 * 0.36,
            15.0,
            Weight::SemiBold,
            fg,
            0.0,
        );
    }

    fn w_toggle(&mut self, cv: &mut Canvas, p: &Palette, cx: f32, cy: f32, pos: f32) {
        let track = Rect::new(cx - 25.0, cy - 15.0, 50.0, 30.0);
        let t = clamp01(pos);
        cv.rrect(track, 15.0, p.track.lerp(p.accent, t));
        let kx = lerp(track.x + 15.0, track.x + track.w - 15.0, pos);
        let knob = Rect::new(kx - 12.5, cy - 12.5, 25.0, 25.0);
        cv.rrect(knob, 12.5, Color::rgb(255, 255, 255));
        cv.rrect_stroke(knob, 12.5, 0.6, Color::rgba(0, 0, 0, 40));
    }

    fn w_field(
        &mut self,
        cv: &mut Canvas,
        p: &Palette,
        rect: Rect,
        shown: &str,
        placeholder: bool,
        editing: bool,
        hit: Hit,
    ) {
        self.w_hit(rect, hit);
        cv.rrect(rect, 12.0, p.bg);
        cv.rrect_stroke(
            rect,
            12.0,
            0.8,
            if editing { p.accent } else { p.hairline },
        );
        let col = if placeholder { p.text3 } else { p.fg };
        let inner_w = rect.w - 24.0;
        let tw = cv.text_width(shown, 14.0, Weight::Regular, 0.0);
        let shift = (tw - inner_w).max(0.0);
        cv.push_clip_rrect(rect, 12.0);
        cv.text(shown, rect.x + 12.0 - shift, rect.cy() + 14.0 * 0.36, 14.0, Weight::Regular, col, 0.0);
        if editing && (self.time % 1.0) < 0.55 {
            let caret_x = if placeholder {
                rect.x + 13.0
            } else {
                rect.x + 13.0 + tw - shift
            };
            cv.line(caret_x, rect.cy() - 8.0, caret_x, rect.cy() + 8.0, 1.4, p.accent);
        }
        cv.pop_clip();
    }

    // ---- wide sections (x, y, w in content coords) ----

    fn w_section_appearance(&mut self, cv: &mut Canvas, p: &Palette, x: f32, y: f32, w: f32) -> f32 {
        let mut y = self.w_label(cv, p, x, y, "Appearance");
        let card_h = 4.0 + 58.0 * 3.0;
        self.w_card(cv, p, Rect::new(x, y, w, card_h));
        // dark theme toggle row
        let rect = Rect::new(x, y + 2.0, w, 58.0);
        self.w_hit(rect, Hit::ToggleTheme);
        if self.w_hover(rect) {
            cv.rrect(Rect::new(x + 6.0, y + 6.0, w - 12.0, 50.0), 13.0, p.chip);
        }
        let chip = Rect::new(x + 14.0, y + 2.0 + 12.0, 34.0, 34.0);
        cv.rrect(chip, 10.0, p.chip);
        cv.rrect_stroke(chip, 10.0, 0.7, p.hairline);
        draw_icon(cv, Icon::Appearance, chip.cx(), chip.cy(), 19.0, p.icon, None);
        cv.text("Dark theme", x + 61.0, y + 2.0 + 12.0 + 15.5 * 0.93, 15.5, Weight::Medium, p.fg, 0.0);
        cv.text(
            if self.settings.dark { "Dark" } else { "Light" },
            x + 61.0,
            y + 2.0 + 12.0 + 21.5 + 12.5 * 0.93,
            12.5,
            Weight::Regular,
            p.text2,
            0.0,
        );
        self.w_toggle(cv, p, x + w - 14.0 - 31.0, y + 2.0 + 29.0, self.toggle_pos.x);
        cv.line(x + 61.0, y + 59.6, x + w - 14.0, y + 59.6, 0.8, p.hairline);
        // accent rows
        let mut ry = y + 2.0 + 58.0;
        for (i, accent) in [Accent::Coral, Accent::IconBlue].into_iter().enumerate() {
            let selected = self.settings.accent == accent;
            let (name, sub, swatch, on_swatch) = match accent {
                Accent::Coral => ("Coral", "#FF5F45 · original accent", ACCENT_CORAL, Color::rgb(0, 0, 0)),
                Accent::IconBlue => ("Icon Blue", "#0B50CE · model 33 icon", ACCENT_ICON_BLUE, Color::rgb(255, 255, 255)),
            };
            let rect = Rect::new(x, ry, w, 58.0);
            self.w_hit(rect, Hit::Accent(accent));
            if selected {
                let inset = Rect::new(x + 8.0, ry + 4.0, w - 16.0, 50.0);
                cv.rrect(inset, 14.0, p.accent_soft);
                cv.rrect_stroke(inset, 14.0, 0.8, p.accent.alpha(0.35));
            } else if self.w_hover(rect) {
                cv.rrect(Rect::new(x + 6.0, ry + 4.0, w - 12.0, 50.0), 13.0, p.chip);
            }
            cv.circle(x + 31.0, ry + 29.0, 16.0, swatch);
            cv.ring(x + 31.0, ry + 29.0, 16.0, 0.8, p.hairline);
            cv.text(name, x + 61.0, ry + 12.0 + 15.5 * 0.93, 15.5, Weight::Medium, p.fg, 0.0);
            cv.text(sub, x + 61.0, ry + 12.0 + 21.5 + 12.5 * 0.93, 12.5, Weight::Regular, p.text2, 0.0);
            let ccx = x + w - 26.0;
            if selected {
                cv.circle(ccx, ry + 29.0, 12.0, swatch);
                cv.line(ccx - 5.5, ry + 29.5, ccx - 1.8, ry + 33.2, 2.2, on_swatch);
                cv.line(ccx - 1.8, ry + 33.2, ccx + 5.8, ry + 24.8, 2.2, on_swatch);
            } else {
                cv.ring(ccx, ry + 29.0, 11.5, 1.2, p.text3.alpha(0.6));
            }
            if i == 0 {
                cv.line(x + 61.0, ry + 57.6, x + w - 14.0, ry + 57.6, 0.8, p.hairline);
            }
            ry += 58.0;
        }
        y + card_h
    }

    fn w_section_desktop(&mut self, cv: &mut Canvas, p: &Palette, x: f32, y: f32, w: f32) -> f32 {
        let mut y = self.w_label(cv, p, x, y, "Desktop");
        let card_h = 4.0 + 58.0 + 82.0 + 58.0;
        self.w_card(cv, p, Rect::new(x, y, w, card_h));
        let rect = Rect::new(x, y + 2.0, w, 58.0);
        self.w_hit(rect, Hit::ToggleSysproxy);
        if self.w_hover(rect) {
            cv.rrect(Rect::new(x + 6.0, y + 6.0, w - 12.0, 50.0), 13.0, p.chip);
        }
        let chip = Rect::new(x + 14.0, y + 14.0, 34.0, 34.0);
        cv.rrect(chip, 10.0, p.chip);
        cv.rrect_stroke(chip, 10.0, 0.7, p.hairline);
        draw_icon(cv, Icon::Apps, chip.cx(), chip.cy(), 19.0, p.icon, None);
        cv.text("System proxy", x + 61.0, y + 14.0 + 15.5 * 0.93, 15.5, Weight::Medium, p.fg, 0.0);
        cv.text(
            if self.sysproxy { "On while ZED is running" } else { "Set app proxy by hand" },
            x + 61.0,
            y + 14.0 + 21.5 + 12.5 * 0.93,
            12.5,
            Weight::Regular,
            p.text2,
            0.0,
        );
        self.w_toggle(cv, p, x + w - 45.0, y + 31.0, self.sysproxy_pos.x);
        cv.line(x + 61.0, y + 59.6, x + w - 14.0, y + 59.6, 0.8, p.hairline);
        // port field + save
        let fy = y + 60.0 + 26.0;
        cv.text("Proxy port", x + 14.0, fy - 8.0, 11.5, Weight::Medium, p.text2, 0.0);
        let field = Rect::new(x + 14.0, fy, w - 28.0 - 118.0, 40.0);
        let shown = if self.port_edit.is_empty() { "8080".to_string() } else { self.port_edit.clone() };
        self.w_field(cv, p, field, &shown, self.port_edit.is_empty(), self.editing_port, Hit::PortField);
        self.w_button(
            cv,
            p,
            Rect::new(x + w - 14.0 - 108.0, fy, 108.0, 40.0),
            "Save port",
            true,
            Hit::SavePort,
            Some(Icon::SaveCheck),
        );
        let ry = y + 60.0 + 82.0;
        cv.line(x + 61.0, ry - 0.4, x + w - 14.0, ry - 0.4, 0.8, p.hairline);
        let addr = format!("127.0.0.1:{}", self.port);
        self.w_row(cv, p, x, ry + 2.0, w, Icon::Route, "Proxy address", &addr, false, None, true);
        y + card_h
    }

    fn w_section_sni(&mut self, cv: &mut Canvas, p: &Palette, x: f32, y: f32, w: f32) -> f32 {
        let mut y = self.w_label(cv, p, x, y, "SNI shield");
        let desc = "Fallback SNI, used only when the real site name is blocked; the site itself still answers. Changing it takes effect on the next Start.";
        let desc_lines = self.wrap_count(cv, desc, w - 28.0, 12.5, Weight::Regular) as f32;
        let card_h = 16.0 + 24.0 + desc_lines * 18.6 + 14.0 + 42.0 + 12.0 + 46.0 + 16.0;
        self.w_card(cv, p, Rect::new(x, y, w, card_h));
        let chip = Rect::new(x + 14.0, y + 14.0, 34.0, 34.0);
        cv.rrect(chip, 10.0, p.chip);
        cv.rrect_stroke(chip, 10.0, 0.7, p.hairline);
        draw_icon(cv, Icon::SniShield, chip.cx(), chip.cy(), 19.0, p.icon, None);
        cv.text("Fallback SNI", x + 61.0, y + 14.0 + 15.5 * 0.93, 15.5, Weight::Medium, p.fg, 0.0);
        cv.text(&self.settings.sni.clone(), x + 61.0, y + 14.0 + 21.5 + 12.5 * 0.93, 12.5, Weight::Regular, p.text2, 0.0);
        let dy = y + 16.0 + 24.0 + 22.0;
        self.draw_wrapped(cv, desc, x + 14.0, dy, w - 28.0, 12.5, Weight::Regular, p.text2, 18.6, 99);
        let fy = dy + desc_lines * 18.6 + 14.0;
        let field = Rect::new(x + 14.0, fy, w - 28.0, 42.0);
        let shown = if self.sni_edit.is_empty() { "google.com".to_string() } else { self.sni_edit.clone() };
        self.sni_field_rect = Some(self.w_screen(field));
        self.w_field(cv, p, field, &shown, self.sni_edit.is_empty(), self.editing, Hit::SniField);
        let by = fy + 42.0 + 12.0;
        let bw = (w - 28.0 - 10.0) / 2.0;
        self.w_button(cv, p, Rect::new(x + 14.0, by, bw, 46.0), "Save SNI", true, Hit::SaveSni, Some(Icon::SaveCheck));
        self.w_button(cv, p, Rect::new(x + 14.0 + bw + 10.0, by, bw, 46.0), "Reset", false, Hit::ResetSni, Some(Icon::Undo));
        y + card_h
    }

    fn w_section_ca(&mut self, cv: &mut Canvas, p: &Palette, x: f32, y: f32, w: f32) -> f32 {
        let mut y = self.w_label(cv, p, x, y, "Certificate");
        let desc = "ZED decrypts port 443 locally with its own CA so the real SNI can be hidden when it is blocked. Browsers such as Chrome trust a user-installed CA; apps that refuse it are detected and tunnelled untouched.";
        let desc_lines = self.wrap_count(cv, desc, w - 28.0, 12.5, Weight::Regular) as f32;
        let card_h = 16.0 + 24.0 + 22.0 + desc_lines * 18.6 + 14.0 + 46.0 + 16.0;
        self.w_card(cv, p, Rect::new(x, y, w, card_h));
        let chip = Rect::new(x + 14.0, y + 14.0, 34.0, 34.0);
        cv.rrect(chip, 10.0, p.chip);
        cv.rrect_stroke(chip, 10.0, 0.7, p.hairline);
        draw_icon(cv, Icon::Certificate, chip.cx(), chip.cy(), 19.0, p.icon, None);
        cv.text("Certificate", x + 61.0, y + 14.0 + 15.5 * 0.93, 15.5, Weight::Medium, p.fg, 0.0);
        cv.text(self.ca_text(), x + 61.0, y + 14.0 + 21.5 + 12.5 * 0.93, 12.5, Weight::Regular, p.text2, 0.0);
        let dy = y + 16.0 + 24.0 + 22.0;
        self.draw_wrapped(cv, desc, x + 14.0, dy, w - 28.0, 12.5, Weight::Regular, p.text2, 18.6, 99);
        let by = dy + desc_lines * 18.6 + 14.0;
        self.w_button(
            cv,
            p,
            Rect::new(x + 14.0, by, w - 28.0, 46.0),
            "Install certificate",
            true,
            Hit::InstallCa,
            Some(Icon::InstallCert),
        );
        y + card_h
    }

    fn w_info_card(
        &mut self,
        cv: &mut Canvas,
        p: &Palette,
        x: f32,
        y: f32,
        w: f32,
        rows: &[(Icon, &str, &str, Option<Hit>, bool)],
    ) -> f32 {
        let heights: Vec<f32> = rows
            .iter()
            .map(|r| self.row_h(cv, r.2, w - 75.0 - if r.4 { 28.0 } else { 0.0 }).max(58.0))
            .collect();
        let card_h = 4.0 + heights.iter().sum::<f32>();
        self.w_card(cv, p, Rect::new(x, y, w, card_h));
        let mut ry = y + 2.0;
        for (i, (icon, title, sub, hit, chev)) in rows.iter().enumerate() {
            ry += self.w_row(cv, p, x, ry, w, *icon, title, sub, *chev, *hit, i == rows.len() - 1);
        }
        y + card_h
    }

    // ---- wide pages ----

    fn w_home(&mut self, cv: &mut Canvas, p: &Palette, cw: f32) -> f32 {
        let mut y = 6.0;
        // hero status card
        let hero_h = 132.0;
        self.w_card(cv, p, Rect::new(0.0, y, cw, hero_h));
        let (status, dot_color) = self.status_text(p);
        let phase = (self.time % 1.6) / 1.6;
        let t = 1.0 - (1.0 - phase) * (1.0 - phase);
        cv.circle(38.0, y + 44.0, 7.0 * (1.0 + 1.4 * t), dot_color.alpha(0.51 * (1.0 - t)));
        cv.circle(38.0, y + 44.0, 7.0, dot_color);
        let status_shown = ellipsize(cv, &status, cw - 340.0, 22.0, Weight::Bold, 0.0).into_owned();
        cv.text(&status_shown, 58.0, y + 44.0 + 22.0 * 0.36, 22.0, Weight::Bold, p.fg, 0.0);
        cv.text(
            "Local proxy with DoH resolution and an SNI shield.",
            58.0,
            y + 76.0,
            13.5,
            Weight::Regular,
            p.text2,
            0.0,
        );
        let meta = format!(
            "SNI {}  ·  Uptime {}  ·  127.0.0.1:{}",
            self.settings.sni,
            format_uptime(self.uptime as u64),
            self.port
        );
        cv.text(&meta, 58.0, y + 102.0, 12.5, Weight::Mono, p.text3, 0.0);
        let (label, btn_icon) = match self.conn {
            Conn::Running if self.pending_stop => ("Stopping…", None),
            Conn::Running => ("Stop", Some(Icon::Stop)),
            Conn::Starting => ("Connecting…", None),
            Conn::Idle => ("Start", Some(Icon::Play)),
        };
        self.w_button(
            cv,
            p,
            Rect::new(cw - 24.0 - 210.0, y + (hero_h - 54.0) / 2.0, 210.0, 54.0),
            label,
            true,
            Hit::Connect,
            btn_icon,
        );
        y += hero_h;

        y = self.w_label(cv, p, 0.0, y + 8.0, "Connection");
        let rows: [(Icon, &str, Cow<str>, Option<Hit>); 6] = [
            (Icon::ShieldCheck, "Status", status, None),
            (Icon::SniShield, "SNI shield host", Cow::Owned(self.settings.sni.clone()), Some(Hit::HomeSni)),
            (Icon::Certificate, "Certificate", Cow::Borrowed(self.ca_text()), None),
            (Icon::Uptime, "Uptime", Cow::Owned(format_uptime(self.uptime as u64)), None),
            (Icon::Route, "Mode", Cow::Borrowed("Local proxy · DoH · SNI shield"), None),
            (
                Icon::Apps,
                "System proxy",
                Cow::Owned(if self.sysproxy {
                    format!("On · 127.0.0.1:{}", self.port)
                } else {
                    "Off · set app proxy by hand".to_string()
                }),
                None,
            ),
        ];
        let gap = 16.0;
        let col_w = (cw - gap) / 2.0;
        let tile_h = 92.0;
        for (i, (icon, title, sub, hit)) in rows.iter().enumerate() {
            let tx = (i % 2) as f32 * (col_w + gap);
            let ty = y + (i / 2) as f32 * (tile_h + gap);
            let rect = Rect::new(tx, ty, col_w, tile_h);
            self.w_card(cv, p, rect);
            if let Some(hit) = hit {
                self.w_hit(rect, *hit);
                if self.w_hover(rect) {
                    cv.rrect(Rect::new(tx + 6.0, ty + 6.0, col_w - 12.0, tile_h - 12.0), 14.0, p.chip);
                }
            }
            let chip = Rect::new(tx + 16.0, ty + 16.0, 38.0, 38.0);
            cv.rrect(chip, 11.0, p.chip);
            cv.rrect_stroke(chip, 11.0, 0.7, p.hairline);
            draw_icon(cv, *icon, chip.cx(), chip.cy(), 21.0, p.icon, None);
            cv.text(title, tx + 66.0, ty + 22.0 + 15.5 * 0.93, 15.5, Weight::Medium, p.fg, 0.0);
            let sub_shown = ellipsize(cv, sub, col_w - 66.0 - 16.0, 12.5, Weight::Regular, 0.0).into_owned();
            cv.text(&sub_shown, tx + 66.0, ty + 22.0 + 21.5 + 12.5 * 0.93, 12.5, Weight::Regular, p.text2, 0.0);
        }
        y += 3.0 * tile_h + 2.0 * gap;

        y = self.w_label(cv, p, 0.0, y + 8.0, "Actions");
        let actions: [(Icon, &str, &str, Hit); 3] = [
            (Icon::Terminal, "Log", "Live output from the ZED core", Hit::GoLog),
            (Icon::Gear, "Settings", "Fallback SNI and the certificate", Hit::GoSettings),
            (Icon::InstallCert, "Install certificate", "Needed so browsers trust ZED for HTTPS", Hit::InstallCa),
        ];
        let aw = (cw - 2.0 * gap) / 3.0;
        let ah = 104.0;
        for (i, (icon, title, sub, hit)) in actions.iter().enumerate() {
            let tx = i as f32 * (aw + gap);
            let rect = Rect::new(tx, y, aw, ah);
            self.w_card(cv, p, rect);
            self.w_hit(rect, *hit);
            if self.w_hover(rect) {
                cv.rrect(Rect::new(tx + 6.0, y + 6.0, aw - 12.0, ah - 12.0), 14.0, p.chip);
            }
            let chip = Rect::new(tx + 16.0, y + 16.0, 38.0, 38.0);
            cv.rrect(chip, 11.0, p.accent_soft);
            cv.rrect_stroke(chip, 11.0, 0.7, p.accent.alpha(0.35));
            draw_icon(cv, *icon, chip.cx(), chip.cy(), 21.0, p.accent, None);
            draw_icon(cv, Icon::Chevron, tx + aw - 22.0, y + 35.0, 20.0, p.text3, None);
            cv.text(title, tx + 16.0, y + 66.0, 15.5, Weight::Medium, p.fg, 0.0);
            let sub_shown = ellipsize(cv, sub, aw - 32.0, 12.5, Weight::Regular, 0.0).into_owned();
            cv.text(&sub_shown, tx + 16.0, y + 88.0, 12.5, Weight::Regular, p.text2, 0.0);
        }
        y += ah;

        y = self.w_label(cv, p, 0.0, y + 8.0, "Activity");
        let act_count = self.log.recent(6).len();
        let act_lines: usize = if act_count == 0 {
            1
        } else {
            self.log
                .recent(6)
                .iter()
                .map(|l| self.wrap_count(cv, l, cw - 32.0, 11.5, Weight::Mono))
                .sum()
        };
        let act_h = 14.0 + act_lines as f32 * 17.0 + 14.0;
        self.w_card(cv, p, Rect::new(0.0, y, cw, act_h));
        if !self.w_culled(y, act_h) {
            let mut ly = y + 14.0;
            if act_count == 0 {
                cv.text("No activity yet.", 16.0, ly + 11.5 * 0.93, 11.5, Weight::Mono, p.text2, 0.0);
            } else {
                for i in 0..act_count {
                    let lines = {
                        let line = &self.log.recent(6)[i];
                        self.wrapped(cv, line, cw - 32.0, 11.5, Weight::Mono)
                    };
                    ly += draw_lines(cv, &lines, 16.0, ly, cw - 32.0, 11.5, Weight::Mono, p.text2, 17.0, 99);
                }
            }
        }
        y += act_h;

        // warning
        let warn = "ZED runs on this computer: no server, no account, and your public IP does not change. When a site name is blocked, ZED hides it behind the SNI shield host.";
        let wl = self.wrap_count(cv, warn, cw - 32.0 - 34.0, 13.0, Weight::Regular) as f32;
        let wh = 14.0 + wl * 18.3 + 14.0;
        let wy = y + 16.0;
        self.w_card(cv, p, Rect::new(0.0, wy, cw, wh));
        if !self.w_culled(wy, wh) {
            cv.rrect_stroke(Rect::new(0.0, wy, cw, wh), 18.0, 0.8, p.accent.alpha(0.3));
            draw_icon(cv, Icon::Warning, 26.0, wy + 24.0, 20.0, p.accent, None);
            self.draw_wrapped(cv, warn, 48.0, wy + 14.0, cw - 32.0 - 34.0, 13.0, Weight::Regular, p.text2, 18.3, 99);
        }
        wy + wh
    }

    fn w_log(&mut self, cv: &mut Canvas, p: &Palette, cw: f32) -> f32 {
        let mut y = 6.0;
        y = self.w_label(cv, p, 0.0, y, "Core log");
        let log_count = self.log.all().len();
        let n_lines: usize = if log_count == 0 {
            1
        } else {
            self.log
                .all()
                .iter()
                .map(|l| self.wrap_count(cv, l, cw - 36.0, 12.0, Weight::Mono))
                .sum()
        };
        let card_h = (16.0 + n_lines as f32 * 17.5 + 16.0).max(self.draw_dh - self.wide_head - y - 30.0);
        self.w_card(cv, p, Rect::new(0.0, y, cw, card_h));
        let mut ly = y + 16.0;
        if log_count == 0 {
            cv.text(
                "No log yet. Press Start and ZED will write here.",
                18.0,
                ly + 12.0 * 0.93,
                12.0,
                Weight::Mono,
                p.text2,
                0.0,
            );
        } else {
            for i in 0..log_count {
                let lines = {
                    let line = &self.log.all()[i];
                    self.wrapped(cv, line, cw - 36.0, 12.0, Weight::Mono)
                };
                let lh = lines.len() as f32 * 17.5;
                if !self.w_culled(ly, lh) {
                    draw_lines(cv, &lines, 18.0, ly, cw - 36.0, 12.0, Weight::Mono, p.text2, 17.5, 99);
                }
                ly += lh;
                if ly - self.w_scroll() > self.draw_dh + 90.0 {
                    break;
                }
            }
        }
        y + card_h
    }

    fn w_settings(&mut self, cv: &mut Canvas, p: &Palette, cw: f32) -> f32 {
        let mut y = 6.0;
        // search entry
        let fh = 62.0;
        self.w_card(cv, p, Rect::new(0.0, y, cw, fh));
        self.w_row(
            cv,
            p,
            0.0,
            y + 2.0,
            cw,
            Icon::FindSetting,
            "Find a setting",
            "Every ZED setting in one place",
            true,
            Some(Hit::FindSetting),
            true,
        );
        y += fh;
        let gap = 20.0;
        let col_w = (cw - gap) / 2.0;
        let left_end = {
            let mut ly = self.w_section_appearance(cv, p, 0.0, y + 8.0, col_w);
            ly = self.w_section_desktop(cv, p, 0.0, ly + 8.0, col_w);
            ly
        };
        let right_end = {
            let mut ry = self.w_section_sni(cv, p, col_w + gap, y + 8.0, col_w);
            ry = self.w_section_ca(cv, p, col_w + gap, ry + 8.0, col_w);
            ry
        };
        y = left_end.max(right_end);
        // help + how it works, two columns
        let help_y = self.w_label(cv, p, 0.0, y + 8.0, "Help");
        let help_end = self.w_info_card(
            cv,
            p,
            0.0,
            help_y,
            col_w,
            &[(
                Icon::Help,
                "Help",
                "1. Press Install certificate and confirm in Windows.\n2. Press Start; the system proxy is set for you.\n3. To change the SNI, stop first, then edit it in Settings.",
                None,
                false,
            )],
        );
        let how_y = self.w_label(cv, p, col_w + gap, y + 8.0, "How ZED works");
        let how_end = self.w_info_card(
            cv,
            p,
            col_w + gap,
            how_y,
            col_w,
            &[
                (Icon::Route, "Mode", "Local proxy · DoH resolution · SNI-shield fallback", None, false),
                (Icon::PublicIp, "Public IP", "Does not change — there is no server and no account", None, false),
                (Icon::Apps, "Apps", "Apps using the Windows system proxy go through ZED", None, false),
                (Icon::Gauge, "Limits", "UDP is not carried (QUIC falls back to TCP)", None, false),
            ],
        );
        help_end.max(how_end)
    }

    fn w_search(&mut self, cv: &mut Canvas, p: &Palette, cw: f32) -> f32 {
        let mut y = 6.0;
        let field = Rect::new(0.0, y, cw, 48.0);
        self.w_card(cv, p, field);
        self.w_hit(field, Hit::SearchField);
        draw_icon(cv, Icon::Search, 24.0, field.cy(), 19.0, p.text3, None);
        if self.query.is_empty() {
            cv.text("SNI, certificate, IP…", 44.0, field.cy() + 15.0 * 0.36, 15.0, Weight::Regular, p.text3, 0.0);
        } else {
            cv.text(&self.query.clone(), 44.0, field.cy() + 15.0 * 0.36, 15.0, Weight::Regular, p.fg, 0.0);
            if (self.time % 1.0) < 0.55 {
                let tw = cv.text_width(&self.query.clone(), 15.0, Weight::Regular, 0.0);
                cv.line(45.0 + tw, field.cy() - 9.0, 45.0 + tw, field.cy() + 9.0, 1.4, p.accent);
            }
        }
        y += 48.0 + 10.0;
        let q = self.query.trim().to_lowercase();
        let show = |words: &str| q.split_whitespace().all(|w| words.contains(w));
        let gap = 20.0;
        let col_w = (cw - gap) / 2.0;
        let mut left = y;
        let mut right = y;
        let mut any = false;
        if show("appearance theme dark light mode accent color coral blue") {
            left = self.w_section_appearance(cv, p, 0.0, left + 8.0, col_w);
            any = true;
        }
        if show("desktop system proxy port address windows") {
            left = self.w_section_desktop(cv, p, 0.0, left + 8.0, col_w);
            any = true;
        }
        if show("fallback sni shield host google blocked name") {
            right = self.w_section_sni(cv, p, col_w + gap, right + 8.0, col_w);
            any = true;
        }
        if show("certificate ca install https browser trust") {
            right = self.w_section_ca(cv, p, col_w + gap, right + 8.0, col_w);
            any = true;
        }
        if !any {
            let msg = if q.is_empty() {
                "Type to search every setting.".to_string()
            } else {
                format!("No setting matches “{q}”.")
            };
            self.w_card(cv, p, Rect::new(0.0, y + 8.0, cw, 56.0));
            cv.text(&msg, 18.0, y + 8.0 + 28.0 + 14.0 * 0.36, 14.0, Weight::Regular, p.text3, 0.0);
            return y + 64.0;
        }
        left.max(right)
    }

    fn w_about(&mut self, cv: &mut Canvas, p: &Palette, cw: f32) -> f32 {
        let gap = 20.0;
        let left_w = (cw * 0.42).min(430.0);
        let right_x = left_w + gap;
        let right_w = cw - right_x;
        // left hero card
        let hero_h = 430.0;
        self.w_card(cv, p, Rect::new(0.0, 6.0, left_w, hero_h));
        let float_y = -5.0 * (2.0 * std::f32::consts::PI * self.time / 5.2).cos();
        let logo_rect = Rect::new(left_w / 2.0 - 52.0, 44.0 + float_y, 104.0, 104.0);
        self.w_hit(logo_rect, Hit::Logo);
        let angle = self.logo_angle() % 360.0;
        if angle.abs() > 0.1 {
            let c = angle.to_radians().cos();
            cv.push_transform(0.0, 0.0, c, 1.0, left_w / 2.0, 96.0 + float_y, 1.0);
            draw_z_logo(cv, left_w / 2.0, 96.0 + float_y, 52.0);
            cv.pop_transform();
        } else {
            draw_z_logo(cv, left_w / 2.0, 96.0 + float_y, 52.0);
        }
        cv.text_centered("ZED", left_w / 2.0, 196.0, 46.0, Weight::Black, p.fg, -0.025);
        cv.text_centered("Local proxy · DoH · SNI shield", left_w / 2.0, 228.0, 14.0, Weight::Regular, p.text2, 0.0);
        let vw = cv.text_width("v2.1.2", 12.0, Weight::MonoBold, 0.0) + 20.0;
        let ver = Rect::new(left_w / 2.0 - vw / 2.0, 244.0, vw, 24.0);
        cv.rrect(ver, 12.0, p.accent_soft);
        cv.rrect_stroke(ver, 12.0, 0.8, p.accent.alpha(0.35));
        cv.text_centered("v2.1.2", left_w / 2.0, ver.cy() + 12.0 * 0.36, 12.0, Weight::MonoBold, p.accent, 0.0);
        // marquee inside hero
        let words = ["Local proxy", "DoH", "SNI shield", "Liquid glass"];
        let widths = [
            cv.text_width(words[0], 34.0, Weight::Black, -0.03),
            cv.text_width(words[1], 34.0, Weight::Black, -0.03),
            cv.text_width(words[2], 34.0, Weight::Black, -0.03),
            cv.text_width(words[3], 34.0, Weight::Black, -0.03),
        ];
        let period: f32 = widths.iter().map(|w| w + 40.0).sum();
        cv.push_clip_rect(Rect::new(2.0, 292.0, left_w - 4.0, 56.0));
        let mut x = -(self.marquee_x.rem_euclid(period));
        let baseline = 292.0 + 28.0 + 34.0 * 0.36;
        let mut rep = 0;
        while x < left_w && rep < 4 {
            for (i, w) in words.iter().enumerate() {
                if x + widths[i] > -40.0 && x < left_w + 40.0 {
                    if i % 2 == 0 {
                        cv.text(w, x, baseline, 34.0, Weight::Black, p.fg, -0.03);
                    } else {
                        cv.text_stroke(w, x, baseline, 34.0, Weight::Black, p.fg.alpha(0.5), -0.03);
                    }
                }
                x += widths[i] + 20.0;
                cv.polygon(
                    &[(x, 315.0), (x + 5.0, 320.0), (x, 325.0), (x - 5.0, 320.0)],
                    p.accent,
                );
                x += 20.0;
            }
            rep += 1;
        }
        cv.pop_clip();
        let warn = "No server, no account, and your public IP does not change. Browsers trust ZED's certificate; apps that refuse it connect directly, without the SNI shield.";
        self.draw_wrapped(cv, warn, 20.0, 362.0, left_w - 40.0, 12.5, Weight::Regular, p.text2, 18.0, 4);

        // right column cards
        let mut y = 6.0;
        y = self.w_label(cv, p, right_x, y, "About");
        y = self.w_info_card(
            cv,
            p,
            right_x,
            y,
            right_w,
            &[
                (Icon::Tag, "Version", "ZED 2.1.2", None, false),
                (Icon::Sparkle, "Interface", "Liquid-glass sidebar, dot network, springs and expandable settings rows.", None, false),
                (Icon::Cpu, "Engine", "Local HTTP/HTTPS proxy with DoH resolution and an SNI-shielding fallback.", None, false),
            ],
        );
        y = self.w_label(cv, p, right_x, y + 8.0, "Links");
        y = self.w_info_card(
            cv,
            p,
            right_x,
            y,
            right_w,
            &[
                (Icon::Person, "Author", "amirh00sain (amir shayanfar)", None, false),
                (Icon::Branch, "GitHub", "github.com/amirh00sain/zed", Some(Hit::Link(0)), true),
                (Icon::Plane, "Telegram", "@amirh00sain · @spider_vpn1", Some(Hit::TelegramCard), true),
                (Icon::Heart, "Support", "daramet.com/spiderpanel", Some(Hit::Link(2)), true),
            ],
        );
        y = self.w_label(cv, p, right_x, y + 8.0, "Credits");
        y = self.w_info_card(
            cv,
            p,
            right_x,
            y,
            right_w,
            &[
                (Icon::Lens, "Edge refraction", "Lens from Kyant0/AndroidLiquidGlass (Apache-2.0).", None, false),
                (Icon::Code, "Original interface", "HyperSpring by olilio3 (Apache-2.0): design and animation.", None, false),
            ],
        );
        y = self.w_label(cv, p, right_x, y + 8.0, "Settings");
        y = self.w_info_card(
            cv,
            p,
            right_x,
            y,
            right_w,
            &[(Icon::Undo, "Reset SNI", "Fallback SNI goes back to google.com", Some(Hit::ResetSni), true)],
        );
        (6.0 + hero_h).max(y)
    }

    fn w_dots(&self, cv: &mut Canvas, p: &Palette, vw: f32, vh: f32) {
        let base = if p.dark { Color::rgb(255, 255, 255) } else { Color::rgb(0, 0, 0) };
        let dim = 0x1A as f32 / 255.0;
        let t = self.time;
        let fade_in = (t / 1.6).min(1.0);
        let p1 = 2.0 * std::f32::consts::PI * t / 31.0;
        let lights = [
            (
                vw * (0.5 + 0.38 * p1.sin()),
                vh * (0.22 + 0.12 * (2.0 * p1 + 0.7).sin()),
                300.0,
                (0.30 + 0.10 * (2.0 * std::f32::consts::PI * t / 7.0).sin()) * fade_in,
            ),
            (
                vw * (0.5 + 0.42 * (1.3 * (2.0 * std::f32::consts::PI * t / 23.0)).cos()),
                vh * (0.68 + 0.16 * (2.0 * std::f32::consts::PI * t / 23.0).sin()),
                240.0,
                (0.20 + 0.08 * (2.0 * std::f32::consts::PI * t / 9.0 + 1.3).sin()) * fade_in,
            ),
        ];
        let mut y = 13.0;
        while y < vh + 13.0 {
            let mut x = 13.0;
            while x < vw + 13.0 {
                cv.circle(x, y, 0.9, base.alpha(dim));
                let mut lit = 0.0f32;
                for (lx, ly, lr, la) in lights {
                    let dx = x - lx;
                    let dy = y - ly;
                    let d2 = dx * dx + dy * dy;
                    if d2 < lr * lr {
                        let d = d2.sqrt() / lr;
                        let m = if d < 0.45 {
                            lerp(1.0, 0.4, d / 0.45)
                        } else {
                            lerp(0.4, 0.0, (d - 0.45) / 0.55)
                        };
                        lit = lit.max(la * m);
                    }
                }
                if lit > 0.02 {
                    cv.circle(x, y, 1.7, p.accent.alpha(lit.min(1.0)));
                }
                x += 26.0;
            }
            y += 26.0;
        }
    }

    /// Wide cascade slot: alpha + 22dp rise, POWER4_OUT 760ms,
    /// delay = cascade_base + slot*55 (pinned/title/subtitle/content
    /// stagger of the original; content reveals as ONE child).
    fn w_cascade(&self, slot: f32) -> (f32, f32) {
        if !self.entrance_done {
            return (1.0, 0.0);
        }
        let delay = self.cascade_base + slot * 55.0;
        let e = power4_out(clamp01((self.page_ms - delay) / 760.0));
        (e.max(0.001), self.cascade_dy * (1.0 - e))
    }

    /// Wide main-area content (clipped right of sidebar, below the
    /// header), cascade-transformed. Returns content end y.
    fn w_draw_content(
        &mut self,
        cv: &mut Canvas,
        p: &Palette,
        tab: Tab,
        side: f32,
        cx: f32,
        cw: f32,
        head_h: f32,
        vw: f32,
        vh: f32,
    ) -> f32 {
        let (alpha, dy) = self.w_cascade(3.0);
        self.wide_dx = 0.0;
        cv.push_clip_rect(Rect::new(side, head_h, vw - side, vh - head_h));
        cv.push_transform(cx, head_h - self.w_scroll() + dy, 1.0, 1.0, 0.0, 0.0, alpha);
        let end = if self.searching && tab == self.tab {
            self.w_search(cv, p, cw)
        } else {
            match tab {
                Tab::Home => self.w_home(cv, p, cw),
                Tab::Log => self.w_log(cv, p, cw),
                Tab::Settings => self.w_settings(cv, p, cw),
                Tab::About => self.w_about(cv, p, cw),
            }
        };
        cv.pop_transform();
        cv.pop_clip();
        end
    }

    /// Wide fixed header (title/subtitle cascade slots 1/2, search
    /// back button, Log Copy/Clear). `live` registers hit rects.
    fn w_draw_header(
        &mut self,
        cv: &mut Canvas,
        p: &Palette,
        tab: Tab,
        cx: f32,
        vw: f32,
        live: bool,
    ) {
        let pad = 36.0;
        let searching = self.searching && tab == self.tab;
        let (title, subtitle) = if searching {
            ("Search", "Every ZED setting in one place")
        } else {
            match tab {
                Tab::Home => ("Home", "Local proxy · DoH · SNI shield"),
                Tab::Log => ("Log", "Live output from the ZED core, exactly as it writes it."),
                Tab::Settings => ("Settings", "ZED's real settings."),
                Tab::About => ("About", "ZED 2.1.2 · local proxy, no server, no account"),
            }
        };
        let (a1, dy1) = self.w_cascade(1.0);
        let (a2, dy2) = self.w_cascade(2.0);
        let mut tx = cx;
        if searching {
            let btn = Rect::new(cx, 30.0, 44.0, 44.0);
            if live {
                self.hits.push((btn, Hit::BackSearch));
            }
            if self.hover.map(|(hx, hy)| btn.contains(hx, hy)).unwrap_or(false) {
                cv.rrect(btn, 14.0, p.chip);
            }
            draw_icon(cv, Icon::Back, btn.cx(), btn.cy(), 24.0, p.fg, None);
            tx = cx + 56.0;
        }
        cv.push_transform(0.0, dy1, 1.0, 1.0, 0.0, 0.0, a1);
        cv.text(title, tx, 34.0 + 30.0 * 0.93, 30.0, Weight::Bold, p.fg, -0.02);
        cv.pop_transform();
        cv.push_transform(0.0, dy2, 1.0, 1.0, 0.0, 0.0, a2);
        cv.text(subtitle, tx + 2.0, 74.0 + 13.5 * 0.93, 13.5, Weight::Regular, p.text2, 0.0);
        cv.pop_transform();
        if tab == Tab::Log && !searching {
            // Copy / Clear in header right
            let bw = 118.0;
            let by = 32.0;
            for (i, (label, hit, icon)) in [
                ("Copy", Hit::CopyLog, Icon::Copy),
                ("Clear", Hit::ClearLog, Icon::Trash),
            ]
            .into_iter()
            .enumerate()
            {
                let rect = Rect::new(vw - pad - bw - i as f32 * (bw + 10.0), by, bw, 44.0);
                if live {
                    self.hits.push((rect, hit));
                }
                let hover = self.hover.map(|(hx, hy)| rect.contains(hx, hy)).unwrap_or(false);
                cv.rrect(rect, 22.0, if hover { p.chip } else { p.card });
                cv.rrect_stroke(rect, 22.0, 0.8, p.btn_stroke);
                let tw = cv.text_width(label, 15.0, Weight::SemiBold, 0.0);
                let gx = rect.cx() - (tw + 26.0) / 2.0;
                draw_icon(cv, icon, gx + 9.0, rect.cy(), 18.0, p.fg, None);
                cv.text(label, gx + 26.0, rect.cy() + 15.0 * 0.36, 15.0, Weight::SemiBold, p.fg, 0.0);
            }
        }
    }

    /// Wide sidebar: glass panel, model-33 logo, nav with spring
    /// selected pill + icon gestures + hover glow + press sink,
    /// status card and Start/Stop. Drawn over the TabReveal wave
    /// (the sidebar stays; only the main area reveals).
    fn w_draw_sidebar(&mut self, cv: &mut Canvas, p: &Palette, side: f32, vh: f32) {
        let rise = if !self.entrance_done {
            let s = spring_prog(0.6, 0.7, self.entrance_ms / 1000.0);
            (1.0 - s) * -40.0
        } else {
            0.0
        };
        cv.push_transform(rise, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0);
        let panel = Rect::new(0.0, 0.0, side, vh);
        // glass: blur what is behind (dots/wave edge) + tint + top
        // sheen + right hairline with a soft accent-free highlight
        cv.glass_rrect(panel, 0.0);
        // Near-opaque tint: the TabReveal ring passes under the
        // sidebar and must not show through the glass.
        let tint = if p.dark {
            Color::rgb(12, 12, 14).alpha(0.94)
        } else {
            Color::rgb(250, 250, 252).alpha(0.94)
        };
        cv.rrect(panel, 0.0, tint);
        cv.gradient_rect(
            Rect::new(0.0, 0.0, side, 150.0),
            Color::rgba(255, 255, 255, if p.dark { 14 } else { 90 }),
            Color::rgba(255, 255, 255, 0),
            Color::rgba(255, 255, 255, 0),
        );
        cv.line(side - 0.4, 0.0, side - 0.4, vh, 0.8, p.hairline);
        cv.line(
            side - 1.4,
            24.0,
            side - 1.4,
            vh - 24.0,
            0.7,
            Color::rgba(255, 255, 255, if p.dark { 22 } else { 110 }),
        );
        // logo + name
        draw_z_logo(cv, 52.0, 54.0, 27.0);
        cv.text("ZED", 92.0, 40.0 + 26.0 * 0.93, 26.0, Weight::Black, p.fg, -0.02);
        cv.text("Local proxy · DoH", 93.0, 72.0 + 12.0 * 0.93, 12.0, Weight::Regular, p.text2, 0.0);
        // nav: selected pill springs between items (GlassBar spring
        // 0.4s/damping 0.85, pill.x in tab units), stretching a
        // little with travel velocity like the phone pill.
        let icons = [Icon::Home, Icon::Terminal, Icon::Gear, Icon::Info];
        let nav_y = 122.0;
        let item_h = 54.0;
        let step = item_h + 8.0;
        if !self.searching {
            let stretch_h = self.stretch * item_h * 0.9;
            let pill = Rect::new(
                16.0,
                nav_y + self.pill.x.clamp(0.0, 3.0) * step - stretch_h / 2.0,
                side - 32.0,
                item_h + stretch_h,
            );
            // soft accent glow under the pill, then the pill itself
            cv.rrect(
                Rect::new(pill.x - 3.0, pill.y - 3.0, pill.w + 6.0, pill.h + 6.0),
                19.0,
                p.accent.alpha(0.10),
            );
            cv.rrect(pill, 16.0, p.accent_soft);
            cv.rrect_stroke(pill, 16.0, 0.8, p.accent.alpha(0.35));
            // top sheen inside the pill
            cv.line(
                pill.x + 18.0,
                pill.y + 0.9,
                pill.x + pill.w - 18.0,
                pill.y + 0.9,
                1.0,
                Color::rgba(255, 255, 255, if p.dark { 46 } else { 150 }),
            );
            // accent edge bar rides the pill
            cv.rrect(
                Rect::new(pill.x, pill.cy() - 13.0, 3.5, 26.0),
                1.75,
                p.accent,
            );
        }
        for (i, (tab, name)) in TABS.iter().enumerate() {
            let rect = Rect::new(16.0, nav_y + step * i as f32, side - 32.0, item_h);
            self.hits.push((rect, Hit::Tab(*tab)));
            let selected = *tab == self.tab && !self.searching;
            // hover glow (eased) on unselected items; selected gets
            // a lighter lift. Press sink scales the item contents.
            let hov = self.side_hover[i];
            if hov > 0.01 {
                let a = if selected { 0.35 } else { 1.0 } * hov;
                cv.rrect(rect, 16.0, p.chip.alpha(a));
            }
            let pressed = matches!(self.press, Some((Hit::Tab(t), _, _, _, true)) if t == *tab);
            let sink = if pressed { 0.97 } else { 1.0 };
            cv.push_transform(0.0, 0.0, sink, sink, rect.cx(), rect.cy(), 1.0);
            // icon chip: accent-soft when selected, neutral otherwise
            let chip = Rect::new(rect.x + 10.0, rect.cy() - 19.0, 38.0, 38.0);
            if selected {
                cv.rrect(chip, 12.0, p.accent.alpha(0.16));
                cv.rrect_stroke(chip, 12.0, 0.7, p.accent.alpha(0.30));
            } else if hov > 0.01 {
                cv.rrect(chip, 12.0, p.chip.alpha(hov));
            }
            let color = if selected {
                p.accent
            } else if hov > 0.5 {
                p.fg
            } else {
                p.text2
            };
            let gesture = if self.icon_gesture_ms[i] < 1400.0 {
                Some(self.icon_gesture_ms[i])
            } else {
                None
            };
            draw_icon(cv, icons[i], chip.cx(), chip.cy(), 23.0, color, gesture);
            cv.text(
                name,
                rect.x + 58.0,
                rect.cy() + 15.5 * 0.36,
                15.5,
                if selected { Weight::SemiBold } else { Weight::Medium },
                if selected || hov > 0.5 { p.fg } else { p.text2 },
                0.0,
            );
            cv.pop_transform();
        }
        // status + start/stop at sidebar bottom
        let card_h = 168.0;
        let card = Rect::new(16.0, vh - 16.0 - card_h, side - 32.0, card_h);
        cv.rrect(card, 18.0, p.card);
        cv.rrect_stroke(card, 18.0, 0.8, p.hairline);
        cv.line(
            card.x + 20.0,
            card.y + 0.9,
            card.x + card.w - 20.0,
            card.y + 0.9,
            1.0,
            Color::rgba(255, 255, 255, if p.dark { 30 } else { 160 }),
        );
        let (status, dot_color) = self.status_text(p);
        let phase = (self.time % 1.6) / 1.6;
        let t = 1.0 - (1.0 - phase) * (1.0 - phase);
        cv.circle(card.x + 24.0, card.y + 30.0, 5.0 * (1.0 + 1.4 * t), dot_color.alpha(0.51 * (1.0 - t)));
        cv.circle(card.x + 24.0, card.y + 30.0, 5.0, dot_color);
        let status_shown = ellipsize(cv, &status, card.w - 52.0, 13.5, Weight::SemiBold, 0.0).into_owned();
        cv.text(&status_shown, card.x + 40.0, card.y + 30.0 + 13.5 * 0.36, 13.5, Weight::SemiBold, p.fg, 0.0);
        let meta = format!("Uptime {}", format_uptime(self.uptime as u64));
        cv.text(&meta, card.x + 18.0, card.y + 58.0, 12.0, Weight::Mono, p.text3, 0.0);
        let meta2 = format!("127.0.0.1:{} · {}", self.port, self.settings.sni);
        let meta2 = ellipsize(cv, &meta2, card.w - 36.0, 12.0, Weight::Mono, 0.0).into_owned();
        cv.text(&meta2, card.x + 18.0, card.y + 78.0, 12.0, Weight::Mono, p.text3, 0.0);
        let (label, btn_icon) = match self.conn {
            Conn::Running if self.pending_stop => ("Stopping…", None),
            Conn::Running => ("Stop", Some(Icon::Stop)),
            Conn::Starting => ("Connecting…", None),
            Conn::Idle => ("Start", Some(Icon::Play)),
        };
        let btn = Rect::new(card.x + 14.0, card.y + card_h - 14.0 - 50.0, card.w - 28.0, 50.0);
        self.hits.push((btn, Hit::Connect));
        let pressed = matches!(self.press, Some((Hit::Connect, _, _, _, true)));
        let sink = if pressed { 0.97 } else { 1.0 };
        cv.push_transform(0.0, 0.0, sink, sink, btn.cx(), btn.cy(), 1.0);
        // accent glow + filled button + hover lift + top sheen
        cv.rrect(
            Rect::new(btn.x - 3.0, btn.y - 3.0, btn.w + 6.0, btn.h + 6.0),
            28.0,
            p.accent.alpha(0.14 + 0.10 * self.side_start_hover),
        );
        cv.rrect(btn, 25.0, p.accent);
        if self.side_start_hover > 0.01 {
            cv.rrect(btn, 25.0, Color::rgb(255, 255, 255).alpha(0.10 * self.side_start_hover));
        }
        cv.line(
            btn.x + 26.0,
            btn.y + 0.9,
            btn.x + btn.w - 26.0,
            btn.y + 0.9,
            1.0,
            Color::rgba(255, 255, 255, 70),
        );
        let tw = cv.text_width(label, 15.0, Weight::SemiBold, 0.0);
        let group = tw + if btn_icon.is_some() { 26.0 } else { 0.0 };
        let gx = btn.cx() - group / 2.0;
        if let Some(icon) = btn_icon {
            draw_icon(cv, icon, gx + 9.0, btn.cy(), 18.0, p.accent_fg, None);
        }
        cv.text(
            label,
            gx + if btn_icon.is_some() { 26.0 } else { 0.0 },
            btn.cy() + 15.0 * 0.36,
            15.0,
            Weight::SemiBold,
            p.accent_fg,
            0.0,
        );
        cv.pop_transform();
        cv.pop_transform();
    }

    fn draw_wide(&mut self, cv: &mut Canvas) {
        let p = self.palette();
        let vw = cv.dw();
        let vh = cv.dh();
        self.draw_dh = vh;
        self.hits.clear();

        let side = (vw * 0.22).clamp(224.0, 284.0);
        self.wide_side = side;
        let pad = 36.0;
        let cx = side + pad;
        let cw = (vw - cx - pad).max(320.0);
        let head_h = 104.0;
        self.wide_cx = cx;
        self.wide_head = head_h;
        self.draw_scroll = self.w_scroll();

        let revealing = self.prev_tab.is_some() && self.reveal_ms < 900.0 && !self.searching;
        if revealing {
            // TabReveal wave, same model as Android: 900ms WAVE
            // bezier(0.4,0.1,0.15,1), born at the clicked sidebar
            // item centre (r=26dp) expanding over the main area;
            // old page PUSH + blur 10dp*t + scale 1->0.92 about the
            // origin + alpha 1->0.45; new page circular clip, scale
            // 1.04->1 about the origin, RIM glass edge; accent ring
            // glow 16dp + line 2dp; cascade slots stagger in.
            // Sidebar is drawn afterwards and stays put.
            let prev = self.prev_tab.unwrap();
            let t = wave_curve(clamp01(self.reveal_ms / 900.0));
            let force = 1.0 - t * t * t;
            let (ox, oy) = (self.reveal_cx, self.reveal_cy);
            let max_r = (ox.max(vw - ox)).hypot(oy.max(vh - oy)) + 40.0;
            let r = lerp(26.0, max_r, t);
            let s_new = lerp(1.04, 1.0, t);
            let k_old = 1.0 - 0.08 * t;
            // 1) old page snapshot once (bg + dots + header + content
            //    at its own scroll/cascade clock, no sidebar).
            let snapshot_ok = matches!(
                &self.reveal_snapshot,
                Some((w, h, px)) if *w == cv.w && *h == cv.h && px.len() == cv.w * cv.h
            );
            if !snapshot_ok {
                cv.clear(p.bg);
                self.w_dots(cv, &p, vw, vh);
                let saved_hits = std::mem::take(&mut self.hits);
                let (saved_ms, saved_base, saved_dy) =
                    (self.page_ms, self.cascade_base, self.cascade_dy);
                self.page_ms = self.prev_page_ms + self.reveal_ms;
                self.cascade_base = self.prev_cascade_base;
                self.cascade_dy = self.prev_cascade_dy;
                self.wide_scroll_override = Some(self.scroll[prev as usize]);
                self.w_draw_content(cv, &p, prev, side, cx, cw, head_h, vw, vh);
                self.w_draw_header(cv, &p, prev, cx, vw, false);
                self.wide_scroll_override = None;
                self.page_ms = saved_ms;
                self.cascade_base = saved_base;
                self.cascade_dy = saved_dy;
                self.hits = saved_hits;
                self.reveal_snapshot = Some((cv.w, cv.h, cv.px.clone()));
            }
            // 2) composite old over bg (push -> blur -> scale/alpha),
            //    cached per quantized t like the phone path.
            let t_q = (t * 24.0) as i32;
            let cache_ok = matches!(
                &self.reveal_old_cache,
                Some((q, w, h, px)) if *q == t_q && *w == cv.w && *h == cv.h && px.len() == cv.w * cv.h
            );
            if cache_ok {
                let px = &self.reveal_old_cache.as_ref().unwrap().3;
                cv.px.copy_from_slice(px);
            } else {
                cv.clear(p.bg);
                self.w_dots(cv, &p, vw, vh);
                let snapshot = &self.reveal_snapshot.as_ref().unwrap().2;
                cv.composite_old_wave(
                    snapshot,
                    ox,
                    oy,
                    k_old,
                    1.0 - 0.55 * t,
                    10.0 * t,
                    48.0 * force,
                    r / k_old,
                    (r * s_new - 2.0).max(0.0),
                );
                self.reveal_old_cache = Some((t_q, cv.w, cv.h, cv.px.clone()));
            }
            // 3) new page inside the disc: opaque bg + dots, then
            //    header + cascade content, scaled about the origin.
            cv.push_clip_circle(ox, oy, r * s_new);
            cv.circle(ox, oy, r * s_new, p.bg);
            self.w_dots(cv, &p, vw, vh);
            cv.push_transform(0.0, 0.0, s_new, s_new, ox, oy, 1.0);
            let end = self.w_draw_content(cv, &p, self.tab, side, cx, cw, head_h, vw, vh);
            self.content_h[self.tab as usize] = end + head_h + 36.0;
            self.w_draw_header(cv, &p, self.tab, cx, vw, false);
            cv.pop_transform();
            cv.pop_clip();
            // Mid-wave the new page is scaled/clipped; only the
            // sidebar (drawn below) stays live, so rapid tab clicks
            // interrupt the wave like Android finish().
            self.hits.clear();
            // 4) RIM glass edge + accent ring (sidebar covers the
            //    part of the ring inside the sidebar).
            cv.rim_wave(ox, oy, r * s_new, 34.0 * s_new, 26.0 * force * s_new);
            cv.ring(ox, oy, r, 16.0, p.accent.alpha(55.0 / 255.0 * (1.0 - t)));
            cv.ring(ox, oy, r, 2.0, p.accent.alpha(200.0 / 255.0 * (1.0 - t)));
        } else {
            self.prev_tab = None;
            self.reveal_snapshot = None;
            self.reveal_old_cache = None;
            cv.clear(p.bg);
            self.w_dots(cv, &p, vw, vh);
            let end = self.w_draw_content(cv, &p, self.tab, side, cx, cw, head_h, vw, vh);
            if self.searching {
                self.search_content_h = end + head_h + 36.0;
            } else {
                self.content_h[self.tab as usize] = end + head_h + 36.0;
            }
            self.w_draw_header(cv, &p, self.tab, cx, vw, true);
        }

        self.w_draw_sidebar(cv, &p, side, vh);

        // Telegram card: centered modal
        if self.tg_anim > 0.001 {
            self.hits.clear();
            let a = self.tg_anim.clamp(0.0, 1.0);
            cv.blur_rrect(Rect::new(0.0, 0.0, vw, vh), 0.0, 6.0 * a);
            let dim = if p.dark { 0.55 } else { 0.38 };
            cv.rrect(Rect::new(0.0, 0.0, vw, vh), 0.0, Color::rgb(0, 0, 0).alpha(dim * a));
            self.hits.push((Rect::new(0.0, 0.0, vw, vh), Hit::TelegramBackdrop));
            let card_w = 460.0f32.min(vw - 64.0);
            let card_h = 268.0;
            let card = Rect::new((vw - card_w) / 2.0, (vh - card_h) / 2.0 + (1.0 - a) * 36.0, card_w, card_h);
            let scale = lerp(0.96, 1.0, a);
            cv.push_transform(0.0, 0.0, scale, scale, card.cx(), card.cy(), a);
            cv.glass_rrect(card, 26.0);
            let fill = if p.dark {
                Color::rgb(20, 20, 23).alpha(0.92)
            } else {
                Color::rgb(255, 255, 255).alpha(0.94)
            };
            cv.rrect(card, 26.0, fill);
            cv.rrect_stroke(card, 26.0, 0.8, p.hairline);
            cv.line(
                card.x + 30.0,
                card.y + 0.9,
                card.x + card.w - 30.0,
                card.y + 0.9,
                1.0,
                Color::rgba(255, 255, 255, if p.dark { 70 } else { 160 }),
            );
            let hy = card.y + 26.0;
            cv.rrect(Rect::new(card.x + 22.0, hy + 7.0, 14.0, 2.0), 1.0, p.accent);
            cv.text("Telegram", card.x + 44.0, hy + 20.0 * 0.93, 20.0, Weight::Bold, p.fg, -0.01);
            cv.text("Choose where to open", card.x + 44.0, hy + 26.0 + 12.5 * 0.93, 12.5, Weight::Regular, p.text2, 0.0);
            let row_h = 72.0;
            let rows_y = card.y + card_h - 16.0 - row_h * 2.0 - 8.0;
            for (i, (id, sub, _url)) in TELEGRAM_OPTIONS.iter().enumerate() {
                let ry = rows_y + i as f32 * (row_h + 8.0);
                let rect = Rect::new(card.x + 14.0, ry, card.w - 28.0, row_h);
                self.hits.push((rect, Hit::Telegram(i)));
                let hover = self.hover.map(|(hx, hy)| rect.contains(hx, hy)).unwrap_or(false);
                cv.rrect(rect, 18.0, if hover { p.chip } else { p.card });
                cv.rrect_stroke(rect, 18.0, 0.8, p.hairline);
                let chip = Rect::new(rect.x + 12.0, ry + (row_h - 46.0) / 2.0, 46.0, 46.0);
                cv.rrect(chip, 14.0, p.accent_soft);
                cv.rrect_stroke(chip, 14.0, 0.8, p.accent.alpha(0.35));
                draw_icon(cv, Icon::Plane, chip.cx(), chip.cy(), 23.0, p.accent, None);
                let tx = rect.x + 12.0 + 46.0 + 14.0;
                cv.text(id, tx, ry + 18.0 + 16.0 * 0.93, 16.0, Weight::Medium, p.fg, 0.0);
                cv.text(sub, tx, ry + 18.0 + 22.0 + 12.5 * 0.93, 12.5, Weight::Regular, p.text2, 0.0);
                draw_icon(cv, Icon::Chevron, rect.x + rect.w - 24.0, ry + row_h / 2.0, 20.0, p.text3, None);
            }
            cv.pop_transform();
        }

        if let Some((msg, _)) = &self.toast {
            let w = cv.text_width(msg, 13.0, Weight::Medium, 0.0) + 32.0;
            let rect = Rect::new(side + (vw - side - w) / 2.0, vh - 64.0, w, 40.0);
            cv.rrect(rect, 20.0, if p.dark { Color::rgb(38, 38, 43) } else { Color::rgb(17, 17, 20) });
            cv.text_centered(msg, rect.cx(), rect.cy() + 13.0 * 0.36, 13.0, Weight::Medium, Color::rgb(245, 245, 247), 0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_on(tab: Tab) -> (App, Canvas) {
        let mut app = App::new();
        app.settle();
        if tab != Tab::Home {
            app.select_tab(tab);
            app.settle();
        }
        let mut cv = Canvas::new(720, 1600); // 360x800dp
        app.draw(&mut cv);
        (app, cv)
    }
    fn tap(app: &mut App, cv: &mut Canvas, x: f32, y: f32) {
        app.draw(cv);
        app.touch_down(x, y);
        app.update(0.09);
        app.touch_up(x, y);
        app.draw(cv);
    }
    fn advance(app: &mut App, secs: f32) {
        for _ in 0..(secs * 120.0) as usize {
            app.update(1.0 / 120.0);
        }
    }
    /// Scroll About until the Telegram row is on screen, return its centre.
    fn telegram_row_centre(app: &mut App, cv: &mut Canvas) -> (f32, f32) {
        for scroll in [0.0, 200.0, 400.0, 600.0, 800.0] {
            app.set_scroll(Tab::About, scroll);
            app.draw(cv);
            if let Some((x, y)) = app.hit_center("telegram-row") {
                if (80.0..680.0).contains(&y) {
                    return (x, y);
                }
            }
        }
        panic!("telegram row never on screen");
    }

    #[test]
    fn telegram_card_opens_with_two_options_and_opens_links() {
        let (mut app, mut cv) = app_on(Tab::About);
        let (x, y) = telegram_row_centre(&mut app, &mut cv);
        tap(&mut app, &mut cv, x, y);
        assert!(app.telegram_open());
        advance(&mut app, 0.6);
        app.draw(&mut cv);
        // both options present, personal above channel
        let personal = app.hit_center("telegram-personal").expect("personal row");
        let channel = app.hit_center("telegram-channel").expect("channel row");
        assert!(personal.1 < channel.1);
        // channel tap: closes card, opens the channel URL
        tap(&mut app, &mut cv, channel.0, channel.1);
        assert!(!app.telegram_open());
        assert!(app.actions.contains(&Action::OpenUrl("https://t.me/spider_vpn1".to_string())));
        // reopen, personal tap
        advance(&mut app, 0.5);
        let (x, y) = telegram_row_centre(&mut app, &mut cv);
        tap(&mut app, &mut cv, x, y);
        advance(&mut app, 0.6);
        app.draw(&mut cv);
        let personal = app.hit_center("telegram-personal").unwrap();
        tap(&mut app, &mut cv, personal.0, personal.1);
        assert!(app.actions.contains(&Action::OpenUrl("https://t.me/amirh00sain".to_string())));
    }

    #[test]
    fn telegram_card_backdrop_and_back_dismiss_without_link() {
        let (mut app, mut cv) = app_on(Tab::About);
        let (x, y) = telegram_row_centre(&mut app, &mut cv);
        tap(&mut app, &mut cv, x, y);
        advance(&mut app, 0.6);
        tap(&mut app, &mut cv, 180.0, 120.0); // backdrop
        assert!(!app.telegram_open());
        assert!(!app.actions.iter().any(|a| matches!(a, Action::OpenUrl(_))));
        // back dismisses the card, then back is no longer consumed
        advance(&mut app, 0.5);
        let (x, y) = telegram_row_centre(&mut app, &mut cv);
        tap(&mut app, &mut cv, x, y);
        assert!(app.telegram_open());
        assert!(app.back());
        assert!(!app.telegram_open());
        assert!(!app.back());
    }

    #[test]
    fn telegram_card_is_modal_for_navbar_and_scroll() {
        let (mut app, mut cv) = app_on(Tab::About);
        let (x, y) = telegram_row_centre(&mut app, &mut cv);
        tap(&mut app, &mut cv, x, y);
        advance(&mut app, 0.6);
        let scroll_before = app.scroll[Tab::About as usize];
        // drag on the backdrop: page must not scroll, tab must not change
        app.draw(&mut cv);
        app.touch_down(180.0, 300.0);
        app.touch_move(180.0, 120.0);
        app.touch_up(180.0, 120.0);
        assert_eq!(app.scroll[Tab::About as usize], scroll_before);
        assert_eq!(app.tab, Tab::About);
        // navbar tap under the card does nothing
        tap(&mut app, &mut cv, 61.5, 753.0);
        assert_eq!(app.tab, Tab::About);
    }

    #[test]
    fn scrolled_page_taps_hit_the_visible_row() {
        // v6 bug: hit rects were content-space, so after scrolling a
        // tap fired whatever row lived at the unscrolled position.
        let (mut app, mut cv) = app_on(Tab::Settings);
        app.set_scroll(Tab::Settings, 300.0);
        app.draw(&mut cv);
        let (x, y) = app.hit_center("sni-field").expect("sni field");
        assert!((0.0..800.0).contains(&y), "field centre on screen: {y}");
        tap(&mut app, &mut cv, x, y);
        assert!(app.editing, "tapping the visible SNI field edits it");
    }

    #[test]
    fn slide_from_copy_to_clear_fires_neither() {
        let (mut app, mut cv) = app_on(Tab::Log);
        app.log.push_block("hello");
        app.draw(&mut cv);
        let copy = app.hit_center("copy-log").unwrap();
        let clear = app.hit_center("clear-log").unwrap();
        app.touch_down(copy.0, copy.1);
        app.update(0.09);
        app.touch_up(clear.0, clear.1);
        assert!(!app.log.is_empty(), "clear must not fire");
        assert!(!app.actions.iter().any(|a| matches!(a, Action::CopyText(_))));
    }

    #[test]
    fn navbar_slide_off_does_not_trigger_page_row() {
        let (mut app, mut cv) = app_on(Tab::Home);
        app.draw(&mut cv);
        let connect = app.hit_center("connect").unwrap();
        app.touch_down(61.5, 753.0); // Home segment
        app.update(0.09);
        app.touch_up(connect.0, connect.1); // release over Start
        assert_eq!(app.conn, Conn::Idle);
        assert!(app.actions.is_empty());
    }

    #[test]
    fn pending_start_survives_poll_until_error_or_running() {
        let (mut app, _cv) = app_on(Tab::Home);
        app.tap_connect();
        assert_eq!(app.conn, Conn::Starting);
        // consent dialog still up: platform reports idle, no error
        app.set_platform_state(false, false, false, "", "");
        assert_eq!(app.conn, Conn::Starting);
        // permission denied: error ends the pending start
        app.set_platform_state(false, false, false, "VPN permission was not granted", "");
        assert_eq!(app.conn, Conn::Idle);
        assert_eq!(app.error, "VPN permission was not granted");
        // stale error clears when the platform clears it
        app.set_platform_state(false, false, false, "", "");
        assert!(app.error.is_empty());
    }

    #[test]
    fn stop_taps_do_not_spam_and_reset_sni_blocked_while_running() {
        let (mut app, _cv) = app_on(Tab::Home);
        app.set_platform_state(true, false, true, "", "");
        assert_eq!(app.conn, Conn::Running);
        app.tap_connect();
        app.tap_connect();
        app.tap_connect();
        assert_eq!(app.actions.iter().filter(|a| **a == Action::StopVpn).count(), 1);
        app.on_hit(Hit::ResetSni);
        assert_eq!(app.settings.sni, "google.com"); // unchanged value, but no save issued
        assert!(!app.actions.iter().any(|a| matches!(a, Action::SaveSettings(_))));
    }

    #[test]
    fn copy_and_clear_empty_log_are_honest_noops() {
        let (mut app, _cv) = app_on(Tab::Log);
        app.on_hit(Hit::CopyLog);
        app.on_hit(Hit::ClearLog);
        assert!(app.actions.is_empty());
    }

    #[test]
    fn search_back_and_multiword_query() {
        let (mut app, mut cv) = app_on(Tab::Settings);
        let (x, y) = app.hit_center("find-setting").unwrap();
        tap(&mut app, &mut cv, x, y);
        assert!(app.searching);
        for c in "dark theme".chars() {
            app.key_char(c);
        }
        assert_eq!(app.query, "dark theme");
        app.draw(&mut cv); // must not panic; appearance rows match
        assert!(app.back());
        assert!(!app.searching);
    }

    #[test]
    fn same_tab_retap_and_rapid_tabs_keep_state() {
        let (mut app, mut cv) = app_on(Tab::Home);
        app.select_tab(Tab::Home);
        assert_eq!(app.tab, Tab::Home);
        app.select_tab(Tab::Settings);
        advance(&mut app, 0.25);
        app.select_tab(Tab::About);
        advance(&mut app, 0.25);
        app.select_tab(Tab::Log);
        advance(&mut app, 1.2);
        app.draw(&mut cv);
        assert_eq!(app.tab, Tab::Log);
    }

    #[test]
    fn sni_save_validation_and_persistence_action() {
        let (mut app, _cv) = app_on(Tab::Settings);
        app.editing = true;
        app.sni_edit = "bad host".to_string();
        app.key_enter();
        assert!(app.editing, "invalid SNI keeps editing");
        assert!(!app.actions.iter().any(|a| matches!(a, Action::SaveSettings(_))));
        app.sni_edit = "Example.ORG".to_string();
        app.key_enter();
        assert!(!app.editing);
        assert_eq!(app.settings.sni, "example.org");
        assert!(app.actions.iter().any(|a| matches!(a, Action::SaveSettings(_))));
    }

    #[test]
    fn gpu_layers_and_visual_key() {
        let (mut app, mut cv) = app_on(Tab::Home);
        // main scene layer rasterises and registers page+navbar hits
        app.draw_gpu_main(&mut cv, false);
        assert!(app.hit_center("connect").is_some());
        let k0 = app.visual_key();
        // scroll changes the key (scene must re-rasterise)
        app.set_scroll(Tab::Home, 120.0);
        assert_ne!(app.visual_key(), k0);
        app.set_scroll(Tab::Home, 0.0);
        // wave: info + old layer + navbar-only hits on the new scene
        app.select_tab(Tab::Settings);
        advance(&mut app, 0.2);
        let w = app.wave_info(800.0).expect("wave live");
        assert!(w.r > 26.0 && w.t > 0.0 && w.t < 1.0);
        app.draw_gpu_old(&mut cv);
        app.draw_gpu_main(&mut cv, true);
        assert!(app.hit_center("connect").is_none(), "page hits off mid-wave");
        advance(&mut app, 1.2);
        assert!(app.wave_info(800.0).is_none(), "wave done");
        // search layer + key reacts to query
        app.draw_gpu_search(&mut cv);
        let sk0 = app.search_key();
        app.query = "dark".to_string();
        assert_ne!(app.search_key(), sk0);
        // telegram card layer at rest + modal hit re-registration
        let (mut app2, mut cv2) = app_on(Tab::About);
        let (x, y) = telegram_row_centre(&mut app2, &mut cv2);
        tap(&mut app2, &mut cv2, x, y);
        advance(&mut app2, 0.6);
        assert!(app2.telegram_info().is_some());
        app2.draw_gpu_card_rest(&mut cv2);
        app2.register_card_hits(800.0);
        assert!(app2.hit_center("telegram-personal").is_some());
        assert!(app2.hit_center("telegram-channel").is_some());
    }
    #[test]
    fn ime_sni_text_filters_lowercases_limits_and_done_saves() {
        let (mut app, _cv) = app_on(Tab::Settings);
        app.on_hit(Hit::SniField);
        assert!(app.editing);
        assert!(app.actions.contains(&Action::ShowKeyboard {
            initial: "google.com".to_string(),
            kind: TextInputKind::Sni,
        }));
        // Soft-keyboard text arrives whole (committed/composing),
        // filtered like the hardware key_char path.
        assert!(app.set_edit_text("  ExAmPle.ORG  ", false));
        assert_eq!(app.sni_edit, "example.org");
        assert!(app.set_edit_text("bad_host!.com", false));
        assert_eq!(app.sni_edit, "badhost.com");
        let long = "a".repeat(300);
        app.set_edit_text(&long, false);
        assert_eq!(app.sni_edit.len(), 253);
        // Unchanged text is a no-op (poll wake gate).
        assert!(!app.set_edit_text(&long, false));
        // Done saves + persists + hides, exactly like Save SNI.
        app.actions.clear();
        assert!(app.set_edit_text("Example.ORG", true));
        assert!(!app.editing);
        assert_eq!(app.settings.sni, "example.org");
        assert!(app.actions.contains(&Action::HideKeyboard));
        assert!(app.actions.iter().any(|a| matches!(
            a,
            Action::SaveSettings(s) if s.sni == "example.org"
        )));
    }

    #[test]
    fn ime_sni_done_invalid_keeps_editing_then_fix_saves() {
        let (mut app, _cv) = app_on(Tab::Settings);
        app.on_hit(Hit::SniField);
        app.actions.clear();
        assert!(app.set_edit_text("localhost", true));
        assert!(app.editing, "invalid SNI keeps editing");
        assert!(app.toast.is_some());
        assert!(!app.actions.iter().any(|a| matches!(a, Action::SaveSettings(_))));
        assert!(!app.actions.contains(&Action::HideKeyboard),
            "keyboard stays up so the host can be fixed");
        assert!(app.set_edit_text("localhost.com", true));
        assert!(!app.editing);
        assert_eq!(app.settings.sni, "localhost.com");
    }

    #[test]
    fn ime_search_query_done_and_retap_reopens() {
        let (mut app, _cv) = app_on(Tab::Settings);
        app.on_hit(Hit::FindSetting);
        assert!(app.searching);
        assert!(app.actions.contains(&Action::ShowKeyboard {
            initial: String::new(),
            kind: TextInputKind::Search,
        }));
        assert!(app.set_edit_text("  Dark   THEME!! ", false));
        assert_eq!(app.query, "dark theme ");
        // Done drops the keyboard, keeps the search page + query.
        app.actions.clear();
        assert!(app.set_edit_text("dark theme", true));
        assert!(app.searching);
        assert_eq!(app.query, "dark theme");
        assert!(app.actions.contains(&Action::HideKeyboard));
        // Re-tap reopens seeded with the current query (the old
        // keyboardShown flag made this a no-op after dismissal).
        app.actions.clear();
        app.on_hit(Hit::SearchField);
        assert!(app.actions.contains(&Action::ShowKeyboard {
            initial: "dark theme".to_string(),
            kind: TextInputKind::Search,
        }));
        // Back with the IME down leaves search and hides.
        assert!(app.back());
        assert!(!app.searching);
    }

    #[test]
    fn sni_edit_save_reset_disabled_while_running_and_reset_persists() {
        let (mut app, _cv) = app_on(Tab::Settings);
        app.settings.sni = "example.org".to_string();
        app.sni_edit = "example.org".to_string();
        app.set_platform_state(true, false, true, "", "");
        assert_eq!(app.conn, Conn::Running);
        app.on_hit(Hit::SniField);
        assert!(!app.editing, "field disabled while running");
        assert!(!app.actions.iter().any(|a| matches!(a, Action::ShowKeyboard { .. })));
        assert!(app.toast.is_some());
        app.on_hit(Hit::SaveSni);
        app.on_hit(Hit::ResetSni);
        assert_eq!(app.settings.sni, "example.org");
        assert!(!app.actions.iter().any(|a| matches!(a, Action::SaveSettings(_))));
        // Idle: Reset restores google.com and persists it.
        app.set_platform_state(false, false, true, "", "");
        app.actions.clear();
        app.on_hit(Hit::ResetSni);
        assert_eq!(app.settings.sni, "google.com");
        assert_eq!(app.sni_edit, "google.com");
        assert!(app.actions.iter().any(|a| matches!(
            a,
            Action::SaveSettings(s) if s.sni == "google.com"
        )));
    }

    #[test]
    fn back_dismisses_sni_edit_and_retap_reopens_with_current_text() {
        let (mut app, _cv) = app_on(Tab::Settings);
        app.on_hit(Hit::SniField);
        app.set_edit_text("typed.example.com", false);
        app.actions.clear();
        assert!(app.back());
        assert!(!app.editing);
        assert!(app.actions.contains(&Action::HideKeyboard));
        app.actions.clear();
        app.on_hit(Hit::SniField);
        assert!(app.editing);
        assert!(app.actions.contains(&Action::ShowKeyboard {
            initial: "typed.example.com".to_string(),
            kind: TextInputKind::Sni,
        }));
    }

    #[test]
    fn sni_edit_scrolls_field_and_save_above_keyboard() {
        let (mut app, _cv) = app_on(Tab::Settings);
        app.draw_dh = 800.0;
        app.content_h[Tab::Settings as usize] = 1400.0;
        app.scroll[Tab::Settings as usize] = 0.0;
        // Field low on a full-height window: keyboard (~45%) plus
        // the navbar riding above it would cover field + Save.
        app.sni_field_rect = Some(Rect::new(30.0, 600.0, 300.0, 38.0));
        app.on_hit(Hit::SniField);
        let scrolled = app.scroll[Tab::Settings as usize];
        assert!(scrolled > 300.0, "scrolled up by {scrolled}");
        assert!(600.0 - scrolled >= 70.0, "field not under pinned bar");
        // Field already in the upper area: no scroll jump.
        let (mut app2, _cv2) = app_on(Tab::Settings);
        app2.draw_dh = 800.0;
        app2.content_h[Tab::Settings as usize] = 1400.0;
        app2.scroll[Tab::Settings as usize] = 0.0;
        app2.sni_field_rect = Some(Rect::new(30.0, 200.0, 300.0, 38.0));
        app2.on_hit(Hit::SniField);
        assert_eq!(app2.scroll[Tab::Settings as usize], 0.0);
        // The pre-scroll may exceed the full-height max; the
        // spring-back clamp must not undo it while editing (the
        // keyboard resize is about to raise the max), and resumes
        // once editing ends.
        app.scroll[Tab::Settings as usize] = 900.0; // max is 600 at dh 800
        app.update(0.05);
        assert_eq!(app.scroll[Tab::Settings as usize], 900.0);
        app.editing = false;
        app.update(0.05);
        assert!(app.scroll[Tab::Settings as usize] < 900.0);
    }

    #[test]
    fn home_sni_row_tap_jumps_to_settings_and_starts_edit() {
        // v12: the Home "SNI shield host" row had no hit in v11.
        let (mut app, mut cv) = app_on(Tab::Home);
        let (x, y) = app.hit_center("home-sni").expect("home SNI row is tappable");
        tap(&mut app, &mut cv, x, y);
        assert_eq!(app.tab, Tab::Settings);
        assert!(app.editing, "edit session started");
        assert!(app.actions.contains(&Action::ShowKeyboard {
            initial: "google.com".to_string(),
            kind: TextInputKind::Sni,
        }));
        // First Settings draw refreshes the field rect; the next
        // update consumes the pending scroll so field + Save sit
        // above where the keyboard will be.
        advance(&mut app, 0.5);
        app.draw(&mut cv);
        app.update(1.0 / 120.0);
        assert!(!app.pending_sni_scroll);
        let r = app.sni_field_rect.expect("field rect recorded");
        let field_y_after_scroll = r.y - 0.0; // rect is screen-space at draw time
        assert!(field_y_after_scroll > -400.0, "field rect sane: {field_y_after_scroll}");
        // Typing + Done through the IME path saves from here too.
        app.set_edit_text("home.example.com", true);
        assert!(!app.editing);
        assert_eq!(app.settings.sni, "home.example.com");
    }

    #[test]
    fn home_sni_row_blocked_while_running() {
        let (mut app, mut cv) = app_on(Tab::Home);
        app.set_platform_state(true, false, true, "", "");
        assert_eq!(app.conn, Conn::Running);
        app.draw(&mut cv);
        let (x, y) = app.hit_center("home-sni").expect("home SNI row");
        tap(&mut app, &mut cv, x, y);
        assert_eq!(app.tab, Tab::Home, "no jump while running");
        assert!(!app.editing);
        assert!(!app.actions.iter().any(|a| matches!(a, Action::ShowKeyboard { .. })));
        assert!(app.toast.is_some());
    }

    #[test]
    fn start_blocked_while_stop_is_draining() {
        let (mut app, _cv) = app_on(Tab::Home);
        app.set_platform_state(true, false, true, "", "");
        app.tap_connect(); // Stop
        assert!(app.pending_stop);
        assert!(app.actions.contains(&Action::StopVpn));
        // Poll still reports running: conn stays Running, and a
        // tap must not queue a Start behind the draining Stop.
        app.actions.clear();
        app.tap_connect();
        assert!(!app.actions.iter().any(|a| matches!(a, Action::StartVpn { .. })));
        // Cancel-during-start leaves conn Idle + pending_stop:
        // Start is blocked until the poll confirms Idle.
        let (mut app2, _cv2) = app_on(Tab::Home);
        app2.tap_connect(); // Start (pending)
        app2.tap_connect(); // cancel
        assert_eq!(app2.conn, Conn::Idle);
        assert!(app2.pending_stop);
        app2.actions.clear();
        app2.tap_connect();
        assert!(!app2.actions.iter().any(|a| matches!(a, Action::StartVpn { .. })),
            "no Start while the cancelled start is still draining");
        app2.set_platform_state(false, false, false, "", "");
        assert!(!app2.pending_stop);
        app2.tap_connect();
        assert!(app2.actions.iter().any(|a| matches!(a, Action::StartVpn { .. })),
            "Start works again once the poll confirms Idle");
    }
    #[test]
    fn wide_desktop_layout_hits_and_tabs() {
        let mut app = App::new();
        app.simulate = true;
        app.load_desktop(true, 8080);
        app.set_wide(true);
        app.settle();
        let mut cv = Canvas::new(1180, 760);
        cv.set_design_width(1180.0);
        app.draw(&mut cv);
        // sidebar Start + hero Start both live; connect hit exists
        assert!(app.hit_center("connect").is_some(), "connect hit");
        assert!(
            app.hits.iter().any(|(r, h)| *h == Hit::Connect && r.cx() > 260.0),
            "hero connect in content area"
        );
        assert!(
            app.hits.iter().any(|(r, h)| *h == Hit::Connect && r.cx() < 260.0),
            "sidebar connect present"
        );
        // sidebar Settings tab tap switches page
        let settings = app
            .hits
            .iter()
            .find(|(_, h)| *h == Hit::Tab(Tab::Settings))
            .map(|(r, _)| (r.cx(), r.cy()))
            .expect("settings tab hit");
        assert!(settings.0 < 260.0, "tab in sidebar");
        app.touch_down(settings.0, settings.1);
        app.touch_up(settings.0, settings.1);
        assert_eq!(app.tab, Tab::Settings);
        app.settle();
        app.draw(&mut cv);
        assert!(app.hit_center("sni-field").is_some(), "wide SNI field hit");
        assert!(app.hit_at(settings.0, settings.1));
    }

    /// First live hit that satisfies `pred` (its centre, design dp).
    fn find_hit(app: &App, pred: impl Fn(Hit) -> bool) -> Option<(f32, f32)> {
        app.hits
            .iter()
            .rev()
            .find(|(_, h)| pred(*h))
            .map(|(r, _)| (r.cx(), r.cy()))
    }

    /// Scroll a page until a hit matching `pred` sits in the visible strip
    /// above the navbar, tap it and return.
    fn tap_visible_hit(
        app: &mut App,
        cv: &mut Canvas,
        tab: Tab,
        pred: impl Fn(Hit) -> bool,
    ) -> bool {
        for scroll in [0.0, 150.0, 300.0, 450.0, 600.0, 750.0, 900.0, 1050.0] {
            app.set_scroll(tab, scroll);
            app.draw(cv);
            if let Some((x, y)) = find_hit(app, &pred) {
                if y > 52.0 && y < app.draw_dh - 88.0 {
                    tap(app, cv, x, y);
                    return true;
                }
            }
        }
        false
    }

    /// The Android shell (rust-ui/src/android.rs) only acts on Action::*
    /// drained from App.actions. Every control on the phone layout must
    /// be reachable by a real tap and emit its action - no dead buttons.
    #[test]
    fn phone_layout_taps_fire_their_actions() {
        let (mut app, mut cv) = app_on(Tab::Home);
        assert!(!app.simulate, "phone UI test drives real actions");

        // Start on Home -> StartVpn with the saved SNI.
        let (x, y) = app.hit_center("connect").expect("connect hit");
        tap(&mut app, &mut cv, x, y);
        assert_eq!(app.conn, Conn::Starting);
        assert!(
            app.actions.contains(&Action::StartVpn { sni: "google.com".to_string() }),
            "Start tap actions: {:?}",
            app.actions
        );
        app.actions.clear();

        // Tapping the same button while connecting cancels -> StopVpn.
        let (x, y) = app.hit_center("connect").unwrap();
        tap(&mut app, &mut cv, x, y);
        assert!(
            app.actions.contains(&Action::StopVpn),
            "Cancel tap actions: {:?}",
            app.actions
        );
        app.actions.clear();
        app.set_platform_state(false, false, false, "", "");
        assert_eq!(app.conn, Conn::Idle);

        // Home -> Install certificate row -> InstallCa.
        assert!(
            tap_visible_hit(&mut app, &mut cv, Tab::Home, |h| h == Hit::InstallCa),
            "install certificate row reachable"
        );
        assert!(
            app.actions.contains(&Action::InstallCa),
            "Install certificate actions: {:?}",
            app.actions
        );
        app.actions.clear();

        // Settings -> theme toggle -> SaveSettings with the flipped theme.
        app.select_tab(Tab::Settings);
        app.settle();
        let before = app.settings.dark;
        assert!(
            tap_visible_hit(&mut app, &mut cv, Tab::Settings, |h| h == Hit::ToggleTheme),
            "theme toggle reachable"
        );
        assert_eq!(app.settings.dark, !before);
        assert!(
            app.actions
                .iter()
                .any(|a| matches!(a, Action::SaveSettings(s) if s.dark == !before)),
            "theme toggle actions: {:?}",
            app.actions
        );
        app.actions.clear();

        // Log -> Copy with a non-empty log -> CopyText with the log text.
        app.select_tab(Tab::Log);
        app.settle();
        app.log.push_block("tunnel up");
        assert!(
            tap_visible_hit(&mut app, &mut cv, Tab::Log, |h| h == Hit::CopyLog),
            "copy button reachable"
        );
        assert!(
            app.actions
                .iter()
                .any(|a| matches!(a, Action::CopyText(t) if t.contains("tunnel up"))),
            "copy actions: {:?}",
            app.actions
        );
        app.actions.clear();

        // Log -> Clear empties the log (pure UI state, no platform call).
        assert!(
            tap_visible_hit(&mut app, &mut cv, Tab::Log, |h| h == Hit::ClearLog),
            "clear button reachable"
        );
        assert!(app.log.is_empty(), "clear empties the log");

        // Settings -> Save SNI with a new host -> SaveSettings.
        app.select_tab(Tab::Settings);
        app.settle();
        app.sni_edit = "example.org".to_string();
        app.editing = true;
        assert!(
            tap_visible_hit(&mut app, &mut cv, Tab::Settings, |h| h == Hit::SaveSni),
            "save SNI button reachable"
        );
        assert_eq!(app.settings.sni, "example.org");
        assert!(
            app.actions
                .iter()
                .any(|a| matches!(a, Action::SaveSettings(s) if s.sni == "example.org")),
            "save SNI actions: {:?}",
            app.actions
        );
        app.actions.clear();

        // Settings -> SNI field opens the IME -> ShowKeyboard (Sni).
        assert!(
            tap_visible_hit(&mut app, &mut cv, Tab::Settings, |h| h == Hit::SniField),
            "SNI field reachable"
        );
        assert!(
            app.actions
                .iter()
                .any(|a| matches!(a, Action::ShowKeyboard { kind: TextInputKind::Sni, .. })),
            "SNI field actions: {:?}",
            app.actions
        );
        assert!(app.editing);
        // Back ends the edit and asks the shim to hide the keyboard.
        app.actions.clear();
        assert!(app.back());
        assert!(app.actions.contains(&Action::HideKeyboard));
    }

    #[test]
    fn wide_tab_wave_origin_hits_and_rapid_interrupt() {
        let mut app = App::new();
        app.simulate = true;
        app.load_desktop(true, 8080);
        app.set_wide(true);
        app.settle();
        let mut cv = Canvas::new(1180, 760);
        cv.set_design_width(1180.0);
        app.draw(&mut cv);
        // wave born at the clicked sidebar item centre (Settings)
        app.select_tab(Tab::Settings);
        assert_eq!(app.prev_tab, Some(Tab::Home));
        assert!((app.reveal_cx - app.wide_side / 2.0).abs() < 0.01);
        assert!((app.reveal_cy - (122.0 + 62.0 * 2.0 + 27.0)).abs() < 0.01);
        // mid-wave: only sidebar hits live (tabs + Start), no page hits
        advance(&mut app, 0.3);
        app.draw(&mut cv);
        assert!(app.hits.iter().all(|(r, _)| r.cx() < app.wide_side), "only sidebar hits mid-wave");
        assert!(app.hits.iter().any(|(_, h)| *h == Hit::Tab(Tab::About)));
        // rapid click interrupts: current page becomes old page
        app.select_tab(Tab::About);
        assert_eq!(app.prev_tab, Some(Tab::Settings));
        assert!(app.reveal_ms < 1.0);
        advance(&mut app, 0.3);
        app.draw(&mut cv);
        // wave ends cleanly, page hits return
        advance(&mut app, 0.8);
        app.draw(&mut cv);
        assert_eq!(app.prev_tab, None);
        // same-tab click: no wave
        app.select_tab(Tab::About);
        assert_eq!(app.prev_tab, None);
    }
}
