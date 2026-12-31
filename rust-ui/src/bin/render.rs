//! Desktop render tool: same Rust UI code as Android -> PNG screenshots
//! and raw RGBA frames (120fps tour). Proof state seeded (simulate).

use std::io::Write;
use zed_rust_ui::canvas::{Canvas, Upscaler};
use zed_rust_ui::canvas::{Color, Rect, Weight};
use zed_rust_ui::model::Accent;
use zed_rust_ui::ui::{draw_icon, App, Tab, ACCENT_CORAL, ICON_SHEET};

fn advance(app: &mut App, seconds: f32) {
    for _ in 0..(seconds * 120.0) as usize {
        app.update(1.0 / 120.0);
    }
}

fn save_png(cv: &Canvas, path: &str) {
    let file = std::fs::File::create(path).expect("create png");
    let w = std::io::BufWriter::new(file);
    let mut enc = png::Encoder::new(w, cv.w as u32, cv.h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    let mut bytes = Vec::with_capacity(cv.px.len() * 4);
    for p in &cv.px {
        bytes.extend_from_slice(&p.to_le_bytes());
    }
    writer.write_image_data(&bytes).unwrap();
    println!("wrote {path}");
}

fn seeded() -> App {
    let mut app = App::new();
    app.simulate = true;
    app.log.push_block("tunnel up (proxy 127.0.0.1:43117, CA ca.crt.pem)\nCONNECT example.com -> direct (SNI shield ready)");
    app
}

fn shot(name: &str, out_dir: &str, setup: impl Fn(&mut App)) {
    let mut app = seeded();
    setup(&mut app);
    let mut cv = Canvas::new(1080, 2400);
    app.draw(&mut cv);
    app.draw(&mut cv);
    save_png(&cv, &format!("{out_dir}/zed-rust7-{name}.png"));
}

fn tap(app: &mut App, x: f32, y: f32) {
    app.touch_down(x, y);
    advance(app, 0.09);
    app.touch_up(x, y);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(|s| s.as_str()).unwrap_or("shots");
    match mode {
        "shots" => {
            let out = args.get(2).map(|s| s.as_str()).unwrap_or(".");
            shot("home", out, |app| {
                advance(app, 3.0);
                app.settle();
            });
            shot("home-connected", out, |app| {
                app.tap_connect();
                advance(app, 3.0);
                app.settle();
            });
            shot("home-light", out, |app| {
                app.settings.dark = false;
                advance(app, 3.0);
                app.settle();
            });
            shot("log", out, |app| {
                advance(app, 3.0);
                app.select_tab(Tab::Log);
                advance(app, 2.0);
                app.settle();
            });
            shot("settings", out, |app| {
                advance(app, 3.0);
                app.select_tab(Tab::Settings);
                advance(app, 2.0);
                app.settle();
            });
            shot("settings-light", out, |app| {
                app.settings.dark = false;
                advance(app, 3.0);
                app.select_tab(Tab::Settings);
                advance(app, 2.0);
                app.settle();
            });
            shot("about", out, |app| {
                advance(app, 3.0);
                app.select_tab(Tab::About);
                advance(app, 2.0);
                app.settle();
            });
            shot("about-light", out, |app| {
                app.settings.dark = false;
                advance(app, 3.0);
                app.select_tab(Tab::About);
                advance(app, 2.0);
                app.settle();
            });
            // animation phase proofs
            shot("phase-entrance-150", out, |app| advance(app, 0.15));
            shot("phase-entrance-500", out, |app| advance(app, 0.5));
            shot("phase-entrance-1100", out, |app| advance(app, 1.1));
            shot("phase-tab-mid", out, |app| {
                advance(app, 3.0);
                app.settle();
                app.select_tab(Tab::Settings);
                advance(app, 0.32);
            });
            shot("phase-expand-mid", out, |app| {
                advance(app, 3.0);
                app.select_tab(Tab::Settings);
                advance(app, 2.0);
                app.settle();
                let mut cv = Canvas::new(1080, 2400);
                app.draw(&mut cv);
                tap(app, 180.0, 405.0);
                advance(app, 0.16);
            });
        }
        "windows-shots" => {
            // Windows v1 proof: same UI code, desktop section on,
            // window size 420x860 rendered at 2x (840x1720).
            let out = args.get(2).map(|s| s.as_str()).unwrap_or(".");
            let wshot = |name: &str, setup: &dyn Fn(&mut App)| {
                let mut app = seeded();
                app.load_desktop(true, 8080);
                app.ca_installed = true;
                setup(&mut app);
                let mut cv = Canvas::new(840, 1720);
                app.draw(&mut cv);
                app.draw(&mut cv);
                save_png(&cv, &format!("{out}/zed-windows-{name}.png"));
            };
            wshot("home", &|app| { advance(app, 3.0); app.settle(); });
            wshot("home-light", &|app| { app.settings.dark = false; advance(app, 3.0); app.settle(); });
            wshot("log", &|app| { advance(app, 3.0); app.select_tab(Tab::Log); advance(app, 2.0); app.settle(); });
            wshot("settings", &|app| { advance(app, 3.0); app.select_tab(Tab::Settings); advance(app, 2.0); app.settle(); });
            wshot("settings-light", &|app| { app.settings.dark = false; advance(app, 3.0); app.select_tab(Tab::Settings); advance(app, 2.0); app.settle(); });
            wshot("about", &|app| { advance(app, 3.0); app.select_tab(Tab::About); advance(app, 2.0); app.settle(); });
        }
        "windows-video" => {
            // 15s true 120fps, 840x1720, raw RGBA to stdout.
            let mut app = seeded();
            app.load_desktop(true, 8080);
            app.ca_installed = true;
            app.log.clear();
            let mut cv = Canvas::new(840, 1720);
            let stdout = std::io::stdout();
            let mut out = std::io::BufWriter::with_capacity(1 << 20, stdout.lock());
            let fps = 120.0f32;
            let total = (15.0 * fps) as usize;
            let mut bytes = vec![0u8; cv.px.len() * 4];
            for frame in 0..total {
                let t = frame as f32 / fps;
                let at = |s: f32| frame == (s * fps) as usize;
                if at(2.2) { app.tap_connect(); }
                else if at(4.6) { app.tap_connect(); }
                else if at(5.4) { app.select_tab(Tab::Settings); }
                else if at(7.6) { app.wheel_scroll(260.0); }
                else if at(8.6) { app.wheel_scroll(260.0); }
                else if at(9.8) { app.select_tab(Tab::About); }
                else if at(12.2) { app.select_tab(Tab::Log); }
                else if at(13.4) { app.select_tab(Tab::Home); }
                let _ = t;
                app.update(1.0 / fps);
                app.draw(&mut cv);
                for (i, p) in cv.px.iter().enumerate() {
                    bytes[i * 4..i * 4 + 4].copy_from_slice(&p.to_le_bytes());
                }
                out.write_all(&bytes).unwrap();
            }
            out.flush().unwrap();
        }

        "windows2-shots" => {
            // Windows v2 wide desktop proof: 1180x760 design at 2x.
            let out = args.get(2).map(|s| s.as_str()).unwrap_or(".");
            let wshot = |name: &str, setup: &dyn Fn(&mut App)| {
                let mut app = seeded();
                app.load_desktop(true, 8080);
                app.set_wide(true);
                app.ca_installed = true;
                setup(&mut app);
                let mut cv = Canvas::new(2360, 1520);
                cv.set_design_width(1180.0);
                app.draw(&mut cv);
                app.draw(&mut cv);
                save_png(&cv, &format!("{out}/zed-windows2-{name}.png"));
            };
            wshot("home", &|app| { advance(app, 3.0); app.settle(); });
            wshot("home-connected", &|app| { app.tap_connect(); advance(app, 3.0); app.settle(); });
            wshot("home-light", &|app| { app.settings.dark = false; advance(app, 3.0); app.settle(); });
            wshot("log", &|app| { advance(app, 3.0); app.select_tab(Tab::Log); advance(app, 2.0); app.settle(); });
            wshot("settings", &|app| { advance(app, 3.0); app.select_tab(Tab::Settings); advance(app, 2.0); app.settle(); });
            wshot("settings-light", &|app| { app.settings.dark = false; advance(app, 3.0); app.select_tab(Tab::Settings); advance(app, 2.0); app.settle(); });
            wshot("about", &|app| { advance(app, 3.0); app.select_tab(Tab::About); advance(app, 2.0); app.settle(); });
        }
        "windows2-video" => {
            // 15s true 120fps wide tour, 1180x760, raw RGBA stdout.
            let mut app = seeded();
            app.load_desktop(true, 8080);
            app.set_wide(true);
            app.ca_installed = true;
            app.log.clear();
            let mut cv = Canvas::new(1180, 760);
            cv.set_design_width(1180.0);
            let stdout = std::io::stdout();
            let mut out = std::io::BufWriter::with_capacity(1 << 20, stdout.lock());
            let fps = 120.0f32;
            let total = (15.0 * fps) as usize;
            let mut bytes = vec![0u8; cv.px.len() * 4];
            for frame in 0..total {
                let at = |s: f32| frame == (s * fps) as usize;
                if at(2.2) { app.tap_connect(); }
                else if at(4.6) { app.tap_connect(); }
                else if at(5.4) { app.select_tab(Tab::Settings); }
                else if at(7.6) { app.wheel_scroll(300.0); }
                else if at(8.6) { app.wheel_scroll(-300.0); }
                else if at(9.8) { app.select_tab(Tab::About); }
                else if at(12.2) { app.select_tab(Tab::Log); }
                else if at(13.4) { app.select_tab(Tab::Home); }
                app.update(1.0 / fps);
                app.draw(&mut cv);
                for (i, p) in cv.px.iter().enumerate() {
                    bytes[i * 4..i * 4 + 4].copy_from_slice(&p.to_le_bytes());
                }
                out.write_all(&bytes).unwrap();
            }
            out.flush().unwrap();
        }
        "windows3-shots" => {
            // Windows v3 proof: TabReveal wave + polished sidebar.
            let out = args.get(2).map(|s| s.as_str()).unwrap_or(".");
            let mk = |dark: bool, accent: Accent| {
                let mut app = seeded();
                app.load_desktop(true, 8080);
                app.set_wide(true);
                app.ca_installed = true;
                app.settings.dark = dark;
                app.settings.accent = accent;
                advance(&mut app, 3.0);
                app.settle();
                app
            };
            let wshot = |name: &str, app: &mut App| {
                let mut cv = Canvas::new(2360, 1520);
                cv.set_design_width(1180.0);
                app.draw(&mut cv);
                app.draw(&mut cv);
                save_png(&cv, &format!("{out}/zed-windows3-{name}.png"));
            };
            wshot("home", &mut mk(true, Accent::Coral));
            {
                let mut app = mk(true, Accent::Coral);
                app.select_tab(Tab::Settings);
                advance(&mut app, 2.0);
                app.settle();
                wshot("settings", &mut app);
            }
            {
                let mut app = mk(false, Accent::IconBlue);
                app.select_tab(Tab::About);
                advance(&mut app, 2.0);
                app.settle();
                wshot("about-blue-light", &mut app);
            }
            // transition phase strip: Home->Settings wave at
            // 0/150/300/450/600/750/900ms, tiles 590x380 (0.5x).
            {
                let phases = [0u32, 150, 300, 450, 600, 750, 900];
                let (tw, th) = (590usize, 380usize);
                let mut strip = Canvas::new(tw * 4, th * 2 + 88);
                strip.set_design_width(1180.0);
                strip.clear(Color::rgb(10, 10, 12));
                for (i, ms) in phases.iter().enumerate() {
                    let mut app = mk(true, Accent::Coral);
                    // settle() snapped pill home; wave from sidebar item
                    app.select_tab(Tab::Settings);
                    advance(&mut app, *ms as f32 / 1000.0);
                    let mut cv = Canvas::new(tw, th);
                    cv.set_design_width(1180.0);
                    app.draw(&mut cv);
                    let (ox, oy) = ((i % 4) * tw, (i / 4) * (th + 44));
                    for y in 0..th {
                        strip.px[(oy + y) * strip.w + ox..(oy + y) * strip.w + ox + tw]
                            .copy_from_slice(&cv.px[y * tw..y * tw + tw]);
                    }
                    // label under tile (strip scale 2: tile = 295x190dp)
                    let lx = (i % 4) as f32 * 295.0 + 8.0;
                    let ly = (i / 4) as f32 * 212.0 + 190.0 + 16.0;
                    strip.text(
                        &format!("{ms} ms"),
                        lx,
                        ly,
                        13.0,
                        Weight::SemiBold,
                        Color::rgb(245, 245, 247),
                        0.0,
                    );
                }
                save_png(&strip, &format!("{out}/zed-windows3-transition.png"));
            }
        }
        "windows3-video" => {
            // 15s true 120fps wide tour: sidebar hover, wave tab
            // changes every direction, rapid clicks mid-wave,
            // same-tab click (no wave), Settings scroll, About.
            let mut app = seeded();
            app.load_desktop(true, 8080);
            app.set_wide(true);
            app.ca_installed = true;
            app.log.clear();
            advance(&mut app, 3.0);
            app.settle();
            let mut cv = Canvas::new(1180, 760);
            cv.set_design_width(1180.0);
            app.draw(&mut cv);
            let stdout = std::io::stdout();
            let mut out = std::io::BufWriter::with_capacity(1 << 20, stdout.lock());
            let fps = 120.0f32;
            let total = (15.0 * fps) as usize;
            let mut bytes = vec![0u8; cv.px.len() * 4];
            // sidebar item centres (side=259.6 at 1180 wide)
            let item = |i: f32| (130.0f32, 122.0 + 62.0 * i + 27.0);
            for frame in 0..total {
                let t = frame as f32 / fps;
                let at = |s: f32| frame == (s * fps) as usize;
                // hover sweep down the sidebar, then click Settings
                if (0.6..1.8).contains(&t) {
                    let f = (t - 0.6) / 1.2;
                    app.hover_move(130.0, 149.0 + 186.0 * f);
                }
                for (when, i) in [(2.0f32, 2.0f32), (4.2, 3.0), (6.4, 1.0), (8.6, 0.0)] {
                    if at(when) { let (x, y) = item(i); app.hover_move(x, y); app.touch_down(x, y); }
                    if at(when + 0.12) { let (x, y) = item(i); app.touch_up(x, y); }
                }
                // rapid clicks mid-wave: Settings -> About -> Home
                if at(10.6) { let (x, y) = item(2.0); app.touch_down(x, y); }
                if at(10.72) { let (x, y) = item(2.0); app.touch_up(x, y); }
                if at(10.97) { let (x, y) = item(3.0); app.touch_down(x, y); }
                if at(11.09) { let (x, y) = item(3.0); app.touch_up(x, y); }
                if at(11.34) { let (x, y) = item(0.0); app.touch_down(x, y); }
                if at(11.46) { let (x, y) = item(0.0); app.touch_up(x, y); }
                // same-tab click: gesture only, no wave
                if at(13.2) { let (x, y) = item(0.0); app.touch_down(x, y); }
                if at(13.32) { let (x, y) = item(0.0); app.touch_up(x, y); }
                if at(14.2) { app.hover_move(700.0, 400.0); }
                app.update(1.0 / fps);
                app.draw(&mut cv);
                for (i, p) in cv.px.iter().enumerate() {
                    bytes[i * 4..i * 4 + 4].copy_from_slice(&p.to_le_bytes());
                }
                out.write_all(&bytes).unwrap();
            }
            out.flush().unwrap();
            eprintln!("windows3 tour done");
        }
        "phases" => {
            // TabReveal phase proof: Home->Settings, Settings->About at
            // 0/150/300/450/600/750/900ms after the tap (select_tab is
            // the touch-up moment, same as original onSelect).
            let out = args.get(2).map(|s| s.as_str()).unwrap_or(".");
            for (label, from, to) in [
                ("home-settings", Tab::Home, Tab::Settings),
                ("settings-about", Tab::Settings, Tab::About),
            ] {
                for ms in [0u32, 150, 300, 450, 600, 750, 900] {
                    let mut app = seeded();
                    advance(&mut app, 3.0);
                    if from != Tab::Home {
                        app.select_tab(from);
                        advance(&mut app, 2.0);
                    }
                    app.settle();
                    // settle() snaps pill to current tab; ensure from-tab
                    app.select_tab(to);
                    advance(&mut app, ms as f32 / 1000.0);
                    let mut cv = Canvas::new(720, 1600);
                    app.draw(&mut cv);
                    save_png(&cv, &format!("{out}/rust7-{label}-{ms}.png"));
                }
            }
        }
        "transition-video" => {
            // 26s true 120fps focused transition tour: slow tab taps
            // every direction, same-tab retap, rapid taps mid-wave,
            // pill drags (change + return), Actions-row tap.
            let mut app = seeded();
            advance(&mut app, 3.0);
            app.settle();
            let mut cv = Canvas::new(720, 1600);
            let stdout = std::io::stdout();
            let mut out = std::io::BufWriter::with_capacity(1 << 20, stdout.lock());
            let fps = 120.0f32;
            let total = (26.0 * fps) as usize;
            // TRANS_START=<sec>: simulate but skip drawing before it
            // (tail re-render for splicing).
            let skip_until = std::env::var("TRANS_START")
                .ok()
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(0.0);
            let mut bytes = vec![0u8; cv.px.len() * 4];
            // navbar segment centres (dp): bar x22 w316 seg79, cy=dh-47=753
            let seg_x = |i: f32| 22.0 + 79.0 * i + 39.5;
            for frame in 0..total {
                let t = frame as f32 / fps;
                let at = |s: f32| frame == (s * fps) as usize;
                // slow taps: Home->Log->Settings->About->Home
                for (when, i) in [(1.0f32, 1.0f32), (3.4, 2.0), (5.8, 3.0), (8.2, 0.0)] {
                    if at(when) {
                        app.touch_down(seg_x(i), 753.0);
                    }
                    if at(when + 0.12) {
                        app.touch_up(seg_x(i), 753.0);
                    }
                }
                // same-tab retap (no wave in original)
                if at(10.6) { app.touch_down(seg_x(0.0), 753.0); }
                if at(10.72) { app.touch_up(seg_x(0.0), 753.0); }
                // rapid taps mid-wave: Settings, then About at +250ms,
                // then Home at +250ms (finish() interruption)
                if at(12.0) { app.touch_down(seg_x(2.0), 753.0); }
                if at(12.12) { app.touch_up(seg_x(2.0), 753.0); }
                if at(12.37) { app.touch_down(seg_x(3.0), 753.0); }
                if at(12.49) { app.touch_up(seg_x(3.0), 753.0); }
                if at(12.74) { app.touch_down(seg_x(0.0), 753.0); }
                if at(12.86) { app.touch_up(seg_x(0.0), 753.0); }
                // pill drag Home->Settings (slow drag, release past 30%)
                if at(15.0) { app.touch_down(seg_x(0.0), 753.0); }
                if (15.0..16.2).contains(&t) {
                    let f = (t - 15.0) / 1.2;
                    app.touch_move(seg_x(0.0) + 158.0 * f, 753.0);
                }
                if at(16.2) { app.touch_up(seg_x(0.0) + 158.0, 753.0); }
                // pill drag Settings->About a little, release <30% (return)
                if at(18.6) { app.touch_down(seg_x(2.0), 753.0); }
                if (18.6..19.4).contains(&t) {
                    let f = (t - 18.6) / 0.8;
                    app.touch_move(seg_x(2.0) + 18.0 * f, 753.0);
                }
                if at(19.4) { app.touch_up(seg_x(2.0) + 18.0, 753.0); }
                // back Home, scroll to Actions, tap Settings row
                if at(21.0) { app.touch_down(seg_x(0.0), 753.0); }
                if at(21.12) { app.touch_up(seg_x(0.0), 753.0); }
                if at(22.6) { app.touch_down(180.0, 600.0); }
                if (22.6..23.1).contains(&t) {
                    let f = (t - 22.6) / 0.5;
                    app.touch_move(180.0, 600.0 - 190.0 * f);
                }
                if at(23.1) { app.touch_up(180.0, 410.0); }
                if at(23.8) { app.touch_down(180.0, 438.0); }
                if at(23.92) { app.touch_up(180.0, 438.0); }
                app.update(1.0 / fps);
                if t < skip_until {
                    continue;
                }
                app.draw(&mut cv);
                for (i, p) in cv.px.iter().enumerate() {
                    bytes[i * 4..i * 4 + 4].copy_from_slice(&p.to_le_bytes());
                }
                out.write_all(&bytes).unwrap();
            }
            out.flush().unwrap();
            eprintln!("transition tour done");
        }
        "icons" => {
            // Icon sheet: every capability glyph, dark + light rows,
            // large (selected/accent) + row-size chip (unselected).
            let out = args.get(2).map(|s| s.as_str()).unwrap_or(".");
            let mut cv = Canvas::new(1440, 4320); // 360x1080 dp @4x
            for (half, dark) in [(0.0f32, true), (540.0f32, false)] {
                let bg = if dark { Color::rgb(0, 0, 0) } else { Color::rgb(245, 245, 247) };
                let card = if dark { Color::rgb(14, 14, 16) } else { Color::rgb(255, 255, 255) };
                let fg = if dark { Color::rgb(245, 245, 247) } else { Color::rgb(17, 17, 20) };
                let sub = if dark { Color::rgb(142, 142, 150) } else { Color::rgb(99, 99, 107) };
                let icon_col = if dark { Color::rgb(216, 216, 222) } else { Color::rgb(58, 58, 64) };
                let chip = if dark { Color::rgba(255, 255, 255, 0x12) } else { Color::rgba(0, 0, 0, 0x0D) };
                let accent = ACCENT_CORAL;
                cv.rrect(Rect::new(0.0, half, 360.0, 540.0), 0.0, bg);
                cv.text(
                    if dark { "ZED icons — dark (large = selected, chip = row size)" } else { "ZED icons — light" },
                    12.0, half + 24.0, 13.0, Weight::Bold, fg, 0.0,
                );
                for (i, (icon, label)) in ICON_SHEET.iter().enumerate() {
                    let col = (i % 4) as f32;
                    let row = (i / 4) as f32;
                    let x = 8.0 + col * 87.0;
                    let y = half + 36.0 + row * 55.0;
                    cv.rrect(Rect::new(x, y, 83.0, 51.0), 10.0, card);
                    draw_icon(&mut cv, *icon, x + 20.0, y + 19.0, 30.0, accent, None);
                    let chip_r = Rect::new(x + 44.0, y + 3.0, 32.0, 32.0);
                    cv.rrect(chip_r, 9.0, chip);
                    draw_icon(&mut cv, *icon, chip_r.cx(), chip_r.cy(), 18.0, icon_col, None);
                    let (cap, meaning) = match label.split_once(" — ") {
                        Some((a, b)) => (a, b),
                        None => (*label, ""),
                    };
                    cv.text(cap, x + 6.0, y + 43.0, 8.6, Weight::Medium, fg, 0.0);
                    if !meaning.is_empty() {
                        cv.text(meaning, x + 6.0, y + 50.5, 7.2, Weight::Regular, sub, 0.0);
                    }
                }
            }
            save_png(&cv, &format!("{out}/zed-rust7-icon-sheet.png"));
        }
        "tour5" => {
            // 18s true 120fps: entrance, Start, Activity scroll, Log,
            // Settings scroll, About (model-33 logo tap), back Home.
            let mut app = seeded();
            let mut cv = Canvas::new(720, 1600);
            let stdout = std::io::stdout();
            let mut out = std::io::BufWriter::with_capacity(1 << 20, stdout.lock());
            let fps = 120.0f32;
            let total = (18.0 * fps) as usize;
            let mut bytes = vec![0u8; cv.px.len() * 4];
            let seg_x = |i: f32| 22.0 + 79.0 * i + 39.5;
            for frame in 0..total {
                let t = frame as f32 / fps;
                let at = |s: f32| frame == (s * fps) as usize;
                // Start button (home, dh=800 layout)
                if at(2.2) { app.touch_down(180.0, 588.0); }
                if at(2.35) { app.touch_up(180.0, 588.0); }
                // scroll home down to Activity, then back up
                if at(3.6) { app.touch_down(180.0, 620.0); }
                if (3.6..4.6).contains(&t) { app.touch_move(180.0, 620.0 - 340.0 * ((t - 3.6) / 1.0)); }
                if at(4.6) { app.touch_up(180.0, 280.0); }
                // Log tab
                if at(5.8) { app.touch_down(seg_x(1.0), 753.0); }
                if at(5.92) { app.touch_up(seg_x(1.0), 753.0); }
                // Settings tab + scroll through rows
                if at(7.6) { app.touch_down(seg_x(2.0), 753.0); }
                if at(7.72) { app.touch_up(seg_x(2.0), 753.0); }
                if at(8.8) { app.touch_down(180.0, 640.0); }
                if (8.8..10.4).contains(&t) { app.touch_move(180.0, 640.0 - 460.0 * ((t - 8.8) / 1.6)); }
                if at(10.4) { app.touch_up(180.0, 180.0); }
                // About tab, tap the model-33 logo (spin), scroll a little
                if at(11.4) { app.touch_down(seg_x(3.0), 753.0); }
                if at(11.52) { app.touch_up(seg_x(3.0), 753.0); }
                if at(13.0) { app.touch_down(180.0, 106.0); }
                if at(13.12) { app.touch_up(180.0, 106.0); }
                if at(14.6) { app.touch_down(180.0, 620.0); }
                if (14.6..15.6).contains(&t) { app.touch_move(180.0, 620.0 - 300.0 * ((t - 14.6) / 1.0)); }
                if at(15.6) { app.touch_up(180.0, 320.0); }
                // Home
                if at(16.4) { app.touch_down(seg_x(0.0), 753.0); }
                if at(16.52) { app.touch_up(seg_x(0.0), 753.0); }
                app.update(1.0 / fps);
                app.draw(&mut cv);
                for (i, p) in cv.px.iter().enumerate() {
                    bytes[i * 4..i * 4 + 4].copy_from_slice(&p.to_le_bytes());
                }
                out.write_all(&bytes).unwrap();
            }
            out.flush().unwrap();
            eprintln!("tour5 done, conn={:?}", app.conn);
        }
        "video" => {
            // 30s true 120fps, 720x1600, raw RGBA to stdout.
            let mut app = seeded();
            app.log.clear();
            let mut cv = Canvas::new(720, 1600);
            let stdout = std::io::stdout();
            let mut out = std::io::BufWriter::with_capacity(1 << 20, stdout.lock());
            let fps = 120.0f32;
            let total = (32.0 * fps) as usize;
            let mut bytes = vec![0u8; cv.px.len() * 4];
            for frame in 0..total {
                let t = frame as f32 / fps;
                let at = |s: f32| frame == (s * fps) as usize;
                if at(2.4) {
                    app.touch_down(180.0, 588.0);
                } else if at(2.55) {
                    app.touch_up(180.0, 588.0);
                } else if at(5.2) {
                    app.touch_down(180.0, 588.0);
                } else if at(5.35) {
                    app.touch_up(180.0, 588.0);
                } else if at(6.0) {
                    app.select_tab(Tab::Log);
                } else if at(8.0) {
                    app.select_tab(Tab::Settings);
                } else if at(9.8) {
                    app.touch_down(180.0, 405.0);
                } else if at(9.95) {
                    app.touch_up(180.0, 405.0);
                } else if at(11.2) {
                    // scroll fling down
                    app.touch_down(180.0, 620.0);
                } else if at(12.4) {
                    app.touch_up(180.0, 620.0);
                } else if at(14.6) {
                    app.touch_down(180.0, 300.0);
                } else if at(15.6) {
                    app.touch_up(180.0, 300.0);
                } else if at(16.8) {
                    app.select_tab(Tab::About);
                } else if at(19.6) {
                    app.touch_down(180.0, 620.0);
                } else if at(20.4) {
                    app.touch_up(180.0, 620.0);
                } else if at(21.4) {
                    app.select_tab(Tab::Settings);
                } else if at(22.9) {
                    app.touch_down(300.0, 285.0);
                } else if at(23.05) {
                    app.touch_up(300.0, 285.0);
                } else if at(24.4) {
                    app.select_tab(Tab::Home);
                } else if at(25.8) {
                    app.select_tab(Tab::Settings);
                } else if at(27.0) {
                    app.touch_down(300.0, 285.0);
                } else if at(27.15) {
                    app.touch_up(300.0, 285.0);
                } else if at(28.2) {
                    app.touch_down(180.0, 178.0);
                } else if at(28.35) {
                    app.touch_up(180.0, 178.0);
                } else if at(29.3) {
                    for c in "sni".chars() {
                        app.key_char(c);
                    }
                } else if at(30.6) {
                    app.touch_down(38.0, 26.0);
                } else if at(30.75) {
                    app.touch_up(38.0, 26.0);
                }
                // drag motions
                if (11.2..12.4).contains(&t) {
                    let f = (t - 11.2) / 1.2;
                    app.touch_move(180.0, 620.0 - 480.0 * f);
                }
                if (14.6..15.6).contains(&t) {
                    let f = (t - 14.6) / 1.0;
                    app.touch_move(180.0, 300.0 + 420.0 * f);
                }
                if (19.6..20.4).contains(&t) {
                    let f = (t - 19.6) / 0.8;
                    app.touch_move(180.0, 620.0 - 300.0 * f);
                }
                app.update(1.0 / fps);
                app.draw(&mut cv);
                for (i, p) in cv.px.iter().enumerate() {
                    bytes[i * 4..i * 4 + 4].copy_from_slice(&p.to_le_bytes());
                }
                out.write_all(&bytes).unwrap();
            }
            out.flush().unwrap();
            eprintln!("tour done, conn={:?}", app.conn);
        }
        "accent6" => {
            // v6 proof: accent picker + blue/coral sweep renders.
            let out = args.get(2).map(|s| s.as_str()).unwrap_or(".");
            let mk = |accent: Accent, dark: bool, tab: Tab| {
                let mut app = seeded();
                app.settings.accent = accent;
                app.settings.dark = dark;
                advance(&mut app, 3.0);
                if tab != Tab::Home {
                    app.select_tab(tab);
                    advance(&mut app, 2.0);
                }
                app.settle();
                app
            };
            let render_app = |app: &mut App, name: &str| {
                let mut cv = Canvas::new(1080, 2400);
                app.draw(&mut cv);
                app.draw(&mut cv);
                save_png(&cv, &format!("{out}/zed-rust7-{name}.png"));
            };
            render_app(&mut mk(Accent::Coral, true, Tab::Home), "home-coral");
            render_app(&mut mk(Accent::IconBlue, true, Tab::Home), "home-blue");
            render_app(&mut mk(Accent::IconBlue, false, Tab::Home), "home-blue-light");
            render_app(&mut mk(Accent::Coral, false, Tab::Home), "home-coral-light");
            render_app(&mut mk(Accent::IconBlue, true, Tab::Settings), "settings");
            render_app(&mut mk(Accent::Coral, true, Tab::Settings), "settings-coral");
            render_app(&mut mk(Accent::IconBlue, false, Tab::Settings), "settings-blue-light");
            render_app(&mut mk(Accent::IconBlue, true, Tab::About), "about-blue");
            render_app(&mut mk(Accent::Coral, true, Tab::About), "about-coral");
            render_app(&mut mk(Accent::IconBlue, true, Tab::Log), "log-blue");
            // connected (Stop button + status) in blue
            {
                let mut app = mk(Accent::IconBlue, true, Tab::Home);
                app.tap_connect();
                advance(&mut app, 2.0);
                app.settle();
                render_app(&mut app, "home-blue-connected");
            }
            // search page in blue (tap Find a setting row for real)
            {
                let mut app = mk(Accent::IconBlue, true, Tab::Settings);
                let mut cv = Canvas::new(1080, 2400);
                app.draw(&mut cv);
                tap(&mut app, 180.0, 176.0);
                advance(&mut app, 1.0);
                app.settle();
                render_app(&mut app, "search-blue");
            }
            // compare: Home coral (left) vs blue (right), dark, 720x1600 each
            {
                let mut halves: Vec<Vec<u32>> = Vec::new();
                for accent in [Accent::Coral, Accent::IconBlue] {
                    let mut app = mk(accent, true, Tab::Home);
                    let mut cv = Canvas::new(720, 1600);
                    app.draw(&mut cv);
                    app.draw(&mut cv);
                    halves.push(cv.px.clone());
                }
                let mut cv = Canvas::new(1440, 1600);
                for y in 0..1600usize {
                    cv.px[y * 1440..y * 1440 + 720].copy_from_slice(&halves[0][y * 720..y * 720 + 720]);
                    cv.px[y * 1440 + 720..y * 1440 + 1440].copy_from_slice(&halves[1][y * 720..y * 720 + 720]);
                }
                save_png(&cv, &format!("{out}/zed-rust7-compare-accent.png"));
            }
        }
        "tour6" => {
            // 15s true 120fps: Settings (coral) -> tap Icon Blue ->
            // tour Home/Log/About/Settings in blue -> tap Coral -> Home.
            let mut app = seeded();
            advance(&mut app, 3.0);
            app.select_tab(Tab::Settings);
            advance(&mut app, 2.0);
            app.settle();
            let mut cv = Canvas::new(720, 1600);
            app.draw(&mut cv); // register hit rects before first tap
            let stdout = std::io::stdout();
            let mut out = std::io::BufWriter::with_capacity(1 << 20, stdout.lock());
            let fps = 120.0f32;
            let total = (15.0 * fps) as usize;
            let mut bytes = vec![0u8; cv.px.len() * 4];
            let seg_x = |i: f32| 22.0 + 79.0 * i + 39.5;
            // picker rows (Settings, scroll 0): Coral centre y=342,
            // Icon Blue centre y=398 (verified from settings render)
            for frame in 0..total {
                let t = frame as f32 / fps;
                let at = |s: f32| frame == (s * fps) as usize;
                if at(1.2) { app.touch_down(180.0, 398.0); }
                if at(1.32) { app.touch_up(180.0, 398.0); }
                for (when, i) in [(3.0f32, 0.0f32), (5.0, 1.0), (7.0, 3.0), (9.2, 2.0), (12.8, 0.0)] {
                    if at(when) { app.touch_down(seg_x(i), 753.0); }
                    if at(when + 0.12) { app.touch_up(seg_x(i), 753.0); }
                }
                if at(11.0) { app.touch_down(180.0, 342.0); }
                if at(11.12) { app.touch_up(180.0, 342.0); }
                let _ = t;
                app.update(1.0 / fps);
                app.draw(&mut cv);
                for (i, p) in cv.px.iter().enumerate() {
                    bytes[i * 4..i * 4 + 4].copy_from_slice(&p.to_le_bytes());
                }
                out.write_all(&bytes).unwrap();
            }
            out.flush().unwrap();
            eprintln!("tour6 done, accent={:?}", app.settings.accent);
        }
        "light264" => {
            // 18s TRUE 264fps light-theme tour: every frame simulated
            // and drawn at 264fps (dt = 1/264), raw RGBA to stdout.
            // Entrance/Home (coral) -> Start -> Stop -> Log ->
            // Settings -> tap Icon Blue -> Settings scroll -> About
            // (marquee + logo tap + scroll) -> Home (blue, light).
            let mut app = seeded();
            app.settings.dark = false;
            app.settings.accent = Accent::Coral;
            let mut cv = Canvas::new(720, 1600);
            let stdout = std::io::stdout();
            let mut out = std::io::BufWriter::with_capacity(1 << 20, stdout.lock());
            let fps = 264.0f32;
            let total = (18.0 * fps) as usize;
            let mut bytes = vec![0u8; cv.px.len() * 4];
            let seg_x = |i: f32| 22.0 + 79.0 * i + 39.5;
            for frame in 0..total {
                let t = frame as f32 / fps;
                let at = |s: f32| frame == (s * fps) as usize;
                // Start / Stop (Home button, dh=800 layout)
                if at(2.2) { app.touch_down(180.0, 588.0); }
                if at(2.35) { app.touch_up(180.0, 588.0); }
                if at(4.0) { app.touch_down(180.0, 588.0); }
                if at(4.15) { app.touch_up(180.0, 588.0); }
                // Log, then Settings (wave transitions)
                if at(5.2) { app.touch_down(seg_x(1.0), 753.0); }
                if at(5.32) { app.touch_up(seg_x(1.0), 753.0); }
                if at(6.8) { app.touch_down(seg_x(2.0), 753.0); }
                if at(6.92) { app.touch_up(seg_x(2.0), 753.0); }
                // Accent switch coral -> Icon Blue in light Settings
                // (picker row centre y=398 at scroll 0)
                if at(8.4) { app.touch_down(180.0, 398.0); }
                if at(8.52) { app.touch_up(180.0, 398.0); }
                // Settings scroll down
                if at(9.6) { app.touch_down(180.0, 640.0); }
                if (9.6..10.8).contains(&t) {
                    app.touch_move(180.0, 640.0 - 420.0 * ((t - 9.6) / 1.2));
                }
                if at(10.8) { app.touch_up(180.0, 220.0); }
                // About: marquee, logo tap, small scroll
                if at(11.8) { app.touch_down(seg_x(3.0), 753.0); }
                if at(11.92) { app.touch_up(seg_x(3.0), 753.0); }
                if at(13.4) { app.touch_down(180.0, 106.0); }
                if at(13.52) { app.touch_up(180.0, 106.0); }
                if at(14.6) { app.touch_down(180.0, 620.0); }
                if (14.6..15.4).contains(&t) {
                    app.touch_move(180.0, 620.0 - 260.0 * ((t - 14.6) / 0.8));
                }
                if at(15.4) { app.touch_up(180.0, 360.0); }
                // Return Home (blue accent, light)
                if at(16.2) { app.touch_down(seg_x(0.0), 753.0); }
                if at(16.32) { app.touch_up(seg_x(0.0), 753.0); }
                app.update(1.0 / fps);
                app.draw(&mut cv);
                for (i, p) in cv.px.iter().enumerate() {
                    bytes[i * 4..i * 4 + 4].copy_from_slice(&p.to_le_bytes());
                }
                out.write_all(&bytes).unwrap();
            }
            out.flush().unwrap();
            eprintln!("light264 done, accent={:?}, dark={}", app.settings.accent, app.settings.dark);
        }
        "telegram7" => {
            // v7 proof: Telegram card dark/light/blue + home/settings.
            let out = args.get(2).map(|s| s.as_str()).unwrap_or(".");
            let about_with_card = |dark: bool, accent: Accent| {
                let mut app = seeded();
                app.settings.dark = dark;
                app.settings.accent = accent;
                advance(&mut app, 3.0);
                app.select_tab(Tab::About);
                advance(&mut app, 2.0);
                app.settle();
                // scroll until the Telegram row is comfortably visible
                let mut cv = Canvas::new(1080, 2400);
                for scroll in [0.0, 150.0, 300.0, 450.0, 600.0] {
                    app.set_scroll(Tab::About, scroll);
                    app.draw(&mut cv);
                    if let Some((_, y)) = app.hit_center("telegram-row") {
                        if (260.0..620.0).contains(&y) {
                            break;
                        }
                    }
                }
                let (x, y) = app.hit_center("telegram-row").expect("telegram row");
                tap(&mut app, x, y);
                advance(&mut app, 0.8);
                app.settle();
                assert!(app.telegram_open());
                app
            };
            let render_app = |app: &mut App, name: &str| {
                let mut cv = Canvas::new(1080, 2400);
                app.draw(&mut cv);
                app.draw(&mut cv);
                save_png(&cv, &format!("{out}/{name}.png"));
            };
            render_app(&mut about_with_card(true, Accent::Coral), "zed-rust7-telegram-card");
            render_app(&mut about_with_card(false, Accent::Coral), "zed-rust7-telegram-card-light");
            render_app(&mut about_with_card(true, Accent::IconBlue), "zed-rust7-telegram-card-blue");
            render_app(&mut about_with_card(false, Accent::IconBlue), "zed-rust7-telegram-card-blue-light");
            // home + settings (dark, coral default)
            {
                let mut app = seeded();
                advance(&mut app, 3.0);
                app.settle();
                render_app(&mut app, "zed-rust7-home");
            }
            {
                let mut app = seeded();
                advance(&mut app, 3.0);
                app.select_tab(Tab::Settings);
                advance(&mut app, 2.0);
                app.settle();
                render_app(&mut app, "zed-rust7-settings");
            }
            // blue sweep surfaces
            for (name, tab, dark) in [
                ("zed-rust7-sweep-home-blue", Tab::Home, true),
                ("zed-rust7-sweep-log-blue", Tab::Log, true),
                ("zed-rust7-sweep-about-blue", Tab::About, true),
                ("zed-rust7-sweep-settings-blue", Tab::Settings, true),
                ("zed-rust7-sweep-home-blue-light", Tab::Home, false),
                ("zed-rust7-sweep-about-blue-light", Tab::About, false),
            ] {
                let mut app = seeded();
                app.settings.accent = Accent::IconBlue;
                app.settings.dark = dark;
                advance(&mut app, 3.0);
                if tab != Tab::Home {
                    app.select_tab(tab);
                    advance(&mut app, 2.0);
                }
                app.settle();
                render_app(&mut app, name);
            }
        }
        "tour7" => {
            // 15s true 120fps: About -> tap Telegram -> card in ->
            // backdrop dismiss -> tap again -> press channel option
            // (press state held) -> release (toast + card out) ->
            // tap again -> Back dismiss -> hold.
            let mut app = seeded();
            advance(&mut app, 3.0);
            app.select_tab(Tab::About);
            advance(&mut app, 2.0);
            app.settle();
            let mut cv = Canvas::new(720, 1600);
            for scroll in [0.0, 150.0, 300.0, 450.0, 600.0] {
                app.set_scroll(Tab::About, scroll);
                app.draw(&mut cv);
                if let Some((_, y)) = app.hit_center("telegram-row") {
                    if (260.0..620.0).contains(&y) {
                        break;
                    }
                }
            }
            let stdout = std::io::stdout();
            let mut out = std::io::BufWriter::with_capacity(1 << 20, stdout.lock());
            let fps = 120.0f32;
            let total = (15.0 * fps) as usize;
            let mut bytes = vec![0u8; cv.px.len() * 4];
            for frame in 0..total {
                let t = frame as f32 / fps;
                let at = |s: f32| frame == (s * fps) as usize;
                let row = app.hit_center("telegram-row");
                let channel = app.hit_center("telegram-channel");
                if at(1.5) { if let Some((x, y)) = row { app.touch_down(x, y); } }
                if at(1.64) { if let Some((x, y)) = row { app.touch_up(x, y); } }
                // backdrop dismiss
                if at(4.2) { app.touch_down(180.0, 150.0); }
                if at(4.34) { app.touch_up(180.0, 150.0); }
                // open again
                if at(5.6) { if let Some((x, y)) = row { app.touch_down(x, y); } }
                if at(5.74) { if let Some((x, y)) = row { app.touch_up(x, y); } }
                // press + hold the channel option, then release
                if at(7.8) { if let Some((x, y)) = channel { app.touch_down(x, y); } }
                if at(8.5) { if let Some((x, y)) = channel { app.touch_up(x, y); } }
                // open a third time, dismiss with Back
                if at(10.4) { if let Some((x, y)) = row { app.touch_down(x, y); } }
                if at(10.54) { if let Some((x, y)) = row { app.touch_up(x, y); } }
                if at(12.6) { app.back(); }
                let _ = t;
                app.update(1.0 / fps);
                app.draw(&mut cv);
                for (i, p) in cv.px.iter().enumerate() {
                    bytes[i * 4..i * 4 + 4].copy_from_slice(&p.to_le_bytes());
                }
                out.write_all(&bytes).unwrap();
            }
            out.flush().unwrap();
            eprintln!("tour7 done, telegram_open={}", app.telegram_open());
        }

        "bench" => {
            // Frame-time benchmark at device resolution 1080x2400.
            fn run(name: &str, frames: usize, mut setup: impl FnMut(&mut App), mut step: impl FnMut(&mut App, usize)) {
                let mut app = seeded();
                advance(&mut app, 3.0);
                setup(&mut app);
                app.settle();
                let bw: usize = std::env::var("BENCH_W").ok().and_then(|v| v.parse().ok()).unwrap_or(1080);
                let bh: usize = std::env::var("BENCH_H").ok().and_then(|v| v.parse().ok()).unwrap_or(2400);
                let mut cv = Canvas::new(bw, bh);
                for i in 0..10 { step(&mut app, i); app.update(1.0/120.0); app.draw(&mut cv); }
                let mut times = Vec::with_capacity(frames);
                for i in 0..frames {
                    step(&mut app, i);
                    let t0 = std::time::Instant::now();
                    app.update(1.0/120.0);
                    app.draw(&mut cv);
                    times.push(t0.elapsed().as_secs_f64()*1000.0);
                }
                times.sort_by(|a,b| a.partial_cmp(b).unwrap());
                let avg = times.iter().sum::<f64>()/times.len() as f64;
                println!("{name}: avg {avg:.2}ms p50 {:.2}ms p95 {:.2}ms max {:.2}ms ({} frames)", times[times.len()/2], times[(times.len() as f64*0.95) as usize], times[times.len()-1], frames);
                std::hint::black_box(cv.px[12345]);
            }
            // entrance: fresh app each run, first 2.6s at 120fps
            {
                let mut app = seeded();
                let bw: usize = std::env::var("BENCH_W").ok().and_then(|v| v.parse().ok()).unwrap_or(1080);
                let bh: usize = std::env::var("BENCH_H").ok().and_then(|v| v.parse().ok()).unwrap_or(2400);
                let mut cv = Canvas::new(bw, bh);
                let mut times = Vec::new();
                for _ in 0..312 {
                    let t0 = std::time::Instant::now();
                    app.update(1.0/120.0);
                    app.draw(&mut cv);
                    times.push(t0.elapsed().as_secs_f64()*1000.0);
                }
                times.sort_by(|a,b| a.partial_cmp(b).unwrap());
                let avg = times.iter().sum::<f64>()/times.len() as f64;
                println!("entrance: avg {avg:.2}ms p50 {:.2}ms p95 {:.2}ms max {:.2}ms ({} frames)", times[times.len()/2], times[(times.len() as f64*0.95) as usize], times[times.len()-1], times.len());
            }
            run("idle-home", 120, |_| {}, |_,_| {});
            run("scroll-settings", 120, |app| { app.select_tab(Tab::Settings); advance(app, 2.0); },
                |app, i| { app.set_scroll(Tab::Settings, (i as f32 * 7.0) % 500.0); });
            run("tab-transition", 108, |_| {},
                |app, i| { if i % 54 == 0 { app.select_tab(if (i/54)%2==0 { Tab::Settings } else { Tab::Home }); } });
            for (sw, sh) in [(864usize, 1920usize), (670, 1488), (540, 1200)] {
                let src = vec![0xFF336699u32; sw * sh];
                let mut dst = vec![0u32; 1080 * 2400];
                let mut up = Upscaler::new(1080, 2400, sw, sh);
                let t0 = std::time::Instant::now();
                for _ in 0..60 {
                    up.upscale(&src, sw, sh, dst.as_mut_ptr(), 1080, 1080, 2400);
                }
                println!("upscale {sw}x{sh}->1080x2400: avg {:.2}ms", t0.elapsed().as_secs_f64()*1000.0/60.0);
                std::hint::black_box(dst[999]);
            }
            run("about-marquee", 120, |app| { app.select_tab(Tab::About); advance(app, 2.0); }, |_,_| {});
            run("telegram-card", 60, |app| {
                app.select_tab(Tab::About); advance(app, 2.0);
                let mut cv = Canvas::new(1080, 2400);
                for scroll in [0.0,150.0,300.0,450.0,600.0] {
                    app.set_scroll(Tab::About, scroll); app.draw(&mut cv);
                    if let Some((_,y)) = app.hit_center("telegram-row") { if (260.0..620.0).contains(&y) { break; } }
                }
                let (x,y) = app.hit_center("telegram-row").unwrap();
                tap(app, x, y); advance(app, 0.8);
            }, |_,_| {});
        }

        "shots9" => {
            let out = args.get(2).map(|s| s.as_str()).unwrap_or(".");
            for (name, tab) in [("home", Tab::Home), ("settings", Tab::Settings)] {
                let mut app = seeded();
                advance(&mut app, 3.0);
                if tab != Tab::Home { app.select_tab(tab); advance(&mut app, 2.0); }
                app.settle();
                let mut cv = Canvas::new(1080, 2400);
                app.draw(&mut cv);
                app.draw(&mut cv);
                save_png(&cv, &format!("{out}/zed-rust9-{name}.png"));
            }
        }
        "shots10" => {
            let out = args.get(2).map(|s| s.as_str()).unwrap_or(".");
            for (name, tab) in [("home", Tab::Home), ("settings", Tab::Settings)] {
                let mut app = seeded();
                advance(&mut app, 3.0);
                if tab != Tab::Home { app.select_tab(tab); advance(&mut app, 2.0); }
                app.settle();
                let mut cv = Canvas::new(1080, 2400);
                app.draw(&mut cv);
                app.draw(&mut cv);
                save_png(&cv, &format!("{out}/zed-rust10-{name}.png"));
            }
        }
        "bench10" => {
            // CPU cost of the v10 GPU path per frame: scene-layer
            // raster at 720x1600 (what the CPU still does) + visual
            // key + a staging memcpy standing in for texture upload.
            // Compositing itself (upscale/wave/blur/ring) is GPU.
            fn run10(name: &str, frames: usize, mut setup: impl FnMut(&mut App), mut step: impl FnMut(&mut App, usize), layer: &str) {
                let mut app = seeded();
                advance(&mut app, 3.0);
                setup(&mut app);
                let mut cv = Canvas::new(720, 1600);
                let mut staging = vec![0u32; 720 * 1600];
                for i in 0..10 { step(&mut app, i); app.update(1.0/120.0); app.draw_gpu_main(&mut cv, false); }
                let mut times = Vec::with_capacity(frames);
                for i in 0..frames {
                    step(&mut app, i);
                    let t0 = std::time::Instant::now();
                    app.update(1.0/120.0);
                    std::hint::black_box(app.visual_key());
                    match layer {
                        "card" => app.draw_gpu_card_rest(&mut cv),
                        "old" => app.draw_gpu_old(&mut cv),
                        "none-key" => {}
                        _ => app.draw_gpu_main(&mut cv, false),
                    }
                    if layer != "none-key" {
                        staging.copy_from_slice(&cv.px);
                    }
                    times.push(t0.elapsed().as_secs_f64()*1000.0);
                }
                times.sort_by(|a,b| a.partial_cmp(b).unwrap());
                let avg = times.iter().sum::<f64>()/times.len() as f64;
                println!("gpu-{name}: avg {avg:.2}ms p50 {:.2}ms p95 {:.2}ms max {:.2}ms ({} frames)", times[times.len()/2], times[(times.len() as f64*0.95) as usize], times[times.len()-1], frames);
                std::hint::black_box(staging[12345]);
            }
            // entrance: fresh app, first 2.6s
            {
                let mut app = seeded();
                let mut cv = Canvas::new(720, 1600);
                let mut staging = vec![0u32; 720 * 1600];
                let mut times = Vec::new();
                for _ in 0..312 {
                    let t0 = std::time::Instant::now();
                    app.update(1.0/120.0);
                    std::hint::black_box(app.visual_key());
                    app.draw_gpu_main(&mut cv, false);
                    staging.copy_from_slice(&cv.px);
                    times.push(t0.elapsed().as_secs_f64()*1000.0);
                }
                times.sort_by(|a,b| a.partial_cmp(b).unwrap());
                let avg = times.iter().sum::<f64>()/times.len() as f64;
                println!("gpu-entrance: avg {avg:.2}ms p50 {:.2}ms p95 {:.2}ms max {:.2}ms ({} frames)", times[times.len()/2], times[(times.len() as f64*0.95) as usize], times[times.len()-1], times.len());
                std::hint::black_box(staging[999]);
            }
            run10("idle-home-cached-key-only", 120, |app| { app.settle(); }, |_,_| {}, "none-key");
            run10("scroll-settings", 120, |app| { app.select_tab(Tab::Settings); advance(app, 2.0); app.settle(); },
                |app, i| { app.set_scroll(Tab::Settings, (i as f32 * 7.0) % 500.0); }, "main");
            run10("wave-new-scene", 108, |_| {},
                |app, i| { if i % 54 == 0 { app.select_tab(if (i/54)%2==0 { Tab::Settings } else { Tab::Home }); } }, "main");
            run10("about-marquee", 120, |app| { app.select_tab(Tab::About); advance(app, 2.0); }, |_,_| {}, "main");
            run10("telegram-card-layer", 60, |app| {
                app.select_tab(Tab::About); advance(app, 2.0); app.settle();
            }, |_,_| {}, "card");
        }
        "shots11" => {
            // v11 sharpness proof at native 1080x2400 (settled scene
            // width = device width), plus the v10 settled/active
            // widths GPU-upscaled to 1080 for a pixel diff.
            let out = args.get(2).map(|s| s.as_str()).unwrap_or(".");
            let render_app = |app: &mut App, name: &str| {
                let mut cv = Canvas::new(1080, 2400);
                app.draw(&mut cv);
                app.draw(&mut cv);
                save_png(&cv, &format!("{out}/zed-rust11-{name}.png"));
            };
            {
                let mut app = seeded();
                advance(&mut app, 3.0);
                app.settle();
                render_app(&mut app, "home");
                // Same settled home rasterised at the v10 widths and
                // bilinear-upscaled to 1080x2400 (what the GPU did).
                for (w, h, name) in [(720usize, 1600usize, "home-720up"), (600, 1333, "home-600up")] {
                    let mut small = Canvas::new(w, h);
                    app.draw(&mut small);
                    app.draw(&mut small);
                    let mut big = Canvas::new(1080, 2400);
                    let mut up = Upscaler::new(1080, 2400, w, h);
                    up.upscale(&small.px, w, h, big.px.as_mut_ptr(), 1080, 1080, 2400);
                    save_png(&big, &format!("{out}/zed-rust11-{name}.png"));
                }
            }
            {
                let mut app = seeded();
                advance(&mut app, 3.0);
                app.select_tab(Tab::Settings);
                advance(&mut app, 2.0);
                app.settle();
                render_app(&mut app, "settings");
            }
            {
                // Settings scrolled so the Fallback SNI field is
                // comfortably on screen, then tapped for real:
                // editing state with caret (time fraction ~0.43, so
                // the 0.55-duty caret is in its visible phase).
                let mut app = seeded();
                advance(&mut app, 3.0);
                app.select_tab(Tab::Settings);
                advance(&mut app, 2.0);
                app.settle();
                let mut cv = Canvas::new(1080, 2400);
                for scroll in [0.0, 100.0, 200.0, 300.0, 400.0] {
                    app.set_scroll(Tab::Settings, scroll);
                    app.draw(&mut cv);
                    if let Some((_, y)) = app.hit_center("sni-field") {
                        if (300.0..520.0).contains(&y) {
                            break;
                        }
                    }
                }
                let (x, y) = app.hit_center("sni-field").expect("sni field");
                println!("sni-edit: field centre dp ({x:.0},{y:.0})");
                tap(&mut app, x, y);
                advance(&mut app, 0.35);
                assert!(app.text_input_active(), "tapping the SNI field edits it");
                render_app(&mut app, "sni-edit");
            }
        }
        "shots12" => {
            // v12 proof: Settings (unchanged look) + SNI edit
            // reached by tapping the Home "SNI shield host" row
            // (the new v12 path), at native 1080x2400.
            let out = args.get(2).map(|s| s.as_str()).unwrap_or(".");
            let render_app = |app: &mut App, name: &str| {
                let mut cv = Canvas::new(1080, 2400);
                app.draw(&mut cv);
                app.draw(&mut cv);
                save_png(&cv, &format!("{out}/zed-rust12-{name}.png"));
            };
            {
                let mut app = seeded();
                advance(&mut app, 3.0);
                app.select_tab(Tab::Settings);
                advance(&mut app, 2.0);
                app.settle();
                render_app(&mut app, "settings");
            }
            {
                let mut app = seeded();
                advance(&mut app, 3.0);
                app.settle();
                let mut cv = Canvas::new(1080, 2400);
                app.draw(&mut cv);
                let (x, y) = app.hit_center("home-sni").expect("home SNI row");
                println!("sni-edit: home SNI row centre dp ({x:.0},{y:.0})");
                tap(&mut app, x, y);
                advance(&mut app, 0.6);
                app.draw(&mut cv); // refresh field rect
                app.update(1.0 / 120.0); // consume pending scroll
                advance(&mut app, 0.35);
                assert!(app.text_input_active(), "Home SNI tap starts editing");
                render_app(&mut app, "sni-edit");
            }
        }
        "bench11" => {
            // CPU cost per active frame at candidate scene widths on
            // a 1080x2400 window: update + visual_key + scene raster
            // + staging memcpy standing in for the glTexSubImage2D
            // upload (real upload also moves these bytes; the pure
            // memcpy line below separates that share). Budget for
            // 120fps is 8.33ms/frame total.
            fn report(name: &str, w: usize, h: usize, mut times: Vec<f64>) {
                times.sort_by(|a, b| a.partial_cmp(b).unwrap());
                let avg = times.iter().sum::<f64>() / times.len() as f64;
                println!(
                    "{name} {w}x{h} ({:.1}MB up): avg {avg:.2}ms p50 {:.2}ms p95 {:.2}ms max {:.2}ms ({} frames)",
                    (w * h * 4) as f64 / 1e6,
                    times[times.len() / 2],
                    times[(times.len() as f64 * 0.95) as usize],
                    times[times.len() - 1],
                    times.len()
                );
            }
            fn run11(name: &str, w: usize, frames: usize, mut setup: impl FnMut(&mut App), mut step: impl FnMut(&mut App, usize)) {
                let h = (w as f32 * 2400.0 / 1080.0).round() as usize;
                let mut app = seeded();
                advance(&mut app, 3.0);
                setup(&mut app);
                let mut cv = Canvas::new(w, h);
                let mut staging = vec![0u32; w * h];
                for i in 0..10 { step(&mut app, i); app.update(1.0/120.0); app.draw_gpu_main(&mut cv, false); }
                let mut times = Vec::with_capacity(frames);
                for i in 0..frames {
                    step(&mut app, i);
                    let t0 = std::time::Instant::now();
                    app.update(1.0/120.0);
                    std::hint::black_box(app.visual_key());
                    app.draw_gpu_main(&mut cv, false);
                    staging.copy_from_slice(&cv.px);
                    times.push(t0.elapsed().as_secs_f64()*1000.0);
                }
                report(name, w, h, times);
                std::hint::black_box(staging[12345]);
            }
            for w in [600usize, 720, 810, 900, 972, 1080] {
                let h = (w as f32 * 2400.0 / 1080.0).round() as usize;
                // pure staging memcpy (upload-byte proxy alone)
                {
                    let src = vec![0xFF336699u32; w * h];
                    let mut dst = vec![0u32; w * h];
                    let t0 = std::time::Instant::now();
                    for _ in 0..120 { dst.copy_from_slice(&src); }
                    println!("memcpy {w}x{h}: avg {:.2}ms", t0.elapsed().as_secs_f64()*1000.0/120.0);
                    std::hint::black_box(dst[999]);
                }
                // entrance: fresh app, first 2.6s at 120fps
                {
                    let mut app = seeded();
                    let mut cv = Canvas::new(w, h);
                    let mut staging = vec![0u32; w * h];
                    let mut times = Vec::new();
                    for _ in 0..312 {
                        let t0 = std::time::Instant::now();
                        app.update(1.0/120.0);
                        std::hint::black_box(app.visual_key());
                        app.draw_gpu_main(&mut cv, false);
                        staging.copy_from_slice(&cv.px);
                        times.push(t0.elapsed().as_secs_f64()*1000.0);
                    }
                    report("entrance", w, h, times);
                    std::hint::black_box(staging[999]);
                }
                run11("scroll-settings", w, 120,
                    |app| { app.select_tab(Tab::Settings); advance(app, 2.0); app.settle(); },
                    |app, i| { app.set_scroll(Tab::Settings, (i as f32 * 7.0) % 500.0); });
                run11("wave-new-scene", w, 108, |_| {},
                    |app, i| { if i % 54 == 0 { app.select_tab(if (i/54)%2==0 { Tab::Settings } else { Tab::Home }); } });
                run11("about-marquee", w, 120,
                    |app| { app.select_tab(Tab::About); advance(app, 2.0); }, |_,_| {});
                run11("idle-home-raster", w, 120, |app| { app.settle(); }, |_,_| {});
            }
            // Software fallback heavy-animation scale: full draw()
            // (wave composite) + CPU upscale to 1080x2400, 0.5x vs
            // 0.75x, to decide whether the fallback scale can rise.
            for (w, h) in [(540usize, 1200usize), (810, 1800)] {
                let mut app = seeded();
                advance(&mut app, 3.0);
                app.settle();
                let mut cv = Canvas::new(w, h);
                let mut dst = vec![0u32; 1080 * 2400];
                let mut up = Upscaler::new(1080, 2400, w, h);
                let mut times = Vec::new();
                for i in 0..108 {
                    if i % 54 == 0 { app.select_tab(if (i/54)%2==0 { Tab::Settings } else { Tab::Home }); }
                    let t0 = std::time::Instant::now();
                    app.update(1.0/120.0);
                    app.draw(&mut cv);
                    up.upscale(&cv.px, w, h, dst.as_mut_ptr(), 1080, 1080, 2400);
                    times.push(t0.elapsed().as_secs_f64()*1000.0);
                }
                report("software-heavy-wave+upscale", w, h, times);
                std::hint::black_box(dst[999]);
            }
        }
        "tour9" => {
            // 12s true-120fps raw RGBA 720x1600: entrance, scroll,
            // tab transitions, settings scroll, about marquee, home.
            let mut app = seeded();
            let mut cv = Canvas::new(720, 1600);
            let stdout = std::io::stdout();
            let mut out = std::io::BufWriter::with_capacity(1 << 20, stdout.lock());
            let fps = 120.0f32;
            let total = (12.0 * fps) as usize;
            let mut bytes = vec![0u8; cv.px.len() * 4];
            for frame in 0..total {
                let at = |s: f32| frame == (s * fps) as usize;
                if at(3.0) { app.select_tab(Tab::Settings); }
                if at(5.0) { app.touch_down(180.0, 500.0); }
                if frame > (5.0*fps) as usize && frame < (6.2*fps) as usize {
                    let k = (frame - (5.0*fps) as usize) as f32;
                    app.touch_move(180.0, 500.0 - k * 3.2);
                }
                if at(6.2) { app.touch_up(180.0, 500.0 - 1.2*fps*3.2); }
                if at(8.0) { app.select_tab(Tab::About); }
                if at(10.5) { app.select_tab(Tab::Home); }
                app.update(1.0 / fps);
                app.draw(&mut cv);
                for (i, p) in cv.px.iter().enumerate() {
                    bytes[i * 4..i * 4 + 4].copy_from_slice(&p.to_le_bytes());
                }
                out.write_all(&bytes).unwrap();
            }
            out.flush().unwrap();
            eprintln!("tour9 done");
        }
        other => {
            eprintln!("unknown mode {other}");
            std::process::exit(2);
        }
    }
}
