# ZED — نسخهٔ Rust اندروید (تحویل به رفیق)

## خلاصهٔ فارسی

این همون برنامهٔ **ZED** با طراحی HyperSpring ـه، ولی این بار **کل رابط کاربری و منطقش با Rust نوشته شده** و روی آخرین آپدیت گیت‌هاب (`v2.0.0` و کامیت‌های بعدش تا `6ec6cb3`) سوار شده. قراره تو ظاهر و بقیهٔ چیزهاش رو اوکی کنی.

- تب‌ها: **Home / Log / Settings / About** — ناوبار شیشه‌ای با قرص فنری، کارت‌ها، آیکون چرخ‌دندهٔ تنظیمات.
- همهٔ تنظیمات واقعی آپدیت جدید توش هست: SNI جایگزین، نصب گواهی، **تم تیره/روشن** (جدید)، **مدت اتصال (Uptime)** (جدید)، **فعالیت اخیر (Activity)** (جدید)، **کپی/پاک‌کردن لاگ** (جدید)، راهنما و لینک‌های About.
- هسته همون هستهٔ واقعی خود zed ـه (Rust + tun2proxy)، موک نیست.
- فقط یه تیکهٔ خیلی کوچیک جاوا هست (`shim/`) چون اندروید مجبورمون می‌کنه `VpnService` رو با جاوا/کاتلین بنویسیم؛ بقیه همه Rust ـه. پایین توضیح دادم.
- بیلد: `scripts/build-rust-apk.sh` — APK آرم۶۴ می‌ده.
- نسخهٔ ۴: انیمیشن عوض‌شدن صفحه‌ها (موج دایره‌ای از روی دکمهٔ تب) دقیقاً با عددهای نسخهٔ اصلی بازسازی شده؛ پایین بخش v4 رو ببین.
- نسخهٔ ۶: انتخاب رنگ اصلی برنامه از Settings → Appearance؛ فقط دو رنگ: Coral (همون مرجانی قبلی، پیش‌فرض) و Icon Blue (آبی دقیق آیکون مدل ۳۳، `#0B50CE`)؛ با یه ضربه کل برنامه عوض می‌شه و بعد از بستن و باز کردن هم می‌مونه؛ پایین بخش v6 رو ببین.
- نسخهٔ ۷: توی About روی Telegram که بزنی، یه کارت شیشه‌ای از پایین باز می‌شه با دو گزینه: آیدی شخصی `@amirh00sain` و کانال اسپایدر `@spider_vpn1`؛ بیرون کارت یا دکمهٔ برگشت ببندش. یه باگ‌هانت کامل هم روی همهٔ صفحه‌ها انجام شد و کلی باگ واقعی درست شد (مهم‌ترینش: بعد از اسکرول، ضربه‌ها روی ردیف اشتباه می‌خوردن و دکمهٔ برگشت اصلاً کار نمی‌کرد)؛ لیست کاملش پایین بخش v7 هست.
- نسخهٔ ۸: کرش موقع باز شدن درست شد (پل JNI و فرمت بافر پنجره) و `libtun2proxy.so` که از APK جا افتاده بود برگشت.
- نسخهٔ ۹: **رفع لگ.** رندرر نرم‌افزاری از نو سریع شد (اسپن‌فیل، بلور نیم/ربع‌رزولوشن، کش پس‌زمینه و لایهٔ صفحهٔ قبلی، حذف ردیف‌های بیرون صفحه، pacing ‏۱۲۰/۶۰ فریم، رندر نیم‌مقیاس فقط موقع انیمیشن سنگین). بنچ دسکتاپ 1080×2400: بیکار ۵۴←~۸ms، اسکرول ۶۶←~۹٫۵ms، تعویض تب ۴۳۸←~۱۶ms (با آپ‌اسکیل)، کارت تلگرام ۲۵۹←~۱۹ms. ظاهر عوض نشده (اختلاف میانگین پیکسل اسکرین‌شات خانه با v8 فقط ۰٫۱۲).
- نسخهٔ ۱۰: **رندر GPU.** کامپوزیت فریم رفت روی GPU (OpenGL ES 3 + EGL): لایه‌های صحنه کش می‌شن و فقط وقتی عوض شدن دوباره کشیده می‌شن، موج تعویض تب و بلور کارت تلگرام و اسلاید جستجو شیدرن، آپ‌اسکیل و شارپن با GPU ـه و ارائه با vsync صفحه‌ست. اگه GPU روی گوشی‌ای بالا نیاد، خودکار برمی‌گرده به مسیر نرم‌افزاری v9 (کرش نمی‌کنه). جزئیات پایین بخش v10.
- نسخهٔ ۱۱: **تکمیلی.** باگ عوض‌کردن SNI درست شد (کیبورد حالا از یه EditText مخفی توی شیم میاد، چون NativeActivity خودش ورودی متن نداره؛ تایپ، Done ذخیره، بستن و دوباره باز کردن کیبورد و جستجو همه کار می‌کنن). تاری کل برنامه رفت: صحنه در حالت عادی با رزولوشن کامل گوشی کشیده می‌شه (قبلاً ۷۲۰ پیکسل بود و آپ‌اسکیل می‌شد) و موقع انیمیشن ۸۱۰ پیکسل تا نرمی ۱۲۰ فریم حفظ بشه. مصرف باتری خیلی کم شد: وقتی برنامه ساکنه هیچ فریمی کشیده نمی‌شه، تو پس‌زمینه کامل می‌خوابه و پول وضعیت هسته وقتی قطع و بی‌کاره کند می‌شه. جزئیات پایین بخش v11.
- نسخهٔ ۱۲: نصب گواهی و عوض‌کردن SNI روی گوشی (MIUI) از نو محکم شد: نصب گواهی سه راه دارد (نصب مستقیم با اینستالر سیستم، ذخیره در Downloads + تنظیمات با مسیر MIUI، لغو) و کیبورد SNI حالا از ردیف SNI توی Home هم باز می‌شه و EditText واقعی و تمام‌عرضه با تلاش مجدد. مسیر کامل استفاده (Start، اجازه VPN، Stop، ری‌استارت) هم بررسی و چند بن‌بستش درست شد. جزئیات پایین بخش v12.
- تست روی گوشی واقعی هنوز نشده؛ اول گواهی رو نصب کن، بعد Start، اجازهٔ VPN بده، تو Log باید `tunnel up` بیاد.

---

## What this is

The ZED Android app with the HyperSpring design, rewritten so the **entire
UI and app logic are Rust**, on top of the **updated upstream zed**
(v2.0.0 tag `0407579`, main HEAD `6ec6cb3` "Update source"). The tunnel
is the real upstream Rust core — no mock connection.

App: label **ZED**, `versionName 2.0.0`, `applicationId app.zed.proxy.rust12 (v12; v11 was rust11)`
(installs beside the original and the Hyper/Java build), arm64-v8a.

## Layout

| Path | What |
| --- | --- |
| `src/`, `android/rust/`, `assets/`, `vendor/`, `build.rs` | Upstream zed, updated (desktop Dioxus GUI/CLI + `zed_core` + Android native core). Untouched except workspace membership. |
| `rust-ui/` | **New: the Android UI in Rust.** `src/ui.rs` (whole interface), `src/model.rs` (settings/SNI/log logic, unit-tested), `src/canvas.rs` (own software renderer), `src/android.rs` (NativeActivity entry + JNI), `src/bin/render.rs` (desktop screenshots/video from the same UI code). |
| `shim/` | **Minimal Java shim** (see below). |
| `android-rust-app/` | Manifest + icon for the Rust APK. |
| `scripts/build-rust-apk.sh` | One-command APK build. |
| `android/app/` | Upstream Kotlin Android app, kept as reference (not in this APK). |

## The Java shim — what is NOT Rust, and why

Android requires `VpnService` to be a Java/Kotlin subclass, and
`NativeActivity` cannot receive the VPN-permission activity result in
Rust. So `shim/` contains exactly four small Java files:

- `app/zed/proxy/Core.java` — JNI declarations for libzed_android.so
  (package/name must match the Rust exports `Java_app_zed_proxy_Core_*`).
- `app/zed/proxy/rust/ZedVpnService.java` — port of upstream
  `ZedVpnService.kt`: TUN builder, foreground notification, watch thread.
- `app/zed/proxy/rust/PermActivity.java` — transparent activity that
  collects VPN + notification permission, then starts the service.
- `app/zed/proxy/rust/Bridge.java` — static helpers Rust calls via JNI:
  start/stop, CA-missing dialog, CA install (Downloads + security
  settings), clipboard, keyboard, open URL, and `pollState()` which
  returns running/starting/CA/error + new log lines.

