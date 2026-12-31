//! Frame-pacing, scene-resolution and platform-poll policy (v11).
//!
//! v10 rasterised scene layers at 600px while animating / 720px
//! settled and GPU-upscaled them to the 1080px window: smooth, but
//! the whole app looked blurry (0.67x settled). v11 keeps the
//! smoothness Carter approved and fixes the sharpness:
//!
//! - Settled / ambient / idle scene layers rasterise at the full
//!   device width (capped at [`MAX_SCENE_W`]). They are cached
//!   textures keyed by `visual_key`, so a settled frame costs zero
//!   CPU raster and is pixel-sharp (1:1 texel mapping, no sharpen).
//! - Actively animating frames (entrance, scroll/fling, tab wave,
//!   card, press, toggle) rasterise at [`active_scene_w`]: 810px on
//!   a 1080px phone. Desktop bench11 (raster + staging memcpy as
//!   the texture-upload proxy, 120fps budget 8.33ms): scroll p50
//!   6.82ms / wave p50 7.73ms at 810px, vs 7.39/8.99ms at 900px,
//!   8.12/10.09ms at 972px (90%) and 9.94/12.24ms at full 1080px.
//!   900px+ is already at/over budget on the desktop before the
//!   real GL upload (7.2-10.4MB/frame) and a phone CPU, so it
//!   would cost the 120fps feel; 810px keeps headroom and motion
//!   masks the remaining softness until the settle snap to native.
//! - Pacing tiers balance the 120fps feel against battery:
//!   `Active120` only while interacting / actively animating,
//!   `Ambient60` for ambient visible motion (pulse, dot lights,
//!   logo float, caret) and briefly after interaction, `Ambient30`
//!   for the untouched About marquee, `Ambient15` while connected
//!   and untouched (uptime tick + pulse; a native-width raster is
//!   ~9ms on the desktop bench, so ambient rate is battery), and
//!   `IdlePaused` after [`AMBIENT_WINDOW_MS`] without activity on
//!   a static, disconnected tab: no update, no raster, no GPU
//!   present, the loop sleeps in `poll_events` until input, a
//!   window event, or the slow platform poll.
//!
//! This module is platform-free so the policy is unit-tested on
//! the desktop; `android.rs` only executes it.

use crate::model::Conn;
use crate::ui::{AnimState, Tab};
use std::time::Duration;

/// Widest scene layer ever rasterised. A 1440px phone settles at
/// 1440px (native); anything wider (foldable/tablet) upscales the
/// last stretch instead of rasterising an unbounded canvas.
pub const MAX_SCENE_W: usize = 1440;

/// How long after the last activity (touch, key, IME text change,
/// platform state change, resume) an actively-animating UI stays
/// at 120Hz. Covers the longest interaction-driven animations:
/// entrance 2.6s, toast 2.6s, fling decay ~2.4s + spring-back,
/// logo spin 1.6s. After it, perpetual motion (About marquee,
/// editing caret) drops to ambient rates instead of draining at
/// 120Hz.
pub const ACTIVE_WINDOW_MS: u64 = 3_500;

/// How long ambient motion keeps running after the last activity
/// before a static, disconnected tab pauses entirely.
pub const AMBIENT_WINDOW_MS: u64 = 6_000;

/// Scene width when settled/ambient/idle: full device width.
pub fn settled_scene_w(win_w: usize) -> usize {
    win_w.clamp(1, MAX_SCENE_W)
}

/// Scene width while actively animating at 120Hz: 75% of the
/// settled width (810px on 1080px, 1080px on 1440px), never below
/// 810px on a wider window, and native on windows up to 810px
/// (raster there is cheap enough to stay sharp in motion too).
pub fn active_scene_w(win_w: usize) -> usize {
    let settled = settled_scene_w(win_w);
    if settled <= 810 {
        settled
    } else {
        (settled * 3 / 4).clamp(810, 1080)
    }
}

/// Unsharp-mask amount for the GPU upscale. Zero at 1:1 (settled
/// native frames must be untouched), gentle below it: 0.15 at the
/// 810/1080 active scale, down from v10's flat 0.35 which haloed
/// text edges without restoring the missing resolution.
pub fn sharpen_amount(scene_w: usize, win_w: usize) -> f32 {
    if scene_w >= win_w || win_w == 0 {
        0.0
    } else {
        ((1.0 - scene_w as f32 / win_w as f32) * 0.6).clamp(0.0, 0.2)
    }
}

