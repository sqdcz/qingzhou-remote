#!/usr/bin/env bash
# 轻舟远程 · Android 构建
#
#   scripts/build-android.sh              # 编 APK（debug）
#   scripts/build-android.sh --release    # 编 release APK
#   scripts/build-android.sh --lib-only   # 只编 Rust .so
#
# 前置：ANDROID_HOME / ANDROID_NDK_HOME 指向 SDK 与 NDK
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CORE="$ROOT/client/android-core"
APP="$ROOT/client/android"
ABIS=("arm64-v8a:aarch64-linux-android" "armeabi-v7a:armv7-linux-androideabi" "x86_64:x86_64-linux-android")

MODE="debug"
LIB_ONLY=0
for a in "$@"; do
  case "$a" in
    --release) MODE="release" ;;
    --lib-only) LIB_ONLY=1 ;;
  esac
done

: "${ANDROID_HOME:?请设置 ANDROID_HOME}"
: "${ANDROID_NDK_HOME:?请设置 ANDROID_NDK_HOME}"

echo "==> 编译 Rust 核心（3 个 ABI）"
for pair in "${ABIS[@]}"; do
  abi="${pair%%:*}"
  triple="${pair##*:}"
  echo "--- $abi ($triple)"
  ( cd "$CORE" && cargo build --release --target "$triple" )
  out="$APP/app/src/main/jniLibs/$abi"
  mkdir -p "$out"
  cp "$CORE/target/$triple/release/libqz_android_core.so" "$out/"
done

echo "==> .so 产物："
find "$APP/app/src/main/jniLibs" -name '*.so' -exec ls -lh {} \; | awk '{print "   ", $9, $5}'

[[ $LIB_ONLY -eq 1 ]] && { echo "只编库，结束"; exit 0; }

echo "==> Gradle 打包"
( cd "$APP" && ./gradlew assemble${MODE^} --no-daemon )

echo
echo "==> APK："
find "$APP/app/build/outputs/apk" -name '*.apk' -exec ls -lh {} \; | awk '{print "   ", $9, $5}'