Everything else — UI, animation, state, settings persistence
(`zed-rust-settings.txt` in internal storage: `sni=`, `dark=`, `accent=` since v6), SNI
validation, log buffer, uptime — is Rust. The tunnel is the upstream
Rust core (`zed` + `zed-android` crates, tun2proxy).

## Upstream update inventory (fba3576 → v2.0.0/main 6ec6cb3)

Checked file-by-file against the previous clone. **Core settings did not
change**: `src/config.rs` is identical (desktop `bind`/`port`/`sni`/
`sysproxy`, defaults 127.0.0.1:8080, google.com, sysproxy on), and
`android/rust` (engine/tun2proxy/JNI), `Core.kt`, `ZedVpnService.kt` are
identical. What changed:

**Android (all applied in this Rust UI):**
- UI rewritten upstream into 5 tabs (Bypass/Connection/Log/Help/About) —
  here the content is mapped into the HyperSpring 4-tab design instead.
- **Dark/light theme toggle**, persisted (`dark` pref, follows system
  night mode first run); palettes: dark black/coral, light white/coral (original Hyper palette both themes).
- **Separate Start/Stop** (was one toggle; label "Start VPN" → "Start").
- **Uptime** counter on the main page.
- **Activity**: last 6 log lines on the main page.
- **Log Copy + Clear** buttons.
- **Help** text (install CA → Start → edit SNI after stopping).
- **About**: version, author `amirh00sain (amir shayanfar)`, links
  github.com/amirh00sain/zed, t.me/amirh00sain, daramet.com/spiderpanel.
- New launcher icon (`drawable-nodpi/ic_launcher.png`), SNI value shown
  on main page, tab state saved across recreate.
- New strings en/fa: uptime, activity, copy, clear, helpBody.

**Desktop:** Tunnel tab renamed **Bypass**, "Start tunnel" → "Start",
window icon from `assets/icon.rgba`, no menu, brand/status header
simplified, new black/red + white/blue palettes, divider/checkbox/select
CSS fixes, help text updated in all languages.

**Build/packaging:** `assets/icon.png/.res/.rgba` + `build.rs` (Windows
exe icon), `vendor/libxdo-sys` (libxdo via dlopen, `[patch.crates-io]`),
AppImage uses `assets/icon.png`, Maven Central Google mirror in
`android/settings.gradle.kts`, README "Running the Linux binary" section,
engine test CA lock (parallel-test race fix).

### Settings → placement in this app

| Setting / feature | Place |
| --- | --- |
| Fallback SNI (edit, validate, persist, disabled while running) | Settings → SNI SHIELD; shown on Home |
| CA status + Install certificate (Downloads `zed-ca.crt`, security settings; KeyChain < Android 10) | Home row + Actions; Settings → CERTIFICATE |
| CA-missing dialog on Start (install now / continue anyway) | Start flow (shim dialog, upstream logic) |
| Start/Stop, VPN + notification permission | Home capsule button → shim |
| Uptime | Home → CONNECTION |
| Activity (recent 6 log lines) | Home → ACTIVITY |
| Log + Copy + Clear | Log tab |
| Dark/light theme (persisted) | Settings → APPEARANCE, glass Toggle 62x40 |
| Accent colour Coral/Icon Blue (persisted, v6) | Settings → APPEARANCE, two picker rows under the theme toggle |
| Help steps | Settings → HELP |
| About version/author/links | About tab |
| Reset SNI → google.com | About → SETTINGS |
| Desktop bind/port/sysproxy | **Not shown** — not real on Android (ephemeral loopback port, TUN capture). Showing them would be fake. |
| Traffic stats | **Not shown** — core exposes none; no invented numbers. |

## Build

```bash
# Host tests (UI logic + core)
cargo test -p zed-rust-ui
cargo test --locked --no-default-features -p zed -p zed-android

# Screenshots / 120fps tour from the Rust UI on desktop
cargo run --release -p zed-rust-ui --bin render -- shots <out-dir>
cargo run --release -p zed-rust-ui --bin render -- video | ffmpeg -f rawvideo \
  -pix_fmt rgba -s 720x1600 -r 120 -i - -c:v libx264 -pix_fmt yuv420p tour.mp4

# Android APK (arm64, debug-signed)
scripts/build-rust-apk.sh [out.apk]
```

Needs Rust + `aarch64-linux-android` target, Android NDK + SDK
build-tools, JDK 17. Script defaults to `~/workspace/tools` layout;
override with `ANDROID_SDK`, `ANDROID_NDK_HOME`, `JAVA_HOME`, `TOOLS`.
It builds `libzed_rust_ui.so` + `libzed_android.so`, compiles `shim/`
to dex with javac+d8, packages with aapt2, zipaligns and debug-signs.

## Tested / not tested

- Rust UI logic unit tests and upstream core host tests pass (see
  delivery report for counts).
- Screenshots/video are rendered from the same Rust UI code on desktop
  with seeded proof state (CA not installed, sample log lines in the
  core's format; `simulate` flag, never set on Android).
- **Not device-tested.** On-device check: install APK → Settings →
  Install certificate → install `zed-ca.crt` from Downloads via
  Security settings → Home → Start → grant VPN + notification →
  Log shows `tunnel up…` → open a blocked site in Chrome → public IP
  unchanged (expected, no server) → Stop from button and from the
  notification.

## TODO / appearance notes for the friend

- Row heights/spacing are functional, not pixel-polished — polish away
  in `rust-ui/src/ui.rs` (palette in `palette()`, icons in `draw_icon`,
  navbar spring constants in `App::update`).
- Software renderer (no GPU); smooth on modern phones, glass is a
  translucent fill, not real refraction.
- SNI keyboard input goes through key events; test on device, IME
  behaviour may need love. Persian UI strings from upstream `Strings.kt`
  are not yet wired into the Rust UI (English UI for now).
- Only arm64-v8a in this APK; add other ABIs in the build script if
  needed. Release signing: replace the debug keystore in the script.
- Upstream Kotlin app (`android/app`) still builds the old way via
  Gradle if you want it; this Rust APK does not use it.

## v2 — original design fidelity pass (2026-12-21)

Carter rejected the first Rust UI as not the same as the original design.
This v2 (`zed-rust-v2`, `app.zed.proxy.rust2`) reworks only the Rust UI
drawing to the original's measured constants (from `zed-hyperspring`
MainActivity/GlassBar/LiveBackground): exact palette (bg #000, card
#0E0E10, accent #FF5F45, hairline white 9%), page padding 16, title 40,
section labels with 14x2 coral dash, card radius 18, rows pad 14/10 with
32dp icon chips r9, Connect capsule outside the card, Actions card,
warning card, Find-a-setting search page, expandable SNI/CA descriptions
(2-line ellipsize), About hero + marquee, navbar margin 10 bar 66 with
3dp backdrop blur + 40% black tint + pill inset 4 white 16% and the
GlassBar travel spring (period 0.4s, damping 0.85). Home/Settings
composition matches the original screen-for-screen; v2.0.0 additions
(theme, uptime in Status, activity, log copy, help, links) sit below /
inside the original structure. Remaining renderer limits: no true edge
refraction/chroma lens (blur+tint+rim instead), Google Sans instead of
Roboto, icon glyphs redrawn in the same stroke style.


## v3 — very-close fidelity pass (2026-12-21)

Carter asked for the Rust version to be *very very close* to the original,
animations included. v3 (`zed-rust-v3`, `app.zed.proxy.rust3`) is a
measured port of the original Java sources (MainActivity, GlassBar,
Controls, Icons, LiveBackground, SplitTitle, TabReveal, AppEntrance,
Motion, Marquee, TopBlur, LogoDrawable), constants copied not eyeballed:

- **Typography**: embedded Roboto Regular/Medium/Bold/Black (Apache-2.0,
  `rust-ui/assets/fonts/`) + DejaVu Sans Mono for log/activity/version.
  Sizes/weights/letter-spacing are the original's (title 40/700 ls -0.025,
  row 15.5 medium, sub 12.5, label 11.5 medium ls 0.14 caps, marquee
  48/800 ls -0.03); glyphs scaled 1.13x to match Android sp rendering
  measured from the original screenshots.
- **Layout/content**: exact page order and strings (Start/Stop, Uptime
  row, Activity before warning, Appearance toggle first in Settings,
  Help section, Links/Credits split, search index rows/keywords),
  pinned mini-title bar + TopBlur veil, title parallax/scrub.
