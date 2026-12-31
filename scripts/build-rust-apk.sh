#!/bin/bash
# Build the ZED Rust Android APK (arm64, debug-signed).
#
#   rust-ui/        -> libzed_rust_ui.so   (the whole UI, Rust)
#   android/rust/   -> libzed_android.so   (upstream zed core; tun2proxy
#                                           statically linked into it)
#   tun2proxy crate -> libtun2proxy.so     (same cdylib the Kotlin/
#                                           cargo-ndk build packages;
#                                           shipped for parity, MIT)
#   shim/           -> classes.dex         (minimal Java: VpnService,
#                                           permission activity, bridge)
#
# Needs: Rust with aarch64-linux-android target, Android NDK + SDK
# build-tools, JDK 17. Paths default to Carter's ~/workspace/tools layout;
# override with ANDROID_SDK / ANDROID_NDK_HOME / JAVA_HOME.
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
TOOLS=${TOOLS:-$HOME/workspace/tools}
export RUSTUP_HOME=${RUSTUP_HOME:-$TOOLS/rustup} CARGO_HOME=${CARGO_HOME:-$TOOLS/cargo}
SDK=${ANDROID_SDK:-$TOOLS/android-sdk}
NDK=${ANDROID_NDK_HOME:-$SDK/ndk/30.0.16248370}
LLVM=$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin
BT=$SDK/build-tools/36.0.0
ANDROID_JAR=$SDK/platforms/android-37/android.jar
export PATH=$CARGO_HOME/bin:$LLVM:${JAVA_HOME:-$TOOLS/jdk17}/bin:$PATH
export ANDROID_NDK_HOME=$NDK
# 16KB page size, same as upstream android/app build.
export RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"

echo "== cargo build (aarch64-linux-android, release) =="
cargo build --release --offline -p zed-rust-ui -p zed-android -p tun2proxy --target aarch64-linux-android
UI_SO=target/aarch64-linux-android/release/libzed_rust_ui.so
CORE_SO=target/aarch64-linux-android/release/libzed_android.so
TUN_SO=target/aarch64-linux-android/release/libtun2proxy.so
# tun2proxy is a dependency cdylib: cargo may only place it under deps/
if [ ! -f "$TUN_SO" ]; then
  TUN_SO=$(ls -t target/aarch64-linux-android/release/deps/libtun2proxy.so 2>/dev/null | head -1)
fi
for so in "$UI_SO" "$CORE_SO" "$TUN_SO"; do
  [ -n "$so" ] && [ -f "$so" ] || { echo "MISSING required native lib: $so" >&2; exit 1; }
done
ls -lh "$UI_SO" "$CORE_SO" "$TUN_SO"

echo "== icon =="
# Launcher icon: Z logo model 33 assets committed in android-rust-app/res (source: android-rust-app/icon-source/model-33-dark-219.png)
ls -lh android-rust-app/res/mipmap-xxxhdpi/ic_launcher.png android-rust-app/res/drawable-nodpi/ic_launcher_*.png

echo "== java shim -> dex =="
rm -rf build/rust-apk && mkdir -p build/rust-apk/classes build/rust-apk/lib/arm64-v8a
find shim -name '*.java' > build/rust-apk/sources.txt
javac -encoding UTF-8 -source 17 -target 17 -cp "$ANDROID_JAR" -d build/rust-apk/classes @build/rust-apk/sources.txt
"$BT/d8" --lib "$ANDROID_JAR" --min-api 26 --output build/rust-apk \
  $(find build/rust-apk/classes -name '*.class')
ls -lh build/rust-apk/classes.dex

echo "== package =="
cp "$UI_SO" "$CORE_SO" "$TUN_SO" build/rust-apk/lib/arm64-v8a/
$BT/aapt2 compile --dir android-rust-app/res -o build/rust-apk/res.zip
$BT/aapt2 link -o build/rust-apk/unsigned.apk \
  -I "$ANDROID_JAR" \
  --manifest android-rust-app/AndroidManifest.xml \
  build/rust-apk/res.zip
