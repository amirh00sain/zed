#!/bin/bash
# Build the ZED Rust Android APK — universal (multi-ABI), debug-signed.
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
# One APK for every phone, bundled for three ABIs:
#   arm64-v8a    aarch64-linux-android       64-bit ARM (modern phones)
#   armeabi-v7a  armv7-linux-androideabi     32-bit ARM (older / budget phones)
#   x86_64       x86_64-linux-android        emulators, Chromebooks, Intel tablets
# (v2.1.1 only had arm64-v8a, so 32-bit-only phones refused it with
# "App not installed" / INSTALL_FAILED_NO_MATCHING_ABIS.)
#
# Compatibility settings (v2.1.2):
#   - minSdk 24 (Android 7.0; shim guards API 26+ calls) and targetSdk 34.
#   - android:extractNativeLibs="false": the .so files are stored uncompressed
#     and zip-aligned to 16 KB (zipalign -P 16) so they load directly from the
#     APK, including on Android 15+ 16 KB page-size devices.
#   - every ELF LOAD segment aligned to 16 KB (-Wl,-z,max-page-size=16384).
#   - APK Signature Scheme v1 + v2 + v3, same keystore as v2.1.1
#     (build/debug.keystore, SHA-256 53a1f3f0...) so in-place updates work.
#
# Needs: Rust with the three Android targets, Android NDK + SDK build-tools
# (35+), JDK 17. Paths default to the ~/workspace/tools layout; override with
# ANDROID_SDK / ANDROID_NDK_HOME / JAVA_HOME / TOOLS.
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
MIN_API=24
export PATH=$CARGO_HOME/bin:$LLVM:${JAVA_HOME:-$TOOLS/jdk17}/bin:$PATH
export ANDROID_NDK_HOME=$NDK
# 16KB page size, same as upstream android/app build.
export RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"

# cross compilers for C code in dependencies (ring) — cc-rs reads CC_<triple>
# and AR_<triple> (underscores, not dashes). A bare CC would leak everywhere.
unset CC CXX AR
export CC_aarch64_linux_android="$LLVM/aarch64-linux-android${MIN_API}-clang"
export CXX_aarch64_linux_android="$LLVM/aarch64-linux-android${MIN_API}-clang++"
export AR_aarch64_linux_android="$LLVM/llvm-ar"
export CC_armv7_linux_androideabi="$LLVM/armv7a-linux-androideabi${MIN_API}-clang"
export CXX_armv7_linux_androideabi="$LLVM/armv7a-linux-androideabi${MIN_API}-clang++"
export AR_armv7_linux_androideabi="$LLVM/llvm-ar"
export CC_x86_64_linux_android="$LLVM/x86_64-linux-android${MIN_API}-clang"
export CXX_x86_64_linux_android="$LLVM/x86_64-linux-android${MIN_API}-clang++"
export AR_x86_64_linux_android="$LLVM/llvm-ar"

# rust target -> Android ABI directory under lib/
TARGETS="aarch64-linux-android:arm64-v8a armv7-linux-androideabi:armeabi-v7a x86_64-linux-android:x86_64"
BUILD=build/rust-apk
OUT=${1:-$HOME/workspace/your_files/zed-android-rust.apk}

rm -rf "$BUILD" && mkdir -p "$BUILD/classes"

echo "== cargo build (release, offline) for: $(echo "$TARGETS" | tr ' ' '\n' | cut -d: -f2 | tr '\n' ' ')=="
for pair in $TARGETS; do
  target=${pair%%:*}
  echo "-- $target"
  # the group returns 0 but pipefail keeps cargo's exit status
  cargo build --release --offline --locked \
    -p zed-rust-ui -p zed-android -p tun2proxy --target "$target" \
    2>&1 | { grep -vE "^warning: profiles for the non root package|^package: |^workspace: " || true; }
done