- **Icons**: traced from Icons.java paths (24-grid, stroke 1.8): home,
  terminal, 8-tooth cog, info, shield+check, globe, key, layers,
  sliders, list, restart, chevrons, light, palette, code, sparkle —
  including select gestures (home jump, gear 45° turn, info coin flip,
  globe spin, etc.). About logo traced from LogoDrawable geometry.
- **Navbar material**: bar 66, margin 10+12, pill inset 4; backdrop
  blur + saturation 1.5 + edge lens pull + chroma split in the software
  renderer; tint black 40% / white 40%, pill white 16% / black 10%.
- **Animations, original numbers**: cubic-Bezier EXPO_OUT/EASE/POWER3/
  POWER4/BACK_OUT + tab wave curve; analytic springs; AppEntrance
  (300ms title drop + rubber squash, 1050ms dot wave, distance cascade,
  navbar spring rise at 950ms from 140dp, tap skips); SplitTitle
  820ms/26ms stagger/14° rotation/clip; TabReveal 900ms circular clip +
  coral ring + old-page scale/alpha; cascade 55ms stagger, card rows
  +70+j*38; GlassBar travel/liftH/liftV/press/shift/compact springs
  substepped at 240Hz, stretch `min(|v|*seg*6e-5, 0.12)` tau 60ms,
  drag pill tau 40ms with edge resistance, press glow; press sink
  0.96/140ms + overshoot return 380ms + ripple; expand 300/240ms EASE;
  toggle springs 0.42/0.72 with squash + glass knob on press; status
  pulse 1600ms decelerate; marquee 42dp/s + scroll push + true outlined
  ghost words (glyph outlines stroked 1.2dp); ambient two-light
  Lissajous dot background (31s/23s) + hero touch glow; scroll fling,
  overscroll resistance, compact-on-scroll navbar.
