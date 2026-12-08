#!/usr/bin/env bash
# Build the TOTP Vault APK for Android without Gradle, then install and launch it on a
# running emulator or connected device. Modeled on rune/scripts/android-run.sh.
#
# Usage:
#   ./scripts/安卓-启动.sh                    # x86_64 (emulator), install + launch
#   ./scripts/安卓-启动.sh --build-only       # leave the APK in target/android/totp-vault/<abi>/
#   ./scripts/安卓-启动.sh --abi arm64-v8a    # real arm64 device
#   ./scripts/安卓-启动.sh --release          # release profile (opt-level=z, lto)
#
# Toolchain (one time):
#   rustup target add x86_64-linux-android aarch64-linux-android
#   # JDK 21, the Kotlin compiler (kotlinc) and Python 3 must be on PATH;
#   # set PYTHON / KOTLINC to override. Windows: run this from Git Bash.
#   export ANDROID_HOME=$HOME/Android/Sdk
#   sdkmanager "platform-tools" "platforms;android-35" "build-tools;35.0.0" \
#              "ndk;27.2.12479018" "emulator" "system-images;android-35;google_apis;x86_64"
#   avdmanager create avd -n totp-avd -k "system-images;android-35;google_apis;x86_64" -d pixel_6
#   "$ANDROID_HOME/emulator/emulator" -avd totp-avd &
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BUILD_ONLY=0
PROFILE="debug"
CARGO_PROFILE_ARGS=()
ABI="x86_64"
MANIFEST_DIR="$ROOT/android"
PKG="totp-vault"
LIB_STEM="totp_vault"

while [ "$#" -gt 0 ]; do
  case "$1" in
    --build-only) BUILD_ONLY=1 ;;
    --release) PROFILE="release"; CARGO_PROFILE_ARGS=(--release) ;;
    --abi) shift; ABI="$1" ;;
    --help|-h)
      sed -n '2,19p' "$0"
      exit 0
      ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done

case "$ABI" in
  arm64-v8a) TARGET="aarch64-linux-android" ;;
  x86_64) TARGET="x86_64-linux-android" ;;
  *) echo "unsupported ABI: $ABI (expected arm64-v8a or x86_64)" >&2; exit 2 ;;
esac

SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
if [ -z "$SDK" ] || [ ! -d "$SDK" ]; then
  echo "ANDROID_HOME (or ANDROID_SDK_ROOT) is not set" >&2
  exit 1
fi

NDK="${ANDROID_NDK_LATEST_HOME:-${ANDROID_NDK_HOME:-}}"
if [ -z "$NDK" ] && [ -d "$SDK/ndk" ]; then
  NDK="$(ls -1d "$SDK"/ndk/* 2>/dev/null | sort -V | tail -n 1)"
fi
if [ -z "$NDK" ] || [ ! -d "$NDK" ]; then
  echo "Android NDK not found (set ANDROID_NDK_LATEST_HOME or ANDROID_NDK_HOME)" >&2
  exit 1
fi

PLATFORM_DIR="$(ls -1d "$SDK"/platforms/android-* 2>/dev/null | sort -V | tail -n 1)"
BUILD_TOOLS="$(ls -1d "$SDK"/build-tools/* 2>/dev/null | sort -V | tail -n 1)"
ANDROID_JAR="$PLATFORM_DIR/android.jar"

HOST_OS="$(uname -s)"
case "$HOST_OS" in
  Darwin*) PREBUILT="darwin-x86_64" ;;
  MINGW*|MSYS*|CYGWIN*) PREBUILT="windows-x86_64" ;;
  *) PREBUILT="linux-x86_64" ;;
esac