echo "== collect native libs per ABI =="
for pair in $TARGETS; do
  target=${pair%%:*}; abi=${pair##*:}
  mkdir -p "$BUILD/lib/$abi"
  rel=target/$target/release
  for lib in libzed_rust_ui.so libzed_android.so libtun2proxy.so; do
    so="$rel/$lib"
    # tun2proxy is a dependency cdylib: cargo may only place it under deps/
    if [ ! -f "$so" ] && [ "$lib" = libtun2proxy.so ]; then
      so=$(ls -t "$rel/deps"/libtun2proxy-*.so 2>/dev/null | head -1 || true)
      [ -n "$so" ] && [ -f "$so" ] || { echo "MISSING $abi $lib" >&2; exit 1; }
      TUN_FALLBACK=1
    fi
    [ -f "$so" ] || { echo "MISSING required native lib: $abi $lib" >&2; exit 1; }
    cp "$so" "$BUILD/lib/$abi/$lib"
  done
  ls -lh "$BUILD/lib/$abi"
done

echo "== icon =="
# Launcher icon: Z logo model 33 assets committed in android-rust-app/res (source: android-rust-app/icon-source/model-33-dark-219.png)
ls -lh android-rust-app/res/mipmap-xxxhdpi/ic_launcher.png android-rust-app/res/drawable-nodpi/ic_launcher_*.png

echo "== java shim -> dex (min-api $MIN_API) =="
find shim -name '*.java' > "$BUILD/sources.txt"
javac -encoding UTF-8 -source 17 -target 17 -cp "$ANDROID_JAR" -d "$BUILD/classes" @"$BUILD/sources.txt"
"$BT/d8" --lib "$ANDROID_JAR" --min-api "$MIN_API" --output "$BUILD" \
  $(find "$BUILD/classes" -name '*.class')
ls -lh "$BUILD/classes.dex"

echo "== package =="
"$BT/aapt2" compile --dir android-rust-app/res -o "$BUILD/res.zip"
"$BT/aapt2" link -o "$BUILD/unsigned.apk" \
  -I "$ANDROID_JAR" \
  --manifest android-rust-app/AndroidManifest.xml \
  "$BUILD/res.zip"
# -0 (stored, uncompressed): required for extractNativeLibs="false"
# so Android mmaps the .so straight out of the APK.
(cd "$BUILD" && zip -q -0 unsigned.apk classes.dex lib/*/*.so)
# 16 KB-aligned uncompressed .so entries (Android 15+ 16 KB page devices);
# 4-byte alignment for everything else.
"$BT/zipalign" -f -P 16 4 "$BUILD/unsigned.apk" "$BUILD/aligned.apk"

if [ ! -f build/debug.keystore ]; then
  mkdir -p build
  keytool -genkeypair -keystore build/debug.keystore \
    -storepass android -keypass android -alias debug \
    -keyalg RSA -keysize 2048 -validity 10000 \
    -dname "CN=ZED Rust Debug,O=Carter,C=IR" >/dev/null 2>&1
fi
# v1 (JAR) + v2 + v3: old OEM installers / package managers that only check the
# JAR signature accept it, and modern Android 7+ gets the v2/v3 schemes.
"$BT/apksigner" sign --ks build/debug.keystore --ks-pass pass:android \
  --key-pass pass:android \
  --v1-signing-enabled true --v2-signing-enabled true --v3-signing-enabled true \
  --out "$OUT" "$BUILD/aligned.apk"
"$BT/apksigner" verify --verbose --print-certs "$OUT"
"$BT/zipalign" -c -P 16 4 "$OUT"

echo "== packaging assertions (build fails if any regress) =="
LIST=$(unzip -l "$OUT")
for entry in classes.dex; do
  echo "$LIST" | grep -q " $entry\$" || { echo "APK MISSING $entry" >&2; exit 1; }
  echo "ok: $entry"
done
for pair in $TARGETS; do
  target=${pair%%:*}; abi=${pair##*:}
  rel=target/$target/release
  UI_SO=$BUILD/lib/$abi/libzed_rust_ui.so
  CORE_SO=$BUILD/lib/$abi/libzed_android.so
  TUN_SO=$BUILD/lib/$abi/libtun2proxy.so
  for lib in libzed_rust_ui.so libzed_android.so libtun2proxy.so; do
    echo "$LIST" | grep -q " lib/$abi/$lib\$" || { echo "APK MISSING lib/$abi/$lib" >&2; exit 1; }
    echo "ok: lib/$abi/$lib"
  done
  # NativeActivity entry + android_main + shim JNI surface must be exported
  UI_SYMS=$("$LLVM/llvm-readelf" --dyn-syms -W "$UI_SO")
  for sym in ANativeActivity_onCreate android_main android_on_create eglGetDisplay eglSwapBuffers glDrawArrays; do
    echo "$UI_SYMS" | grep -q " $sym\$" || { echo "$abi libzed_rust_ui.so MISSING symbol $sym" >&2; exit 1; }
    echo "ok: $abi symbol $sym"
  done
  CORE_SYMS=$("$LLVM/llvm-readelf" --dyn-syms -W "$CORE_SO")
  for sym in Java_app_zed_proxy_Core_nativeEnsureCa \
      Java_app_zed_proxy_Core_nativeStart \
      Java_app_zed_proxy_Core_nativeStop \
      Java_app_zed_proxy_Core_nativeIsRunning \
      Java_app_zed_proxy_Core_nativeDrainLog; do
    echo "$CORE_SYMS" | grep -q " $sym\$" || { echo "$abi libzed_android.so MISSING symbol $sym" >&2; exit 1; }
    echo "ok: $abi symbol $sym"
  done
  # No DT_NEEDED outside the Android system set (a missing bundled .so
  # here is exactly the class of bug that crashed v7-era packaging)
  for so in "$UI_SO" "$CORE_SO" "$TUN_SO"; do
    for need in $("$LLVM/llvm-readelf" -d "$so" | sed -n 's/.*Shared library: \[\(.*\)\]/\1/p'); do
      case "$need" in
        libc.so|libm.so|libdl.so|liblog.so|libandroid.so|libEGL.so|libGLESv3.so|libGLESv2.so) ;;
        *) echo "$so needs non-system $need (not packaged)" >&2; exit 1 ;;
      esac
    done
    # 16KB page alignment on every LOAD segment
    "$LLVM/llvm-readelf" -lW "$so" | awk '$1=="LOAD" && $NF!="0x4000" {bad=1} END {exit bad}' \
      || { echo "$so LOAD segment not 16KB-aligned" >&2; exit 1; }
    echo "ok: $abi $(basename "$so") DT_NEEDED + 16KB ELF alignment"
  done
done
BADGING=$("$BT/aapt2" dump badging "$OUT")
echo "$BADGING" | head -8
echo "$BADGING" | grep -q "package: name='app.zed.proxy.rust12' versionCode='202' versionName='2.1.2'" || { echo "wrong package/version" >&2; exit 1; }
echo "$BADGING" | grep -q "minSdkVersion:'24'" || { echo "wrong minSdk" >&2; exit 1; }
echo "$BADGING" | grep -q "application-label:'ZED'" || { echo "wrong label" >&2; exit 1; }
for abi in arm64-v8a armeabi-v7a x86_64; do
  echo "$BADGING" | grep -q "native-code: .*'$abi'" \
    || { echo "wrong ABI list (missing $abi)" >&2; exit 1; }
done
echo "ok: badging (package, version 2.1.2/202, minSdk 24, all 3 ABIs)"
ls -lh "$OUT"
unzip -l "$OUT"