- **Light theme** mirrors dark with the original coral palette
  (bg #F5F5F7, white cards) — v2's blue light theme is gone.
- Launcher icon stays Z logo model 33.

Remaining renderer limits (honest list): the glass lens is a software
approximation (blur/saturation/edge pull/chroma), not Android's
RuntimeShader refraction; TabReveal has no shader push/rim displacement
or old-page blur; scroll scrub rotationX is approximated (subtitle
only, as in the original the content column is skipped); SplitTitle
letter rotation is shear-sliced, not true glyph rotation; logo spin is
scaleX-cosine, not full 2D rotation; predictive-back and the intro logo
animation are dead code in the original and not ported; Odometer is
also unused upstream (uptime is plain text there too). English UI;
Persian strings not yet wired. Not device-tested.


## v4 — page-transition fidelity pass (2026-12-22)

Carter approved v3's look but said the tab/page-change animation was not
like the original. v4 (`zed-rust-v4`, `app.zed.proxy.rust4`) changes
ONLY the transition and its coupled parts; appearance, core, shim,
settings, themes and the model-33 icon are unchanged from v3.

Original TabReveal/GlassBar/Motion spec (copied numbers):
900ms wave, WAVE bezier (0.4, 0.1, 0.15, 1), origin = tapped segment
center, start radius 26dp, max radius = farthest corner + 40dp,
force = 1 - t^3. New page: circular clip (radius scaled by its own
1.04 -> 1.0 scale about the tap center), RIM glass edge (34dp band,
sample pulled 26dp*force*k^2 toward center, white shine 0.22*k^3).
Old page: scale 1 -> 0.92 about tap center, alpha 1 -> 0.45, blur
10dp*t, PUSH displacement (40dp band, 48dp*force*exp(-0.9x) ahead of
the wavefront), push then blur. Coral ring: 16dp glow alpha 55*(1-t),
2dp line alpha 200*(1-t) (sweep colors are all coral upstream).
Cascade: base delay 90ms with wave; page column children pinned /
title / subtitle / content stagger 55ms, content reveals as ONE child
(alpha + 22dp rise, 760ms POWER4_OUT); SplitTitle delay is its slot.
Pill travel spring (period 0.4, damping 0.85) and icon gesture start
the same moment as the wave, on touch-up. Same-tab retap: no wave.
Rapid tap: running wave finishes instantly, current page becomes the
old page (its cascade keeps running). Pill drag: follows finger
(tau 40ms) from the selected index, edge resistance x0.33, release
jumps by round(dx/seg) only past 30% of a segment, else springs home
with no wave; cancel returns without selecting.

What v3 was missing: rim displacement/shine, old-page push + blur,
opaque new-page disc (old page showed through cascade gaps), per-page
dot background inside the disc, clip radius scaled with page scale,
exact cascade delays (content-as-one-child; v3 staggered every block),
old page cascade continuing on rapid taps, original drag start/release
semantics, touch-cancel handling.

v4 implements all of the above in the software renderer
(`canvas.rs`: bilinear sampling, separable box blur, old-page
push->blur->scale/alpha composite, rim post-process; `ui.rs` wave
branch). Proof: `render phases` (0/150/300/450/600/750/900ms,
Home->Settings and Settings->About) and `render transition-video`
(26s, 120fps: slow taps, same-tab retap, rapid taps, pill drag,
small-drag return, Actions-row tap). Note the original Robolectric
proof harness does not render Android clip/shaders/blur, so original
phase rows show cascade+ring only; on a phone the original matches
the Rust rows.

Remaining limits: software blur/rim/push approximate Android
RuntimeShader + RenderEffect (same formulas, box blur instead of
Gaussian); English UI, Persian strings not wired; not device-tested.

## v5 — model-33 logo everywhere + method-fit icons (2026-12-22)

Carter: the app logo was not fixed (About still showed the coral spring-Z)
and the in-app icons did not fit the many capabilities. v5
(`zed-rust-v5`, `app.zed.proxy.rust5`, label ZED, versionName 2.0.0)
changes ONLY logo + icons; design, animation/transition, settings, core,
shim and themes are unchanged from v4 (preserved untouched).

**Logo = blue model 33** (`models/model-33-dark-219.png` from
`zeno-logo-models-01-57.zip`, committed at
`android-rust-app/icon-source/`; regenerate everything with
`scripts/make-icon.py`):

- Launcher: adaptive background/foreground + legacy 512 regenerated
  clean — squircle crop inset past the AA edge (v4 had thin vertical
  edge slivers), gradient extended into the corners (no black corners),
  foreground Z shrunk to 80% so its sharp tips stay inside circle and
  squircle masks (visible viewport = centre 72 of 108dp).
- About hero: coral spring-Z replaced by the real model-33 artwork
  (`rust-ui/assets/logo-model33.png`, embedded, decoded once, blitted
  with `Canvas::image_rgba`, clipped to the same 84dp squircle frame;
  float + tap coin-flip kept).
- No intro/entrance logo and no header logo mark exist in this UI
  (entrance is title/dots/navbar; pinned bar is text), so About +
  launcher are the only logo surfaces.

**Icons**: every capability got its own glyph in one style (24 grid,
stroke 1.8, round caps/joins), semantically fitted to ZED's method —
local proxy / DoH / SNI shield, NOT generic VPN/server iconography
(no server stacks, flags, orbit globes, exit-location pins):

Status = shield+check (shield state); SNI shield host / Fallback SNI =
masked host label (dotted pill) behind a shield; Certificate = CA doc
+ seal ribbon; Install certificate = download arrow into CA doc;
Uptime = clock + circular arrow; Mode = local proxy route (device
node -> shield node -> site node); Activity = tunnel pulse (now beside
the Activity label); Log = terminal `>_` (navbar + Actions); Settings
= 8-tooth cog (kept, navbar + Actions); Find a setting = sliders +
magnifier; Appearance = half sun / half moon; Help = ? in circle;
How ZED works: Mode = route (same capability), Public IP = unchanged
address card with `=` marks, Apps = phone with app squares (all apps,
local tunnel), Limits = UDP/QUIC/IPv6 gauge; Links: GitHub = branch
nodes, Telegram = paper plane, Support/daramet = heart, Author =
person; Credits = `</>`, Edge refraction = lens droplet, Interface =
sparkle, Engine = chip, Version = tag, Reset SNI = undo arrow;
buttons now carry glyphs too: Start = play, Stop = square, Copy log =
overlapping docs, Clear log = trash, Save SNI = check in rounded
square, Install certificate = CA download; chevron-right rows,
chevron-left search back, magnifier in the search field, warning =
triangle+!. Navbar Home/Log/Settings/About = house/terminal/cog/info
with their select gestures unchanged. Blue model-33 accent lives in
the logo; row/navbar glyphs keep the Hyper coral/neutral palette.

Proof: `render icons` (icon sheet, dark+light, large selected + row
chip, capability + method-meaning labels), `render shots`,
`render tour5` (18s, 120fps). Not device-tested: install beside v4,
check launcher icon in circle + squircle masks, About logo, then the
usual CA -> Start -> `tunnel up` flow.

## v6 — accent colour picker: Coral / Icon Blue (2026-12-22)

Carter: exactly two accent colours — the current coral/orange and
exactly the blue of the model-33 app icon — tap in a section to change
the colour app-wide. v6 (`zed-rust-v6`, `app.zed.proxy.rust6`, label
ZED, versionName 2.0.0) changes ONLY that; v5 is preserved untouched.
Logo/icons/design/animation/settings/core are unchanged otherwise, and
the default is Coral, so a fresh install looks exactly like v5 plus
the picker rows.

**The blue, sampled from the artwork.** Source:
`models/model-33-dark-219.png` inside
`zeno-logo-models-01-57.zip` (1254x1254; byte-identical to the copy
committed at `android-rust-app/icon-source/`). Method: exact-pixel
histogram of the saturated blues (HSV s>0.4, v>0.3; 444,033 px, hue
219 dominates). The most frequent exact saturated-blue pixel is
**#0B50CE** (9,610 px; next #0B50CF 9,084) — the vivid royal blue of
the icon's lower gradient. The largest blue area overall is the dark
navy background (#05132E, 21,703 px) but that is near-black
(contrast 1.14:1 on the black theme) and cannot work as an accent;
#0B50CE is 3.05:1 on black and 6.32:1 on the light background. No
gradient companion was needed: the Start button was a flat fill in
v5 and stays flat, just recoloured. Text on the filled accent flips
with it (black on coral as before, white on blue — 6.9:1 vs 3.1:1).

**Picker.** Settings -> Appearance card, under the Dark theme toggle:
two rows, **Coral** (`#FF5F45 · original accent`) and **Icon Blue**
(`#0B50CE · model 33 icon`), each with a 32dp swatch circle in the
icon-chip slot, name + hex, hollow ring when unselected, filled
accent check circle + accent-soft inset row when selected. The same
rows appear in Find-a-setting search (keywords: accent/color/coral/
blue). Tapping cross-fades the whole app accent over 450ms (EASE
curve, same as expand rows); tapping back mid-fade reverses from the
current mix. Swatches always show each option's true colour.

**What recolours** (everything that was coral routes through the one
`Palette::accent` token; the only hardcoded accent values left in
`rust-ui/src` are the two constants `ACCENT_CORAL` /
`ACCENT_ICON_BLUE` in `ui.rs`): Start/Stop and every primary button
(Save SNI, Install certificate), section dashes + label icons,
selected navbar icon/label, dark-theme toggle track, TabReveal wave
ring, marquee diamonds, version chip, warning card stroke + icon
(it was coral-accent in v5, so it follows the accent), error status
dot/text, SNI caret, lit ambient dots / touch glow, picker selected
inset. Judged semantic and kept in both modes: connected = green,
connecting = amber (they were never coral; changing them would alter
the coral default). Kept neutral in both modes because they were
neutral in v5, not coral: row icon chips/glyphs, link chevrons,
pressed ripple, navbar press glow, toast.

Sweep proof (pixel count, tolerance 40, 1080x2400 renders): blue mode
has **0 coral pixels** on Home/Log/About/connected/light; Settings
and Search show only the Coral swatch itself (7,036 px). Coral mode
has 0 blue pixels on Home (dark+light); About shows only the model-33
logo's own blue, Settings only the Icon Blue swatch.

**Persistence.** Same mechanism as the theme: `accent=coral|blue` line
in `zed-rust-settings.txt` (internal storage), written via the
existing `Action::SaveSettings` path on tap, parsed in
`model::Settings::parse`. Old files without the line and unknown
values fall back to Coral. Restored accent applies instantly on
launch (no cross-fade).

Proof: `render accent6 <dir>` (compare-accent side-by-side, settings
picker blue-selected, home/about blue, home blue light, plus sweep
renders) and `render tour6` (15s, true 120fps: Settings tap Icon
Blue -> Home/Log/About/Settings tour -> tap Coral -> Home).
Not device-tested: install beside v5, Settings -> Appearance -> tap
Icon Blue, tour the tabs, force-stop and relaunch (blue must stick),
tap Coral back, then the usual CA -> Start -> `tunnel up` flow.


## v7 — Telegram card + full bug hunt (2026-12-22)

Carter: tapping Telegram in About must offer both his personal id and
the Spider channel, in an in-app card that fits the design; plus a
full bug hunt across every screen/flow. v7 (`zed-rust-v7`,
`app.zed.proxy.rust7`, label ZED, versionName 2.0.0, model-33 blue Z
launcher + About logo) preserves v6 untouched.

**Telegram card.** About -> Links -> Telegram (subtitle now
`@amirh00sain · @spider_vpn1`) opens a modal glass bottom sheet:
backdrop blur + dim, floating card above the navbar (r26, grab
handle, top rim light, accent dash + "Telegram / Choose where to
open"), two option rows (plane icon in an accent-soft chip, id,
subtitle, chevron): **@amirh00sain — Personal ID** ->
`https://t.me/amirh00sain` and **@spider_vpn1 — Spider channel** ->
`https://t.me/spider_vpn1`, opened through the existing
`Action::OpenUrl` -> `Bridge.openUrl` path. Entrance 420ms EXPO_OUT
(search-push curve) rising 56dp with 0.96->1 scale about the bottom
centre; exit 300ms EASE (expand-close curve). Backdrop tap, system
Back, and option tap all dismiss (option tap also opens the link).
The card is modal: navbar and page scroll are inert while it is up,
in both themes and both accents (chips/dash/ripple follow
Coral/Icon Blue; blue-mode card has 0 coral pixels, verified by
pixel sweep). Subtitles are English ("Personal ID" / "Spider
channel") to match the English UI and the embedded Roboto, which has
no Persian glyphs.

**Bugs found and fixed** (each verified by a new unit test where the
logic is host-testable; 12 new UI tests, 17 total in zed-rust-ui):

1. **Scrolled taps hit the wrong rows.** Hit rects were stored in
   content coordinates while touches are screen coordinates, so
   after scrolling any page, taps fired the row at the unscrolled
   position. Hits are now screen-space (`App::push_hit`); press
   sink/ripple convert back to content space.
2. **Back did nothing, ever.** Every key event was reported handled,
   so Back could not dismiss search/editing or exit the app. Back
   now dismisses card -> search -> editing, else reaches the system;
   volume/system keys pass through; Space now types (search queries).
3. **Search page could not scroll** (pinned at 0; bottom rows
   unreachable, worse with the keyboard up). It has its own scroll
   now. Also: multi-word queries match per word ("dark theme"),
   the Apps row is indexed, no-match says so instead of "Type to
   search", and two card-height formulas that spilled rows past the
   search card edge are corrected.
4. **Covered-page hits leaked**: rows under the search page (and
   mid-TabReveal, and under the Telegram card) could still fire.
   Only the top surface + navbar (where applicable) is live.
5. **Slide-off misfires**: sliding from Copy to Clear fired Clear;
   sliding off the navbar onto Start could start the VPN. A tap now
   fires only the control the finger went down on, and navbar
   touches only fire tab segments released inside the bar.
6. **Start flipped back to Start during CA dialog / VPN consent**
   (the 500ms poll overwrote the optimistic Starting), inviting a
   second tap and a second dialog. Pending-start state now holds
   until Running/Starting/error; stale errors clear instead of
   showing forever; Stop taps no longer spam the shim ("Stopping…"
   label); cancelling a pending start works.
7. **Reset SNI worked while connected** (field edit was blocked,
   reset was not), so Home could show a different SNI than the
   running tunnel. Both are blocked until Stop, same toast.
8. **Log**: Copy on an empty log claimed "Copy" and copied nothing;
   Clear gave no feedback. Both now say "Log is empty"; success
   toasts read "Log copied"/"Log cleared". The Log tab follows new
   lines only when already at the bottom, and off-screen lines are
   culled instead of rasterising up to 400 lines per frame.
9. **Field overflow**: long SNI/query text drew over the card edge
   and the caret sat after the placeholder on an empty field. Fields
   clip and show the tail with the caret at the real position; SNI
   input limit raised 64 -> 253 (the valid hostname maximum). Long
   platform errors ellipsize inside the status pill instead of
   spilling out.
10. **Light-theme marquee ghost words were white** (hardcoded),
    invisible on the light background. They follow the theme now.
11. **First run ignored system night mode** (always dark, despite
    the docs). `Bridge.nightMode` seeds the theme when no settings
    file exists. Settings saves are atomic (tmp + rename).
12. **Keyboard**: re-tapping a field toggled the keyboard off;
    hide used a usually-null focused view. Show is now state-tracked,
    hide uses the decor-view token.
13. **CA install**: already-installed now toasts instead of redoing
    the flow; Downloads copies are de-duplicated (`zed-ca (1).crt`
    pile-up); the dialog no longer claims a file was saved on
    Android versions where saving is impossible; `caInstalled()` is
    cached (it parsed the CA + enumerated the trust store twice a
    second). Link-open failures toast instead of failing silently.
14. **Permission flow**: notification permission and VPN consent
    fired simultaneously and could cancel each other; they are
    sequenced now, and recreation/double-tap cannot stack a second
    consent flow (`PermActivity`).
15. **Service races**: Stop during TUN establish / native start
    could leave a running tunnel behind the user's back; a STOP
    that created the service only to stop it left an empty service
    running; the notification tap could stack a second activity.
    All fixed in `ZedVpnService` + `launchMode=singleTop` + intent
    flags. A paused finger no longer flings on release; glyph cache
    sizes are quantised so press/cascade scales stop minting new
    cached glyphs per frame. Reset SNI row gained its chevron.
16. **Backdrop/glass blur was O(area x radius)** (~200M ops/frame
    for a full-screen blur at phone resolution — the Telegram
    card would have stuttered). `canvas::box_blur_region` is a
    sliding-window blur, O(area), pixel-identical output verified
    against the naive version on all proof renders.

**Proof.** `render telegram7 <dir>` (card dark/light/blue/
blue-light, home, settings, blue sweep surfaces) and
`render tour7` (15s, true 120fps: About -> tap Telegram -> card in
-> backdrop dismiss -> tap again -> channel press held -> release
-> tap again -> Back dismiss). Blue-mode sweep: 0 coral pixels on
Home/Log/About/card (dark+light); Settings shows only the Coral
swatch itself. Not device-tested: install beside v6, About ->
Telegram -> both options, backdrop/Back dismiss, then the usual
CA -> Start -> `tunnel up` flow, plus scrolled-row taps and Back
from search.


## v8 — startup-crash fix (2026-12-22)

Carter installed v7: tapping the icon crashed immediately, he could
not enter the app at all. v8 (`zed-rust-v8`, `app.zed.proxy.rust8`,
label ZED, versionName 2.0.0) preserves v7 untouched and fixes the
startup path. Audit findings, evidence first:

- **Missing libtun2proxy.so was NOT the startup cause.** Nothing
  loads it: the shim only `System.loadLibrary("zed_android")`, and
  `libzed_android.so` has no DT_NEEDED on it — tun2proxy is
  statically linked into the core (it even exports
  `Java_com_github_shadowsocks_bg_Tun2proxy_run/stop`). The Kotlin
  APK only contains the standalone .so because cargo-ndk copies
  every dependency cdylib. v8 packages `libtun2proxy.so` anyway, for
  parity with the Kotlin build (built from the same tun2proxy 0.8.10
  crate, MIT license), and the build script now asserts all three
  .so files, the NativeActivity/JNI symbols, DT_NEEDED ⊆ Android
  system libs, and 16KB LOAD alignment — a missing .so fails the
  build instead of shipping.
- **Real startup bug 1 — JNI class lookup from the native thread.**
  v7 resolved `app.zed.proxy.rust.Bridge` with `FindClass` from the
  `android_main` native thread on every call. FindClass with no Java
  frame on the stack uses the system class loader, which cannot see
  classes.dex app classes (android-activity's glue documents this
  exact trap). Every shim call (init, pollState, Start, CA, clipboard,
  keyboard) failed. v8 resolves Bridge once through the Activity's
  own class loader (`getClass().getClassLoader().loadClass(...)`,
  primed in `android_on_create` on the Java main thread) and caches
  it as a global ref.
- **Real startup bug 2 — window buffer format never set.** v7 wrote
  u32 pixels into whatever `ANativeWindow_lock` returned without
  setting or checking the format; on a non-32-bit surface (e.g.
  RGB_565) that overruns the buffer and segfaults on frame one. v8
  pins `R8G8B8A8_UNORM` via `set_buffers_geometry` and verifies the
  locked format/stride/null before writing.
- Hardening: per-frame draw wrapped in catch_unwind (a panic logs
  and skips the frame instead of killing the process), panic hook +
  startup milestone logs to logcat (`zed-rust: android_on_create /
  android_main start / Bridge ready / first window / first frame
  posted`, tag RustStdoutStderr), first core poll deferred ~500ms so
  the first frame draws before libzed_android.so loads, manifest
  `hasCode=true`, explicit `android.app.func_name`, wider
  configChanges (density/screenLayout/...). Ruled out by inspection:
  lib_name vs .so name, ANativeActivity_onCreate/android_main
  exports, DT_NEEDED (system libs only), 16KB alignment, minSdk 26 /
  targetSdk 34, extractNativeLibs, dex shim classes, embedded
  fonts/logo (include_bytes), first-run settings parse (no file =
  defaults + night mode).
- Not device-tested here (no emulator/device in this environment).
  Retest: install beside v7, tap icon -> Home must appear; then
  About -> Telegram card, Settings accent, CA install, Start ->
  VPN consent -> Log `tunnel up`. If it still crashes, logcat tag
  RustStdoutStderr shows the last `zed-rust:` milestone reached.


## v9 — performance pass (lag fix)

Carter's Redmi Note 13 entered v8 but lagged badly. Desktop frame
times at 1080x2400 before: idle-home 54ms, scroll-settings 66ms,
tab-transition 438ms, about-marquee 52ms, telegram-card 259ms.
Root causes: full-screen SDF-per-pixel redraw every frame with no
pacing, full-framebuffer clone + full-res blur in the glass navbar,
full-screen f32 push/blur composite + rim clone on every wave
frame, offscreen rows drawn, per-frame allocations.

v9 (look/animation unchanged; home screenshot mean abs diff vs v8
= 0.12/255):
- canvas.rs: integer SWAR blending, per-row span fills for
  rrect/circle/ring/stroke, distance-squared lines, downsampled
  blurs (glass 2x, modal backdrop 4x, wave push/blur 2x) with
  integer channels and reused scratch, no full-frame clones,
  polygon scratch reuse, glyph fast path + text-width cache,
  marquee ghost-text bitmap cache, streaming bilinear Upscaler.
- ui.rs: background+dots layer cache (quantized ambient time),
  old-page snapshot + composited old-layer cache per quantized
  wave progress (24 steps), viewport culling for rows/blocks/log
  lines, wrap-text cache, allocation removal, anim_state().
- android.rs: frame pacing (120fps active / 60fps ambient-only,
  sleep in poll_events, input wakes immediately), full-res render
  at rest, 0.5x render + bilinear upscale only during heavy
  animations (tab wave, telegram card, search push).

Desktop bench after (1080x2400, p50; shared-vCPU host, periodic
contention spikes inflate avg/p95): entrance 7.8ms, idle-home
8.9ms, scroll-settings 9.5ms, about-marquee 7.1ms; heavy
animations render 540x1200: tab-transition draw 7.5ms + upscale
~9ms, telegram-card draw 9.8ms + upscale ~9ms. On-device fps is
NOT claimed — Carter's Redmi Note 13 test decides. Bench tool:
`cargo run --release -p zed-rust-ui --bin render -- bench`
(BENCH_W/BENCH_H override canvas size).


---

## v10 — GPU renderer

v9's CPU full-frame redraw was still laggy on Carter's Redmi Note 13,
so v10 moves frame compositing to the GPU. Architecture:

- `rust-ui/src/gpu.rs` — EGL + OpenGL ES 3 presenter (system
  libEGL/libGLESv3 only, hand-written shaders, no new deps).
  Fragment modes: textured quad + unsharp mask; TabReveal old page
  (push displacement `48*force*exp(-0.9x)`, blur, scale 1->0.92,
  fade, disc discard); TabReveal new page (circular clip, rim glass
  edge + shine, navbar strip exempt); backdrop blur + dim; accent
  ring (glow + line); solid veil.
- Scene layers are rasterised by the **same software renderer** as
  v9 (look pixel-identical; home/settings screenshots unchanged),
  but only when needed: `App::visual_key()` hashes the visual state
  with quantized continuous values. Idle/ambient frames, the page
  under the Telegram card, the page under search, and the wave's
  old page are cached textures presented with zero CPU raster.
  The Telegram card is rasterised once at rest; GPU applies
  rise/scale/fade. Search scene is cached by `search_key()`; GPU
  slides it.
- Dynamic resolution: scene layers rasterise at 600px wide while
  actively animating (entrance/scroll/wave/marquee), 720px settled,
  GPU-upscaled with sharpening. CPU raster per animated frame is
  ~3-5ms on the desktop bench (`render bench10`), vs ~8-10ms for
  v9's 1080px redraw; compositing itself is GPU work.
- Pacing: active GPU frames are vsync-paced by `eglSwapBuffers`
  (120Hz display = 120fps presentation); ambient frames keep the
  60fps deadline. No busy spin; background (no window) never spins.
- **Fallback:** any EGL/GLES init, surface, or present failure drops
  to the unchanged v9 software path (ANativeWindow lock + copy) for
  the rest of the process. Surface destroy/recreate (resize,
  background/foreground, keyboard) recreates the EGL surface and
  keeps context + textures; layer-size changes invalidate caches.
- Also fixed: a debug-build overflow in canvas interval math
  (`iv_inner_px`/`iv_outer_px` saturating add) that made 3 Telegram
  tests fail in debug; UI tests now 18/18 in debug too.

Honest limits: no device/emulator here, so GPU smoothness on the
Redmi Note 13 is **not verified** — first device test decides.
Scene raster is still CPU (600/720px) during animations; if a
device still lags, the next step is per-element layer textures or
a PBO upload path, not more CPU tweaks. Logcat tag `RustStdoutStderr`
shows `zed-rust gpu: ...` milestones or the fallback reason.


---

## v11 — completion pass: SNI edit, sharpness, 120fps feel, battery

Carter passed v10's smoothness on his Redmi Note 13, then reported:
SNI could not be changed, the whole app looked blurry, and asked for
a stronger 120fps feel, very low battery use, and every bug fixed.

### SNI edit (root cause + fix)
NativeActivity has no InputConnection/EditText, so soft-keyboard
committed text never reached Rust (only hardware KeyEvents did);
`Bridge.showKeyboard` used `toggleSoftInput` plus a `keyboardShown`
flag that desynced after any user dismissal, so re-taps did nothing.
Fix: hidden-EditText IME bridge in the shim.
`Bridge.beginTextInput(activity, initial, kind)` (0=SNI URI/no-
suggestions/Done, 1=search), `pollTextInput()` consume-once
(`version|done|text`), `hideKeyboard` resets the session so re-tap
always reopens. Rust `Action::ShowKeyboard { initial, kind }`,
`App::set_edit_text` (same alphabet/filter as `key_char`; Done on
SNI saves+persist, invalid keeps editing; Done on search hides IME).
IME poll is gated on a live session: zero JNI when not editing.
Field scrolls above the keyboard on tap; Save/Reset/disabled-while-
running verified by tests. Also fixed: tab switch while searching
leaked the keyboard; Back now ends an in-search SNI edit first;
Reset during an edit ends the session (stale text cannot resurrect).

### Sharpness
v10 rasterised the scene at 600px (animating) / 720px (settled) and
GPU-upscaled — 0.67x on a 1080px phone, hence the blur. v11
(`rust-ui/src/pacing.rs` policy): settled/ambient/idle = native
width (cap 1440), cached texture, 1:1 texels, no sharpen; active
120Hz animation = 0.75x width (810px on 1080) + light sharpen,
snapping to native on settle. Bench11 desktop (raster+upload proxy,
8.33ms budget): scroll/wave p50 6.82/7.73ms @810 vs 9.94/12.24ms
@1080 and 5.13/6.16ms @720 — full-res active would break the
approved smoothness. Sharpness proof: Laplacian energy/px 512.8
native vs 123.6 (720-upscaled) — 4.2x the high-frequency energy.

### 120fps feel + battery (one pacing policy)
Active interaction/animation: 120Hz, vsync-swap-paced, no extra
sleep, input wakes and presents same frame. Ambient visible motion:
60Hz (30Hz untouched marquee, 15Hz connected-untouched). Static,
disconnected, untouched >6s: idle-paused — no update/raster/
present, sleeps to input/event. Background/no window:
`poll_events(None)` blocks; no timers. Present only on visual-key
change. Platform poll: 250ms starting / 500ms running / 1s Log /
5s idle-disconnected, pulled in on Start/Log/resume. Scroll bug
fixed: batched moves had dt~0 and spiked fling velocity to
~10000dp/s; untimed samples skipped, velocity capped 8000dp/s.
Marquee no longer advances under the Telegram card; search caret
phase is in `search_key` (caret was frozen in the cached texture).

Tests: UI 31/31, core 11/11. Not device-tested here; Carter's
install test decides (SNI type/Done/reopen, sharpness, smoothness,
battery). Known limits: active-animation frames are 0.75x (motion
masks it, settled is native); very tall keyboards may cover Save
(Done still saves); ASCII-only SNI/search alphabet as before.

---

## v12 — CA install + SNI edit on device, full use-path hardening (this version)

Carter (Redmi Note 13 / MIUI) reported the v11 certificate install
and SNI edit still did not work on his phone. v12 fixes only those
two paths plus dead ends found by auditing the full use path
(install CA → Start → consent → service → tunnel → browse → Stop →
restart). Look, smoothness/sharpness pacing, battery policy and the
core are unchanged from v11. Package is now
`app.zed.proxy.rust12` (installs beside v11; each appId has its own
filesDir, so v12 generates its own CA — install it again for v12).

### Certificate install (root causes + fix)

v11 mirrored upstream/Kotlin `installCa`: below API 30 the KeyChain
installer (but with **PEM bytes — KeyChain expects DER**, so that
path could fail in the installer), on API 30+ only "save
`zed-ca.crt` to Downloads + open `ACTION_SECURITY_SETTINGS`" with
stock-Android instructions (Security > Encryption & credentials).
On MIUI that path is named differently (Passwords & security >
Privacy > More security settings > Install from storage), so the
install dead-ended; failures were swallowed silently.

v12 (`Bridge.installCa`) shows a three-way dialog:

- **Install now** — `KeyChain.createInstallIntent` on **all** API
  levels with DER bytes (`X509Certificate.getEncoded()`) +
  `EXTRA_NAME "zed"`. On failure: log + toast, then fallback
  `ACTION_VIEW` on the saved Downloads content Uri
  (`application/x-x509-ca-cert`, `FLAG_GRANT_READ_URI_PERMISSION`);
  if that also fails, toast with both settings paths.
- **Save + Settings** — saves `zed-ca.crt` to Downloads via
  MediaStore (`IS_PENDING` 1→0, stored size verified against the
  PEM length, only our exact/`zed-ca (N).crt` copies are removed
  first — foreign files are kept and logged), toasts the path,
  then opens `ACTION_SECURITY_SETTINGS`. The dialog text lists
  **both** the stock-Android and the Xiaomi/MIUI paths.
- **Cancel** — logged, nothing else.

Every step logs `Log.i("zed-ca", …)` and errors toast; there are no
silent catches left in the CA path. `caInstalled()` still compares
encoded bytes against `AndroidCAStore`, and now logs
result + subject when it changes.

### SNI edit (root causes + fix)

v11's IME bridge used a **1×1, alpha-0** EditText, one
`showSoftInput(edit, 0)`, one `post()` retry, silent catches, and
the Home "SNI shield host" row had **no hit at all**. That view
shape is exactly what some IMEs (MIUI/Gboard) refuse to show for.

v12 (`Bridge.beginTextInput` + `rust-ui/src/ui.rs`):

- EditText is real-sized: match-parent × 48dp at the bottom of the
  decor view, `VISIBLE`, alpha 1, transparent background/text/
  cursor, touch pass-through (`onTouchEvent` returns false, so it
  can never eat navbar/Save taps), `GONE` between sessions,
  `focusableInTouchMode`.
- Show: `requestFocus`, `showSoftInput(SHOW_FORCED)` with fallback
  to flags 0, retries at +120ms and +350ms (re-focus + show,
  generation-guarded so a dead session cannot resurrect),
  `restartInput` on kind change. If every attempt returns false,
  a toast says the keyboard did not open. Manifest:
  `adjustResize|stateHidden`. Logcat tag `zed-sni` (focus/show
  result/text version/Done). Poll stays consume-once, gated on a
  live session (zero JNI when idle, battery unchanged).
- **Home SNI row tap** now jumps to Settings, scrolls the field +
  Save above the keyboard once the first Settings draw refreshes
  the field rect, and starts editing (blocked with a toast while
  running, same as the Settings field). Settings field tap,
  Save/Done/Reset/disabled-while-running unchanged and re-tested.

### Full use-path audit (dead ends found + fixed)

Checked in code end-to-end: CA dialog → Start → CA-missing dialog
(Install / Continue anyway / dismiss) → `PermActivity`
(notification permission, then VPN consent) → `ZedVpnService`
(foreground, TUN builder, own-app exclusion) → `nativeStart`
(tun2proxy + engine, `tunnel up` log) → browse path (engine/SNI,
CA trust) → Stop (button + notification) → restart; plus
already-running, invalid SNI, VPN revoked, error surfacing, and
the `pollState` → `set_platform_state` state machine.

Fixed in v12:

1. Dismissing the CA-not-installed dialog (Back/outside) stranded
   the UI in "Connecting…" forever; choosing Install there did
   the same. Both now set a status message ("Start cancelled: …"
   / "Install the certificate, then tap Start again") that the
   poll surfaces and that re-enables Start.
2. `goForeground()` failure was swallowed — a service started via
   `startForegroundService` that never goes foreground gets the
   process killed (`ForegroundServiceDidNotStartInTimeException`).
   It now fails visibly (`lastError` + `stopSelf(startId)`).
   Foreground type is `specialUse` with the manifest property +
   `FOREGROUND_SERVICE_SPECIAL_USE` permission; `startForeground`
   is called synchronously in `onStartCommand`.
3. Stop→Start race: a delayed shutdown thread could
   `nativeStop`/`stopSelf` a newer tunnel. Generation counter +
   `stopSelf(startId)` in the service, and the UI blocks Start
   while a Stop is still draining (`pending_stop`, toast
   "Stopping…") until the poll confirms Idle.
4. VPN revoked (other VPN / system settings) and native tunnel
   dying on its own silently flipped the UI to Disconnected.
   Both now set a status message; the watch thread only reports
   death while active.
5. `PermActivity` consent/service-start calls and
   `Bridge.askVpn`/`stopVpn` were uncaught; they now log, set
   `lastError`, and toast. Notification-permission denial is
   logged and non-fatal (VPN runs; only the notification/its Stop
   action is hidden — in-app Stop still works). VPN-consent
   denial/cancel sets "VPN permission was not granted".
6. Already-running Start is ignored in the service (foreground
   refreshed, no second tunnel); invalid SNI is rejected in the
   UI, again in `vpn::start` (`validate_sni`), and the error is
   surfaced via `fail()` → `lastError` → status pill/row.
   `nativeStart` errors (already running, tun fd, startup
   timeout, runtime) all surface the same way; `tunnel up …`
   and `disconnected` reach the Log tab via `pollState`.

Known limits (unchanged, by design/upstream): IPv4-only TUN
(no IPv6 route, as upstream); user CA trusted by browsers, most
other apps bypass the shield and connect directly; public IP
does not change (local proxy, no server); after installing the
CA from the Start dialog, tap Start again (no auto-resume).

### Tests / build evidence (v12)

- `cargo test -p zed-rust-ui`: 34/34 (v11's 31 + Home-SNI jump,
  Home-SNI blocked while running, Start blocked while Stop
  drains).
- `cargo test --locked --no-default-features -p zed -p zed-android`:
  11/11 (8 + 3).
- Shim compiles with javac 17 against android-37 (only
  deprecation warnings: `SHOW_FORCED`, pre-existing service ones).
- `scripts/build-rust-apk.sh`: APK contains `classes.dex` +
  `libzed_rust_ui.so`, `libzed_android.so`, `libtun2proxy.so`;
  `aapt2 dump badging` package `app.zed.proxy.rust12`, label ZED,
  arm64-v8a (script asserts all of these).
- Screenshots: `render shots12 <dir>` →
  `zed-rust12-settings.png`, `zed-rust12-sni-edit.png` (the
  latter reached by tapping the Home SNI row in the render
  harness, field + Save visible with caret).
- **Not device-tested here.** Carter's Redmi Note 13 decides:
  install v12 beside v11 → Settings → Install certificate →
  Install now (or Save + Settings, MIUI path) → Home SNI row tap
  and Settings field tap both open the keyboard → type, Done
  saves → Start → consent → Log `tunnel up` → browse → Stop from
  button and from notification → Start again.

## Windows v2 — wide desktop layout

Carter rejected the v1 phone-portrait window: Windows design must be
big/wide, not phone model. v2 (`zed-windows-v2`, v1 preserved):

- Window 1180x760 landscape default, resizable, min 900x600; layout
  adapts to width; dp = logical px (monitor DPI scaled).
- `App::set_wide(true)` in `rust-ui/src/ui.rs` (`draw_wide`): left
  glass sidebar (model-33 logo + ZED, Home/Log/Settings/About with
  selected pill, status card + Start/Stop at bottom), wide content:
  Home hero status + 2-col connection tiles + 3 action cards +
  Activity + warning; Log full-width panel, Copy/Clear in header;
  Settings two columns (Appearance + Desktop | SNI + Certificate,
  Help | How ZED works below, Find-a-setting search page wide);
  About hero card (logo/marquee) + right cards incl. Telegram card
  (centered modal, @amirh00sain + @spider_vpn1).
- Same state/hits/actions/core wiring as v1: real `zed_core` proxy,
  WinINET system proxy set on Start and restored on Stop/exit, CA
  install via certutil into current-user Root, SNI/port persist in
  `%APPDATA%\zed`, single instance, hover states + hand cursor,
  wheel scroll, keyboard typing (SNI/search/port), Esc back,
  page slide/fade transitions, idle redraw throttled (battery).
- Phone/Android layout untouched (`wide=false` default).
- Proof: `render windows2-shots <dir>` (1180x760 design at 2x),
  `render windows2-video` raw RGBA 120fps. UI tests 35/35
  (incl. wide sidebar/hits test), core 8/8.
- Build: `scripts/build-windows.sh` (cargo-xwin, MSVC target).
- **Not tested on real Windows.** Carter's run decides: unzip,
  ZED.exe -> Install certificate + confirm -> Start -> Log
  `listening` -> blocked site in Chrome/Edge (public IP unchanged,
  expected) -> Stop, system proxy restored.

---

## Windows v3 — TabReveal wave + sidebar polish

- Wide desktop layout (1180x760, sidebar + multi-column) now plays the
  same TabReveal wave as Android: 900ms WAVE bezier(0.4,0.1,0.15,1),
  born at the clicked sidebar item centre (r=26dp) revealing across the
  main content area; old page PUSH (48dp*force) + blur 10dp*t + scale
  1->0.92 about the origin + alpha 1->0.45; new page circular clip,
  scale 1.04->1 about the origin, RIM glass edge (34dp, 26dp*force);
  accent ring glow 16dp alpha 55(1-t) + line 2dp alpha 200(1-t),
  accent-aware (coral / icon blue), dark + light. Cascade slots
  (header title/subtitle, content as one child) stagger +55ms,
  alpha + 22dp rise, POWER4_OUT 760ms. Sidebar stays put and is drawn
  over the wave; mid-wave only sidebar hits are live, so rapid clicks
  interrupt (finish()) like Android; same-tab click = icon gesture,
  no wave.
- Sidebar polish: near-opaque glass panel with top sheen + edge
  highlight, selected pill springs between items (0.4s/damping 0.85,
  velocity stretch, accent glow + sheen + edge bar), icon chips,
  eased hover glow, press sink, icon gestures on select (home bounce,
  cog rotate, info coin, terminal), status card sheen, Start/Stop
  accent glow + hover lift + press sink.
- Core/settings/CA/system-proxy wiring unchanged from Windows v2.
- Proof: `render windows3-shots` (home/settings/about-blue-light +
  0/150/300/450/600/750/900ms phase strip), `render windows3-video`
  (15s true 120fps). UI tests 36/36, core 8/8. Cross-compiled
  PE32+ GUI x86-64 ZED.exe via scripts/build-windows.sh.
  Not tested on real Windows.

---

## v13 — real-device fixes (Android JNI bridge + Windows window proc)

Amir installed the v2.1.0 builds on a real phone and reported: buttons do
nothing (`Start` / `Install certificate`), no VPN service appears, "the UI
is not connected to the engine" — while the Kotlin app is fine.

### Root causes (both were real, both silent)

1. **Android — the Java shim class was never found (Bridge = None).**
   `rust-ui/src/android.rs::resolve_bridge_class` resolved
   `app.zed.proxy.rust.Bridge` through
   `activity.getClass().getClassLoader()`. That is `Class.getClassLoader()`
   on `android.app.NativeActivity` — a framework class from the boot
   classpath — so the loader is `null`/BootClassLoader and has none of the
   app's classes.dex on its path. `loadClass` failed, the `Option` chain
   returned `None`, `Bridge::new` returned `None`, and **every** JNI call
   (poll state/log/CA, `startVpn`, `stopVpn`, `installCa`, `copyText`,
   `openUrl`, keyboard) was skipped without logging anything. The Rust UI
   rendered and its pure-Rust controls worked, but nothing reached the
   engine: CA always "NOT installed", Start/Install certificate did nothing,
   no VPN consent / service ever started.
   - **Fix:** resolve through the *Context* method
     `activity.getClassLoader()` called on the Activity **instance** (the
     app's PathClassLoader), with fallbacks in order:
     `activity.getApplicationContext().getClassLoader()`,
     `ClassLoader.getSystemClassLoader()`, and JNI `FindClass`.
   - JNI exceptions are no longer swallowed: every call logs the Java
     exception text to logcat (`zed-rust: JNI exception in …`) and a missing
     class logs which loader path failed.
   - The bridge resolves lazily and retries, so a temporary failure no longer
     kills the whole session; the Activity global ref is refreshed on
     `Resume`/`InitWindow` (activity recreation).
   - The android_main thread attaches with `attach_current_thread_permanently`
     instead of attach/detach on every call.
   - `Start`/`Stop`/`Install certificate` actions now schedule an immediate
     platform poll (≤ 250ms) so status/CA/VPN-consent results show at once.

2. **Windows — `WM_MOUSELEAVE` turned the window procedure into a catch-all.**
   `windows-sys` 0.59 does not export `WM_MOUSELEAVE`, so in
   `windows/src/main.rs::wnd_proc` the arm `WM_MOUSELEAVE => …` was compiled
   as an irrefutable variable binding. Every arm after it — `WM_LBUTTONUP`,
   `WM_MOUSEWHEEL`, `WM_CHAR`, `WM_KEYDOWN`, `WM_GETMINMAXINFO`, `WM_CLOSE`,
   `WM_DESTROY`, `DefWindowProcW` — was unreachable (compiler warnings
   "unreachable pattern"). On Windows that meant mouse-up never arrived
   (`touch_up` never fired → every button did nothing), no keyboard input,
   and the window could not be closed.
   - **Fix:** `const WM_MOUSELEAVE: u32 = 0x02A3;` — a real constant pattern,
     so all arms are live again. No unreachable-pattern warnings remain.

### Tests / verification

- `cargo test -p zed-rust-ui`: **37/37** pass, including the new
  `phone_layout_taps_fire_their_actions` (real taps on the phone layout for
  Start/Stop, Install certificate, theme toggle, Log copy/clear, Save SNI,
  SNI keyboard + Back → HideKeyboard).
- Android APK: `app.zed.proxy.rust12`, versionName **2.1.1** / versionCode
  201, arm64-v8a, debug-signed (APK Signature Scheme v2+v3 verified),
  zipalign-verified; `libzed_rust_ui.so` exports `ANativeActivity_onCreate`,
  `android_main`, `android_on_create`, EGL/GLES; core JNI symbols
  `Java_app_zed_proxy_Core_*` present; 16KB LOAD alignment; only Android
  system `DT_NEEDED`; `classes.dex` contains `Bridge`, `PermActivity`,
  `ZedVpnService`, `Core`; new bridge strings present in the `.so`.
- Windows `ZED.exe`: PE32+ x86-64 GUI subsystem, imports only system DLLs
  (advapi32, bcrypt, gdi32, kernel32, ntdll, shell32, user32, wininet,
  ws2_32, api-ms-win-core-synch), static CRT (no VCRUNTIME140); builds
  without the unreachable-pattern warning.
- Linux: the Dioxus desktop GUI (`src/gui.rs`) shares the same `session`
  module as Windows and was untouched; its Start / Stop / Install CA
  handlers call `session::run`, `ca::load_ca` and `trust::ensure_installed`
  (no JNI bridge involved).
- **Still needs on-device confirmation on Amir's phone** (install APK →
  `Install certificate` → `Start` → allow VPN → Log shows `tunnel up`).
  logcat tags to watch if anything fails: `zed-rust:` (bridge resolution),
  `zed-ca`, `zed-sni`, `zed`.

---

## v2.1.2 (v14) — universal multi-ABI APK + install-compatibility fixes

Goal: the Rust APK installed on some phones and not on others. Root causes found by auditing the
v2.1.1 APK (`aapt2 dump badging`, `apksigner verify --verbose`, `zipalign -c`, `llvm-readelf -l`):

1. **Only `arm64-v8a` was bundled.** 32-bit-only ARM phones (older/budget devices, `armeabi-v7a`)
   and x86_64 emulators/Chromebooks/Intel tablets got `INSTALL_FAILED_NO_MATCHING_ABIS`
   ("App not installed"). 64-bit-only phones were fine, 32-bit phones could never install it.
   - **Fix:** `scripts/build-rust-apk.sh` now cross-compiles `libzed_rust_ui.so`,
     `libzed_android.so` and `libtun2proxy.so` for **three ABIs** and packages one universal APK:
     `arm64-v8a` (`aarch64-linux-android`), `armeabi-v7a` (`armv7-linux-androideabi`),
     `x86_64` (`x86_64-linux-android`), all at API 24. `.cargo/config.toml` carries the three
     NDK clang wrappers.
2. **`minSdkVersion` was 26 (Android 8.0).** Android 7.0/7.1 phones (API 24/25) were refused at
   install. The Java shim already guards every API 26+ call behind `Build.VERSION.SDK_INT`
   (notification channel, `startForegroundService`, `startForeground` FGS type).
   - **Fix:** `minSdkVersion 24` (same as the Kotlin `zed-android.apk`); `d8 --min-api 24`.
     `targetSdkVersion` stays 34.
3. **Signature was v2+v3 only (no JAR/v1).** Fine for modern Android, but some OEM package
   installers/older sideload paths only accept a v1 JAR signature.
   - **Fix:** `apksigner` now signs with `--v1-signing-enabled true --v2-signing-enabled true
     --v3-signing-enabled true`. Same keystore as v2.1.1 (`build/debug.keystore`,
     cert SHA-256 `53a1f3f0…5b08`) → in-place upgrade from v2.1.1 works without
     `INSTALL_FAILED_UPDATE_INCOMPATIBLE`; package stays `app.zed.proxy.rust12`.
4. **Packaging/alignment for Android 15+ 16 KB page devices.** `extractNativeLibs="true"` with
   stored-but-4 KB-aligned `.so`s.
   - **Fix:** `android:extractNativeLibs="false"`, native libs stored uncompressed (`zip -0`) and
     zip-aligned with `zipalign -P 16 4` (every `.so` data offset is a multiple of 16384, checked);
     every ELF `LOAD` segment is 16 KB aligned (`-Wl,-z,max-page-size=16384`, checked for all 3 ABIs).
5. **Implied required hardware features.** `screenOrientation="portrait"` implied
   `android.hardware.screen.portrait` as *required*, and `faketouch` as implied.
   - **Fix:** explicit `<uses-feature … required="false">` for touchscreen, faketouch,
     screen.portrait and `glEsVersion 0x00030000` (GPU compositing falls back to the software
     renderer, so GLES3 is not required).
6. **Manifest audit (all OK already):** `android:exported` present on NativeActivity (true),
   PermActivity (false) and ZedVpnService (false); no `debuggable`, no `testOnly`; permissions
   INTERNET + FOREGROUND_SERVICE + FOREGROUND_SERVICE_SPECIAL_USE + POST_NOTIFICATIONS;
   `FLAG_IMMUTABLE` on all PendingIntents.

- `versionName 2.1.2` / `versionCode 202` (was 201) in `AndroidManifest.xml`, crate versions and
  the in-app version labels (`rust-ui/src/ui.rs`).
- All v2.1.1 fixes are kept: `activity.getClassLoader()` JNI bridge lookup (`android.rs`),
  `WM_MOUSELEAVE` constant in the Windows `wnd_proc`, 37/37 UI tests passing.
- Built artifacts v2.1.2: universal APK 42 MB (9 native libs, 3 ABIs), Windows `ZED.exe` PE32+
  x86-64 GUI, static CRT, system DLLs only (wininet, ws2_32, bcrypt, …). Still not run on a
  physical phone; the next check is installing on both a 64-bit and a 32-bit device.
