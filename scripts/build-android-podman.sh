#!/usr/bin/env bash
# Builds the Rust core for Android (cargo-ndk) and the debug APK inside Podman.
#
#   scripts/build-android-podman.sh                 # unit tests + debug APK
#   GRADLE_TASKS="assembleDebug" scripts/build-android-podman.sh
#
# Everything downloadable (SDK packages, NDK, rustup toolchain, cargo-ndk, Gradle, Maven deps,
# Rust target dir) is cached in the Podman volume $CACHE_VOLUME, so reruns are fast and the
# image itself is never modified.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
IMAGE=${IMAGE:-localhost/openclaw-android-build:latest}
CACHE_VOLUME=${CACHE_VOLUME:-voice-companion-android-cache}
GRADLE_TASKS=${GRADLE_TASKS:-testDebugUnitTest assembleDebug}
ABIS=${ABIS:-arm64-v8a x86_64}

podman volume exists "$CACHE_VOLUME" || podman volume create "$CACHE_VOLUME" >/dev/null

podman run --rm \
  -v "$CACHE_VOLUME":/cache \
  -v "$ROOT":/src \
  -w /src \
  -e GRADLE_TASKS="$GRADLE_TASKS" \
  -e ABIS="$ABIS" \
  "$IMAGE" bash /src/scripts/android-build-inside.sh

APK="$ROOT/android/app/build/outputs/apk/debug/app-debug.apk"
if [[ "$GRADLE_TASKS" == *assembleDebug* ]]; then
  test -s "$APK" || { echo "APK missing: $APK" >&2; exit 1; }
  echo "APK: $APK ($(du -h "$APK" | cut -f1))"
fi
