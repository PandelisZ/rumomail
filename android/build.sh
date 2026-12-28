#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
sdk=${ANDROID_HOME:-"$HOME/Library/Android/sdk"}
ndk=${ANDROID_NDK_HOME:-"$sdk/ndk/28.2.13676358"}
case "$(uname -s)" in
  Darwin) host=darwin-x86_64 ;;
  Linux) host=linux-x86_64 ;;
  *) echo 'Use macOS or Linux' >&2; exit 1 ;;
esac
bin="$ndk/toolchains/llvm/prebuilt/$host/bin"
export CC_aarch64_linux_android="$bin/aarch64-linux-android31-clang"
export CXX_aarch64_linux_android="$bin/aarch64-linux-android31-clang++"
export AR_aarch64_linux_android="$bin/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_aarch64_linux_android"
cargo build --locked --target-dir target --target aarch64-linux-android

tools="$sdk/build-tools/36.0.0"
out="$PWD/target/apk"
mkdir -p "$out/lib/arm64-v8a" "$out/res/drawable-nodpi"
cp ../assets/app-icon/app-icon-256.webp "$out/res/drawable-nodpi/icon.webp"
"$bin/llvm-strip" --strip-debug target/aarch64-linux-android/debug/librumomail_android.so \
    -o "$out/lib/arm64-v8a/librumomail_android.so"
"$tools/aapt" package -f -M AndroidManifest.xml -S "$out/res" -S res \
    -I "$sdk/platforms/android-36/android.jar" -F "$out/base.apk"
# Compile the input and accessibility host from the same revision as the Rust glue.
mobile=$(cargo metadata --locked --format-version 1 --filter-platform aarch64-linux-android |
    python3 -c 'import json,sys; print(next(p["manifest_path"] for p in json.load(sys.stdin)["packages"] if p["name"] == "gpui-mobile"))')
java_src="$(dirname "$mobile")/src/android/java/dev/gpui/mobile"
classes=$(mktemp -d "$out/classes.XXXXXX")
trap 'rm -rf "$classes"' EXIT
jar="$sdk/platforms/android-36/android.jar"
javac --release 17 -classpath "$jar" -d "$classes" \
    MailActivity.java "$java_src/GpuiInputActivity.java" "$java_src/GpuiPlatformView.java"
"$tools/d8" --min-api 31 --lib "$jar" --output "$out" "$classes"/dev/gpui/mobile/*.class "$classes"/com/rumomail/preview/*.class
cd "$out"
zip -q -1 base.apk classes.dex lib/arm64-v8a/librumomail_android.so
"$tools/zipalign" -f 4 base.apk aligned.apk
if [[ ! -f debug.keystore ]]; then
    keytool -genkeypair -keystore debug.keystore -storepass android -keypass android \
        -alias androiddebugkey -keyalg RSA -validity 3650 -dname "CN=Android Debug"
fi
"$tools/apksigner" sign --ks debug.keystore --ks-pass pass:android --out RumoMail.apk aligned.apk
"$tools/apksigner" verify RumoMail.apk
echo "$out/RumoMail.apk"