# The Windows build-tools and platform-tools ship executables with a suffix
# (aapt2.exe, d8.bat, adb.exe); Linux and macOS use the bare name. Find either.
find_tool() {
  dir="$1"
  name="$2"
  # On Windows every real tool is an .exe/.bat/.cmd; the NDK also ships
  # extensionless MSYS shell wrappers that a Windows child process cannot run,
  # so the suffix must win. Unix prefers the bare name.
  if [ "$PREBUILT" = "windows-x86_64" ]; then
    set -- .exe .bat .cmd
  else
    set -- "" .exe
  fi
  for ext in "$@"; do
    if [ -f "$dir/$name$ext" ]; then
      printf '%s\n' "$dir/$name$ext"
      return 0
    fi
  done
  return 1
}

AAPT2="$(find_tool "$BUILD_TOOLS" aapt2 || true)"
D8="$(find_tool "$BUILD_TOOLS" d8 || true)"
ZIPALIGN="$(find_tool "$BUILD_TOOLS" zipalign || true)"
APKSIGNER="$(find_tool "$BUILD_TOOLS" apksigner || true)"
if [ ! -f "$ANDROID_JAR" ] || [ -z "$AAPT2" ] || [ -z "$D8" ] || [ -z "$ZIPALIGN" ] || [ -z "$APKSIGNER" ]; then
  echo "Android SDK platform or build-tools (aapt2, d8, zipalign, apksigner) missing under $SDK" >&2
  exit 1
fi

# `adb` is on PATH on CI, under the SDK on a plain install, and adb.exe on Windows.
ADB="${ADB:-$(command -v adb || true)}"
if [ -z "$ADB" ]; then
  ADB="$(find_tool "$SDK/platform-tools" adb || true)"
fi
if [ -z "$ADB" ]; then
  echo "adb not found (install platform-tools or set ADB)" >&2
  exit 1
fi

# The script only needs the standard library (json), not a virtualenv. Windows
# also has the Microsoft Store `python3` alias, which is not a Python at all:
# probe it instead of trusting the name.
PYTHON="${PYTHON:-$(command -v python3 || true)}"
if [ -z "$PYTHON" ] || ! "$PYTHON" -c 'import sys' >/dev/null 2>&1; then
  PYTHON="$(command -v python || true)"
fi
if [ -z "$PYTHON" ] || ! "$PYTHON" -c 'import sys' >/dev/null 2>&1; then
  echo "Python 3 not found (install Python 3 or set PYTHON)" >&2
  exit 1
fi

NDK_BIN="$NDK/toolchains/llvm/prebuilt/$PREBUILT/bin"
if [ "$PREBUILT" = "windows-x86_64" ]; then
  # The Windows NDK ships <target><api>-clang.cmd next to an extensionless MSYS
  # shell script of the same name; only the .cmd runs from a Windows child process.
  CC_PATH="$(ls -1 "$NDK_BIN/$TARGET"*-clang.cmd 2>/dev/null | sort -V | tail -n 1)"
else
  CC_PATH="$(ls -1 "$NDK_BIN/$TARGET"*-clang 2>/dev/null | sort -V | tail -n 1)"
fi
AR_PATH="$(find_tool "$NDK_BIN" llvm-ar || true)"
RANLIB_PATH="$(find_tool "$NDK_BIN" llvm-ranlib || true)"
if [ -z "$CC_PATH" ] || [ ! -f "$CC_PATH" ] || [ -z "$AR_PATH" ] || [ -z "$RANLIB_PATH" ]; then
  echo "Android NDK toolchain not found for $TARGET in $NDK_BIN" >&2
  exit 1
fi

TARGET_ENV="${TARGET//-/_}"
TARGET_UPPER="$(printf '%s' "$TARGET_ENV" | tr '[:lower:]' '[:upper:]')"
export "CC_${TARGET_ENV}=$CC_PATH"
export "AR_${TARGET_ENV}=$AR_PATH"
export "RANLIB_${TARGET_ENV}=$RANLIB_PATH"
export "CARGO_TARGET_${TARGET_UPPER}_LINKER=$CC_PATH"

# The Kotlin host is Rune's, not copied into this repo: it is the same Activity/View the
# Rune examples ship. Rune is a path dependency on ../rune, so `cargo metadata` reports that
# checkout directly; RUNE_DIR still overrides it for a temporary experiment.
if [ -n "${RUNE_DIR:-}" ]; then
  RUNE_CRATE="$RUNE_DIR/crates/rune"
