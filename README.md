<div align="center">

<img src="assets/banner.svg" alt="zed" width="100%">

<br>

[![Release](https://img.shields.io/badge/release-v0.1.0-58a6ff?style=for-the-badge)](https://github.com/amirh00sain/zed/releases)
[![Rust](https://img.shields.io/badge/rust-2024-f74c00?style=for-the-badge&logo=rust&logoColor=white)](https://www.rust-lang.org)
[![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20Linux%20%7C%20Android-3fb950?style=for-the-badge)](#-quick-start)

**Local HTTP/HTTPS proxy with DoH resolution and an SNI-shielding fallback.**

</div>

---

## ✨ Features

- 🔐 **Local TLS interception** on port 443, so a blocked SNI can be replaced
- 🌐 **DNS over HTTPS** resolution
- 📱 **Android system-wide VPN** with fake-IP DNS
- 🖥️ **Desktop window** and a headless CLI mode

<div align="center">
<img src="assets/demo.gif" alt="zed traffic path" width="90%">
</div>

## 🧭 How it works

<div align="center">
<img src="assets/flow.svg" alt="traffic flow" width="90%">
</div>

## 🚀 Quick start

```bash
cargo build --release --locked
./target/release/zed            # open the window
./target/release/zed -p 9090    # or run headless
```

> On first run zed installs its local CA so it can read port 443 traffic.
> Keep `ca.key.pem` private, and run `zed --uninstall-ca` when you stop using it.

### Linux system libraries

```bash
sudo apt install libxdo3 libwebkit2gtk-4.1-0 libgtk-3-0 libayatana-appindicator3-1
```

## 📱 Android

```bash
cargo install cargo-ndk --locked
cd android && ./gradlew assembleRelease
# → android/app/build/outputs/apk/release/app-release.apk
```

Requires JDK 17, Android SDK, NDK r26+.

## 🧪 Tests

```bash
cargo test --locked --no-default-features -p zed -p zed-android
```

---

<div align="center">

Made by [**amirh00sain**](https://github.com/amirh00sain)

</div>