/// Frame-pacing tier for the platform loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    /// Interaction / active animation: full refresh (120Hz).
    Active120,
    /// Ambient visible motion, or just after interaction: 60Hz.
    Ambient60,
    /// Untouched About marquee: 30Hz.
    Ambient30,
    /// Connected and untouched: uptime/pulse at 15Hz.
    Ambient15,
    /// Static, disconnected, untouched: no frames at all.
    IdlePaused,
}

/// Decide the pacing tier. `since_activity_ms` is the time since
/// the last touch/key/IME/platform-change/resume; `text_input`
/// is `App::text_input_active` (editing or searching, caret must
/// keep blinking) and `search_open` is `App::search_info().is_some()`.
pub fn pace(
    anim: AnimState,
    since_activity_ms: u64,
    conn: Conn,
    tab: Tab,
    text_input: bool,
    search_open: bool,
) -> Pace {
    match anim {
        // Interaction-driven animation at full refresh; perpetual
        // animation long after the last touch is ambient motion:
        // the marquee at 30Hz (42dp/s in 1.4dp steps), caret and
        // anything else at 60Hz (typing latency, blink).
        AnimState::Active if since_activity_ms < ACTIVE_WINDOW_MS => Pace::Active120,
        AnimState::Active if tab == Tab::About && !text_input && !search_open => {
            Pace::Ambient30
        }
        AnimState::Active => Pace::Ambient60,
        AnimState::AmbientOnly => {
            if since_activity_ms < AMBIENT_WINDOW_MS || text_input || search_open {
                Pace::Ambient60
            } else {
                match conn {
                    // Status is changing; keep the pulse and the
                    // fast platform poll company at 60Hz.
                    Conn::Starting => Pace::Ambient60,
                    // Uptime ticks (1Hz) and the pulse breathes:
                    // 15Hz keeps both honest at half the ambient
                    // raster rate; never pause while the tunnel is up.
                    Conn::Running => Pace::Ambient15,
                    Conn::Idle => Pace::IdlePaused,
                }
            }
        }
    }
}

/// Scene width for a pacing tier: reduced only while rasterising
/// every frame at 120Hz; every slower tier rasterises native
/// (cached, or at most 60Hz with a 16.7ms budget).
pub fn scene_w(win_w: usize, pace: Pace) -> usize {
    match pace {
        Pace::Active120 => active_scene_w(win_w),
        _ => settled_scene_w(win_w),
    }
}

/// Deadline interval between frames. `Active120` on the GPU path
/// is paced by the vsync swap alone (zero extra sleep, or sleep +
/// vsync would halve the rate); the software fallback and the
/// ambient tiers use a deadline. `IdlePaused` has no frames.
pub fn frame_interval(pace: Pace, gpu: bool) -> Option<Duration> {
    match pace {
        Pace::Active120 if gpu => Some(Duration::ZERO),
        Pace::Active120 => Some(Duration::from_micros(8_333)),
        Pace::Ambient60 => Some(Duration::from_micros(16_667)),
        Pace::Ambient30 => Some(Duration::from_micros(33_333)),
        Pace::Ambient15 => Some(Duration::from_micros(66_667)),
        Pace::IdlePaused => None,
    }
}

