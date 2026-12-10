#!/usr/bin/env bash
# Runs INSIDE the build container (see build-android-podman.sh). Idempotent bootstrap + build.
set -euo pipefail

NDK_VERSION=27.2.12479018
SDK=/cache/sdk
export ANDROID_HOME=$SDK ANDROID_SDK_ROOT=$SDK
export ANDROID_NDK_HOME=$SDK/ndk/$NDK_VERSION
export CARGO_HOME=/cache/cargo RUSTUP_HOME=/cache/rustup
export PATH=$CARGO_HOME/bin:$PATH
export GRADLE_USER_HOME=/cache/gradle
export CARGO_TARGET_DIR=/cache/target/voice-companion

# --- bootstrap (first run only) --------------------------------------------------------
if [ ! -d "$SDK/cmdline-tools" ]; then
  mkdir -p "$SDK" && cp -a /opt/android-sdk/. "$SDK/"
fi
if [ ! -d "$ANDROID_NDK_HOME" ] || [ ! -d "$SDK/platforms/android-35" ] || [ ! -d "$SDK/build-tools/35.0.0" ]; then
  yes | "$SDK/cmdline-tools/latest/bin/sdkmanager" --sdk_root="$SDK" \
    "platforms;android-35" "build-tools;35.0.0" "ndk;$NDK_VERSION" "platform-tools" >/dev/null
fi
if [ ! -x "$CARGO_HOME/bin/rustup" ]; then
  curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --no-modify-path
fi
rustup target add aarch64-linux-android x86_64-linux-android >/dev/null
command -v cargo-ndk >/dev/null || cargo install cargo-ndk --locked

echo "== toolchain"
java -version 2>&1 | head -1
rustc --version
cargo ndk --version
echo "NDK $NDK_VERSION, SDK platforms: $(ls "$SDK/platforms" | tr '\n' ' ')"

# --- Rust core -> jniLibs ----------------------------------------------------------------
JNI=/src/android/app/src/main/jniLibs
rm -rf "$JNI"
targets=()
for abi in $ABIS; do targets+=(-t "$abi"); done
echo "== cargo ndk ${targets[*]}"
cargo ndk "${targets[@]}" --platform 29 -o "$JNI" build --release -p voice-core --features android
find "$JNI" -name '*.so' -exec ls -la {} \;

# --- Android app ---------------------------------------------------------------------------
echo "== gradle $GRADLE_TASKS"
cd /src/android
./gradlew --no-daemon --stacktrace $GRADLE_TASKS
