# zed

Local HTTP/HTTPS proxy with DoH resolution and an SNI-shielding fallback, for desktop (Windows, Linux) and Android (system-wide VPN).

## Layout

| Path | What |
| --- | --- |
| `src/lib.rs`, `engine.rs`, `ca.rs`, `trust.rs`, `sysproxy.rs`, `config.rs` | `zed_core`: the proxy engine, shared by desktop and Android |
| `src/main.rs`, `gui.rs`, `cli.rs`, `session.rs`, `update.rs` | desktop window and command line (Dioxus) |
| `android/rust` | native Android library: TUN device + tun2proxy (fake-IP DNS, TCP -> HTTP CONNECT) + the zed engine |
| `android/app` | Kotlin app: `VpnService`, certificate install, UI |

## Android: how the VPN works

```
apps -> VpnService TUN -> tun2proxy (user-space TCP/IP, fake-IP DNS)
     -> HTTP CONNECT host:port -> zed engine on 127.0.0.1:<random>
     -> network (zed itself is excluded from the VPN, so there is no loop)
```

* Port 443 TLS is decrypted locally with zed's CA, so the real SNI can be hidden when it is blocked.
* Every other TCP port is tunnelled untouched. UDP is not carried (DNS is answered by tun2proxy; QUIC falls back to TCP).
* IPv6 is not routed; DNS only returns IPv4 addresses.
* **Certificates:** Android only lets browsers like Chrome trust a user-installed CA. Apps that refuse it are detected (TLS alert) and tunnelled untouched on their next connection, so they work as long as their traffic is not itself blocked, but they get no SNI fallback.

## Running the Linux binary

The window needs these system libraries (the binary links them dynamically):

```
# Debian / Ubuntu / Mint
sudo apt install libxdo3 libwebkit2gtk-4.1-0 libgtk-3-0 libayatana-appindicator3-1
# Fedora
sudo dnf install xdotool-libs webkit2gtk4.1 gtk3 libayatana-appindicator-gtk3
# Arch
sudo pacman -S xdotool webkit2gtk-4.1 gtk3 libayatana-appindicator
```

## Build

Desktop (Linux needs `libwebkit2gtk-4.1-dev libgtk-3-dev libxdo-dev libayatana-appindicator3-dev`):

```
cargo build --release --locked
cargo test --locked --no-default-features -p zed -p zed-android   # engine + Android data path, no phone needed
```

Android APK (needs JDK 17, Android SDK + NDK r26+, rustup targets and cargo-ndk):

```
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cargo install cargo-ndk --locked
export ANDROID_NDK_HOME=/path/to/ndk
cd android && ./gradlew assembleRelease
# -> android/app/build/outputs/apk/release/app-release.apk
```

Without `ZED_KEYSTORE` the release APK is signed with the debug key (installable, not for stores). The GitHub workflow `build` also produces `zed-android.apk`.
