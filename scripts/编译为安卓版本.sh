#!/usr/bin/env bash
# Build the TOTP Vault APK and stop; installing/launching stays in 安卓-启动.sh.
# A thin wrapper so the build entry follows the other platforms' naming
# (编译为视窗版本.sh / 编译为苹果手机版本.command) without a second copy of
# the build: the Android build lives in exactly one script.
#
# Usage:
#   ./scripts/编译为安卓版本.sh                  # debug, x86_64 (emulator)
#   ./scripts/编译为安卓版本.sh --release        # release, x86_64
#   ./scripts/编译为安卓版本.sh --abi arm64-v8a --release
#
# The signed APK lands in target/android/totp-vault/<abi>/. Toolchain: JDK 21,
# kotlinc, Python 3 and the Android SDK/NDK (see 安卓-启动.sh).
set -euo pipefail

DIR="$(cd "$(dirname "$0")" && pwd)"

case "${1:-}" in
  -h|--help)
    sed -n '2,14p' "$0"
    exit 0
    ;;
esac

exec "$DIR/安卓-启动.sh" --build-only "$@"