(cd build/rust-apk && zip -q -0 unsigned.apk classes.dex lib/arm64-v8a/libzed_rust_ui.so lib/arm64-v8a/libzed_android.so lib/arm64-v8a/libtun2proxy.so)
$BT/zipalign -f -p 4 build/rust-apk/unsigned.apk build/rust-apk/aligned.apk

if [ ! -f build/debug.keystore ]; then
  mkdir -p build
  keytool -genkeypair -keystore build/debug.keystore \
    -storepass android -keypass android -alias debug \
    -keyalg RSA -keysize 2048 -validity 10000 \
    -dname "CN=ZED Rust Debug,O=Carter,C=IR" >/dev/null 2>&1
fi
OUT=${1:-$HOME/workspace/your_files/zed-rust12-debug-arm64.apk}
$BT/apksigner sign --ks build/debug.keystore --ks-pass pass:android \
  --key-pass pass:android --out "$OUT" build/rust-apk/aligned.apk
$BT/apksigner verify "$OUT"
$BT/zipalign -c 4 "$OUT"

echo "== packaging assertions (build fails if any regress) =="
LIST=$(unzip -l "$OUT")
for entry in classes.dex \
    lib/arm64-v8a/libzed_rust_ui.so \
    lib/arm64-v8a/libzed_android.so \
    lib/arm64-v8a/libtun2proxy.so; do
  echo "$LIST" | grep -q " $entry\$" || { echo "APK MISSING $entry" >&2; exit 1; }
  echo "ok: $entry"
done
# NativeActivity entry + android_main + shim JNI surface must be exported
UI_SYMS=$("$LLVM/llvm-readelf" --dyn-syms -W "$UI_SO")
for sym in ANativeActivity_onCreate android_main android_on_create eglGetDisplay eglSwapBuffers glDrawArrays; do
  echo "$UI_SYMS" | grep -q " $sym\$" || { echo "libzed_rust_ui.so MISSING symbol $sym" >&2; exit 1; }
  echo "ok: symbol $sym"
done
CORE_SYMS=$("$LLVM/llvm-readelf" --dyn-syms -W "$CORE_SO")
for sym in Java_app_zed_proxy_Core_nativeEnsureCa \
    Java_app_zed_proxy_Core_nativeStart \
    Java_app_zed_proxy_Core_nativeStop \
    Java_app_zed_proxy_Core_nativeIsRunning \
    Java_app_zed_proxy_Core_nativeDrainLog; do
  echo "$CORE_SYMS" | grep -q " $sym\$" || { echo "libzed_android.so MISSING symbol $sym" >&2; exit 1; }
  echo "ok: symbol $sym"
done
# No DT_NEEDED outside the Android system set (a missing bundled .so
# here is exactly the class of bug that crashed v7-era packaging)
for so in "$UI_SO" "$CORE_SO" "$TUN_SO"; do
  for need in $("$LLVM/llvm-readelf" -d "$so" | sed -n 's/.*Shared library: \[\(.*\)\]/\1/p'); do
    case "$need" in
      libc.so|libm.so|libdl.so|liblog.so|libandroid.so|libEGL.so|libGLESv3.so) ;;
      *) echo "$so needs non-system $need (not packaged)" >&2; exit 1 ;;
    esac
  done
  # 16KB page alignment on every LOAD segment
  "$LLVM/llvm-readelf" -lW "$so" | awk '$1=="LOAD" && $NF!="0x4000" {bad=1} END {exit bad}' \
    || { echo "$so LOAD segment not 16KB-aligned" >&2; exit 1; }
  echo "ok: $so DT_NEEDED + 16KB alignment"
done
BADGING=$("$BT/aapt2" dump badging "$OUT")
echo "$BADGING" | head -4
echo "$BADGING" | grep -q "package: name='app.zed.proxy.rust12'" || { echo "wrong applicationId" >&2; exit 1; }
echo "$BADGING" | grep -q "application-label:'ZED'" || { echo "wrong label" >&2; exit 1; }
echo "$BADGING" | grep -q "native-code: 'arm64-v8a'" || { echo "wrong ABI" >&2; exit 1; }
ls -lh "$OUT"
unzip -l "$OUT"
