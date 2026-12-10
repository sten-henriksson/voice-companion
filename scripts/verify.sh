#!/usr/bin/env bash
# Full verification: Rust tests + clippy on the host, then the Podman Android build
# (cargo-ndk + ./gradlew testDebugUnitTest assembleDebug). Prints a short summary.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"
# Repo-local target dir and no compiler wrapper, so a global cargo config can't interfere.
export CARGO_TARGET_DIR="$ROOT/target" RUSTC_WRAPPER=

echo "== cargo fmt --check"; cargo fmt --all -- --check
echo "== cargo clippy"; cargo clippy -q --all-targets --features android -- -D warnings
echo "== cargo test"; cargo test -p voice-core 2>&1 | tee /tmp/voice-core-test.$$ | grep -E "^test result|FAILED|panicked"
passed=$(grep -E "^test result" /tmp/voice-core-test.$$ | awk '{s+=$4} END {print s}')
failed=$(grep -E "^test result" /tmp/voice-core-test.$$ | awk '{s+=$6} END {print s}')
rm -f /tmp/voice-core-test.$$
[ "$failed" = 0 ] || { echo "rust tests failed: $failed"; exit 1; }

echo "== android (podman)"
rm -rf android/app/build/test-results android/app/build/outputs/apk
scripts/build-android-podman.sh

kt=$(cat android/app/build/test-results/testDebugUnitTest/*.xml | grep -o 'tests="[0-9]*"' | grep -o '[0-9]*' | awk '{s+=$1} END {print s+0}')
ktf=$(cat android/app/build/test-results/testDebugUnitTest/*.xml | grep -oE '(failures|errors)="[0-9]*"' | grep -o '[0-9]*' | awk '{s+=$1} END {print s+0}')
APK=android/app/build/outputs/apk/debug/app-debug.apk
libs=$(unzip -l "$APK" | grep -c 'lib/.*/libvoice_core.so')
[ "$ktf" = 0 ] && [ "$libs" -ge 2 ] || { echo "android checks failed (kotlin failures=$ktf, native libs=$libs)"; exit 1; }
echo "VERIFY OK: rust tests passed=$passed, kotlin unit tests=$kt (0 failed), apk=$APK sha256=$(sha256sum "$APK" | cut -c1-16) native_libs=$libs"