/// How often to poll the Java shim (`Bridge.pollState`: running /
/// starting / CA / error / new log lines). Fast while the state
/// can change under the user, slow otherwise; the caller polls
/// immediately on resume and after Start/Stop/Install-CA actions,
/// so the slow rate never delays those.
pub fn poll_interval_ms(conn: Conn, tab: Tab, idle_paused: bool) -> u64 {
    match conn {
        Conn::Starting => 250,
        Conn::Running => 500,
        Conn::Idle if tab == Tab::Log && !idle_paused => 1_000,
        Conn::Idle => 5_000,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_widths_on_carters_phone() {
        // 1080px window: native settled, 810px active (bench11).
        assert_eq!(settled_scene_w(1080), 1080);
        assert_eq!(active_scene_w(1080), 810);
        assert_eq!(scene_w(1080, Pace::Active120), 810);
        assert_eq!(scene_w(1080, Pace::Ambient60), 1080);
        assert_eq!(scene_w(1080, Pace::Ambient30), 1080);
        assert_eq!(scene_w(1080, Pace::Ambient15), 1080);
        assert_eq!(scene_w(1080, Pace::IdlePaused), 1080);
    }

    #[test]
    fn scene_widths_other_windows() {
        assert_eq!(settled_scene_w(720), 720);
        assert_eq!(active_scene_w(720), 720); // native in motion too
        assert_eq!(active_scene_w(900), 810);
        assert_eq!(settled_scene_w(1440), 1440);
        assert_eq!(active_scene_w(1440), 1080);
        assert_eq!(settled_scene_w(2560), MAX_SCENE_W);
        assert_eq!(active_scene_w(2560), 1080);
        assert_eq!(settled_scene_w(0), 1);
    }

    #[test]
    fn sharpen_only_below_native() {
        assert_eq!(sharpen_amount(1080, 1080), 0.0);
        assert_eq!(sharpen_amount(1440, 1080), 0.0);
        let active = sharpen_amount(810, 1080);
        assert!((active - 0.15).abs() < 0.001, "{active}");
        assert!(sharpen_amount(600, 1080) <= 0.2);
    }

    #[test]
    fn active_animation_is_120_only_near_activity() {
        let p = |since| pace(AnimState::Active, since, Conn::Idle, Tab::Home, false, false);
        assert_eq!(p(0), Pace::Active120);
        assert_eq!(p(ACTIVE_WINDOW_MS - 1), Pace::Active120);
        // Caret long after the last touch: ambient 60Hz.
        assert_eq!(p(ACTIVE_WINDOW_MS), Pace::Ambient60);
        assert_eq!(p(60_000), Pace::Ambient60);
        // Untouched marquee: 30Hz; searching over About: 60Hz.
        let about = |text, search| {
            pace(AnimState::Active, 60_000, Conn::Idle, Tab::About, text, search)
        };
        assert_eq!(about(false, false), Pace::Ambient30);
        assert_eq!(about(true, true), Pace::Ambient60);
    }

    #[test]
    fn ambient_pauses_only_when_static_and_disconnected() {
        let p = |since, conn, text, search| {
            pace(AnimState::AmbientOnly, since, conn, Tab::Home, text, search)
        };
        assert_eq!(p(0, Conn::Idle, false, false), Pace::Ambient60);
        assert_eq!(p(AMBIENT_WINDOW_MS - 1, Conn::Idle, false, false), Pace::Ambient60);
        assert_eq!(p(AMBIENT_WINDOW_MS, Conn::Idle, false, false), Pace::IdlePaused);
        // Caret/search and tunnel states never pause.
        assert_eq!(p(60_000, Conn::Idle, true, false), Pace::Ambient60);
        assert_eq!(p(60_000, Conn::Idle, false, true), Pace::Ambient60);
        assert_eq!(p(60_000, Conn::Starting, false, false), Pace::Ambient60);
        assert_eq!(p(60_000, Conn::Running, false, false), Pace::Ambient15);
    }

    #[test]
    fn frame_intervals() {
        assert_eq!(frame_interval(Pace::Active120, true), Some(Duration::ZERO));
        assert_eq!(
            frame_interval(Pace::Active120, false),
            Some(Duration::from_micros(8_333))
        );
        assert_eq!(
            frame_interval(Pace::Ambient60, true),
            Some(Duration::from_micros(16_667))
        );
        assert_eq!(
            frame_interval(Pace::Ambient30, true),
            Some(Duration::from_micros(33_333))
        );
        assert_eq!(
            frame_interval(Pace::Ambient15, true),
            Some(Duration::from_micros(66_667))
        );
        assert_eq!(frame_interval(Pace::IdlePaused, true), None);
    }

    #[test]
    fn poll_intervals_back_off_when_idle() {
        assert_eq!(poll_interval_ms(Conn::Starting, Tab::Home, false), 250);
        assert_eq!(poll_interval_ms(Conn::Running, Tab::Home, false), 500);
        assert_eq!(poll_interval_ms(Conn::Running, Tab::Log, false), 500);
        assert_eq!(poll_interval_ms(Conn::Idle, Tab::Log, false), 1_000);
        assert_eq!(poll_interval_ms(Conn::Idle, Tab::Log, true), 5_000);
        assert_eq!(poll_interval_ms(Conn::Idle, Tab::Home, false), 5_000);
        assert_eq!(poll_interval_ms(Conn::Idle, Tab::Settings, true), 5_000);
    }
}