else
  RUNE_CRATE="$(cargo metadata --format-version 1 --manifest-path "$ROOT/Cargo.toml" \
    | "$PYTHON" -c 'import json,os,sys
for p in json.load(sys.stdin)["packages"]:
    if p["name"] == "rune":
        print(os.path.dirname(p["manifest_path"]))
        break')"
fi
# Git Bash reports the Windows path (D:\web\rune\...); the tests below want the MSYS form.
case "${RUNE_CRATE:-}" in
  ?:*) command -v cygpath >/dev/null 2>&1 && RUNE_CRATE="$(cygpath -u "$RUNE_CRATE")" ;;
esac
if [ -z "${RUNE_CRATE:-}" ] || [ ! -d "$RUNE_CRATE/android/src/main/java/dev/rune" ]; then
  echo "Rune Kotlin host not found under ${RUNE_CRATE:-<unresolved>} (is ../rune checked out?)" >&2
  exit 1
fi

KOTLINC="${KOTLINC:-$(command -v kotlinc || command -v kotlinc.bat || true)}"
# On Windows the Unix `kotlinc` launcher builds a ':'-separated classpath that a
# Windows JVM cannot read. Prefer the .bat next to it (Rust 1.77+ runs batch
# files through cmd.exe, so this also works for the toolchain wrappers below).
case "$HOST_OS" in
  MINGW*|MSYS*|CYGWIN*)
    if [ -n "$KOTLINC" ] && [ -f "$(dirname "$KOTLINC")/kotlinc.bat" ]; then
      KOTLINC="$(dirname "$KOTLINC")/kotlinc.bat"
    fi
    ;;
esac
if [ -z "$KOTLINC" ] && [ -x "$HOME/kotlinc/bin/kotlinc" ]; then
  KOTLINC="$HOME/kotlinc/bin/kotlinc"
fi
if [ -z "$KOTLINC" ] && [ -f "$HOME/kotlinc/bin/kotlinc.bat" ]; then
  KOTLINC="$HOME/kotlinc/bin/kotlinc.bat"
fi
if [ -z "$KOTLINC" ]; then
  echo "kotlinc not found (install the Kotlin compiler or set KOTLINC)" >&2
  exit 1
fi

echo "Building $PKG ($TARGET, $PROFILE)..."
cargo build --manifest-path "$ROOT/Cargo.toml" --target "$TARGET" -p "$PKG" --lib "${CARGO_PROFILE_ARGS[@]}"

# Respect a redirected CARGO_TARGET_DIR instead of assuming ./target.
TARGET_DIR="$(cargo metadata --format-version 1 --no-deps --manifest-path "$ROOT/Cargo.toml" \
  | "$PYTHON" -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')"
SO_PATH="$TARGET_DIR/$TARGET/$PROFILE/lib${LIB_STEM}.so"
if [ ! -f "$SO_PATH" ]; then
  echo "expected shared library not found: $SO_PATH" >&2
  exit 1
fi

OUT="$TARGET_DIR/android/$PKG/$ABI"
rm -rf "$OUT"
mkdir -p "$OUT/classes" "$OUT/dex" "$OUT/apk/lib/$ABI"

echo "Compiling Kotlin host (dev.rune)..."
"$KOTLINC" -cp "$ANDROID_JAR" -jvm-target 11 -d "$OUT/classes.jar" \
  "$RUNE_CRATE"/android/src/main/java/dev/rune/*.kt

KOTLIN_HOME="$(cd "$(dirname "$KOTLINC")/.." && pwd)"
KOTLIN_STDLIB=""
if [ -f "$KOTLIN_HOME/lib/kotlin-stdlib.jar" ]; then
  KOTLIN_STDLIB="$KOTLIN_HOME/lib/kotlin-stdlib.jar"
elif [ -f "$KOTLIN_HOME/libexec/lib/kotlin-stdlib.jar" ]; then
  KOTLIN_STDLIB="$KOTLIN_HOME/libexec/lib/kotlin-stdlib.jar"
fi

D8_INPUTS=("$OUT/classes.jar")
if [ -n "$KOTLIN_STDLIB" ]; then
  D8_INPUTS+=("$KOTLIN_STDLIB")
fi

"$D8" --lib "$ANDROID_JAR" --min-api 26 --output "$OUT/dex" "${D8_INPUTS[@]}"

echo "Packaging APK..."
RES_DIR="$MANIFEST_DIR/res"
if [ ! -d "$RES_DIR" ]; then
  echo "expected icon resources not found: $RES_DIR" >&2
  exit 1
fi
"$AAPT2" compile --dir "$RES_DIR" -o "$OUT/res.zip"
"$AAPT2" link -I "$ANDROID_JAR" \
  --manifest "$MANIFEST_DIR/AndroidManifest.xml" -o "$OUT/unaligned.apk" "$OUT/res.zip"

cp "$OUT/dex/classes.dex" "$OUT/apk/classes.dex"
cp "$SO_PATH" "$OUT/apk/lib/$ABI/lib${LIB_STEM}.so"

# `zip` exists on Linux/macOS; a plain Windows install usually has none. Python's
# zipfile appends without rewriting the aapt2-produced entries, which matters for
# resources.arsc.
if command -v zip >/dev/null 2>&1; then
  (cd "$OUT/apk" && zip -q -r "$OUT/unaligned.apk" classes.dex "lib/$ABI/lib${LIB_STEM}.so")
else
  "$PYTHON" - "$OUT/unaligned.apk" "$OUT/apk" classes.dex "lib/$ABI/lib${LIB_STEM}.so" <<'PY'
import os
import sys
import zipfile

apk, root = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(apk, "a", zipfile.ZIP_DEFLATED) as archive:
    for name in sys.argv[3:]:
        archive.write(os.path.join(root, name), name)
PY
fi

"$ZIPALIGN" -f -p 4 "$OUT/unaligned.apk" "$OUT/aligned.apk"

# A supplied keystore (ANDROID_KEYSTORE) must keep the same key across builds or an
# update cannot install over the previous APK. CI restores one from a secret; without
# it this falls back to a throwaway debug key, which is only good for fresh installs.
KEYSTORE="${ANDROID_KEYSTORE:-$TARGET_DIR/android/debug.keystore}"
KS_PASS="${ANDROID_KEYSTORE_PASS:-android}"
KEY_ALIAS="${ANDROID_KEY_ALIAS:-androiddebugkey}"
KEY_PASS="${ANDROID_KEY_PASS:-$KS_PASS}"
if [ ! -f "$KEYSTORE" ]; then
  mkdir -p "$(dirname "$KEYSTORE")"
  keytool -genkeypair -noprompt \
    -keystore "$KEYSTORE" -storepass "$KS_PASS" -keypass "$KEY_PASS" \
    -alias "$KEY_ALIAS" -keyalg RSA -keysize 2048 -validity 10000 \
    -dname "CN=TOTP Vault Debug,O=TOTP Vault,C=US" >/dev/null 2>&1
fi

APK="$OUT/${PKG}-${ABI}.apk"
"$APKSIGNER" sign \
  --ks "$KEYSTORE" --ks-pass "pass:$KS_PASS" \
  --ks-key-alias "$KEY_ALIAS" --key-pass "pass:$KEY_PASS" \
  --out "$APK" "$OUT/aligned.apk"

echo "Built APK: $APK"
if [ "$BUILD_ONLY" -eq 1 ]; then
  exit 0
fi

APP_ID="$(awk -F'"' '/package=/{print $2; exit}' "$MANIFEST_DIR/AndroidManifest.xml")"
echo "Installing and launching $APP_ID..."
"$ADB" install -r "$APK"
"$ADB" shell am start -n "$APP_ID/dev.rune.RuneActivity"
