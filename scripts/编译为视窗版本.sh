#!/usr/bin/env bash
# 把 TOTP Vault 编译成 Windows 上双击就能打开的桌面程序，并直接启动它测试。
#
#   ./scripts/编译为视窗版本.sh             发布构建（完整 LTO + 单 codegen unit，慢但体积最小），产出 dist/Windows/ 并打开
#   ./scripts/编译为视窗版本.sh --fast      快速构建：关闭 LTO，只适合本地反复调试
#   ./scripts/编译为视窗版本.sh --debug     更快的 debug 构建（日志直接可见）
#   ./scripts/编译为视窗版本.sh --no-open   只构建，不启动
#   ./scripts/编译为视窗版本.sh --no-zip    不生成发布 zip
#   ./scripts/编译为视窗版本.sh --check     构建前跑 cargo check --all-targets + cargo test --workspace
#   ./scripts/编译为视窗版本.sh --rebuild   忽略缓存，强制重新编译
#
# 源码（src/、crates/、assets/、Cargo.toml、Cargo.lock）没变时直接复用上次的
# dist/Windows/totp-vault.exe，不调用 cargo，也不重新复制或打包。
#
# 产物：
#   dist/Windows/totp-vault.exe               双击运行；同目录带 LICENSE、README、SECURITY
#   dist/totp-vault-<版本>-windows-<架构>.zip  整个文件夹的压缩包
#
# 依赖：Windows 上的 Git Bash 或 MSYS2、Rust 工具链（MSVC 目标）、
#       Visual Studio Build Tools 的「使用 C++ 的桌面开发」组件（提供 link.exe）。
#       需要同级的 Rune 检出 ../rune（Cargo.toml 里的路径依赖），构建不会联网拉取框架。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

APP=totp-vault
DIST="$ROOT/dist"
OUT_DIR="$DIST/Windows"
RUN_CHECKS=0
OPEN_APP=1
BUILD_ZIP=1
FAST=0
FORCE=0
PROFILE=release
CARGO_PROFILE_ARGS=(--release)

say()  { printf '\n\033[1;36m==> %s\033[0m\n' "$*"; }
warn() { printf '\033[1;33m警告: %s\033[0m\n' "$*" >&2; }
die()  { printf '\n\033[1;31m错误: %s\033[0m\n' "$*" >&2; exit 1; }

usage() {
    cat <<'EOF'
用法: 编译为视窗版本.sh [开关]

  （无开关）      发布构建：完整 LTO + 单 codegen unit，慢但产物体积最小
  -f, --fast      快速构建：关闭 LTO，适合本地反复调试
  -d, --debug     用 debug profile 构建（最快，日志直接可见）
  -n, --no-open   构建完不自动打开
      --no-zip    不生成发布 zip
  -c, --check     构建前跑 cargo check --all-targets 与 cargo test --workspace
      --rebuild   忽略源码缓存，强制重新编译
  -s, --ship      兼容旧用法：发布构建（现在默认就是）
  -h, --help      显示本帮助

源码没变时直接复用 dist 里上次的 exe，不再调用 cargo。

产物：
  dist/Windows/totp-vault.exe                 双击即可运行，无需安装
  dist/totp-vault-<版本>-windows-<架构>.zip   可发给别的 Windows 机器
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        -d|--debug)   PROFILE=debug; CARGO_PROFILE_ARGS=() ;;
        -n|--no-open) OPEN_APP=0 ;;
        --no-zip)     BUILD_ZIP=0 ;;
        -c|--check)   RUN_CHECKS=1 ;;
        -f|--fast)    FAST=1 ;;   # 本地反复调试用；默认是完整 LTO 的发布构建
        -s|--ship|--full) FAST=0 ;;   # 现在默认就是发布构建，保留是为了不打断旧习惯
        --rebuild|--force) FORCE=1 ;;
        -h|--help)    usage; exit 0 ;;
        *)            die "未知参数：$1（用 --help 查看用法）" ;;
    esac
    shift
done

# ---- 前置检查 ----
case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*) ;;
    *) die "这个脚本要在 Windows 的 Git Bash 或 MSYS2 里运行。当前系统：$(uname -s)" ;;
esac

command -v cargo >/dev/null 2>&1 || die "未找到 cargo，请先安装 Rust 工具链：https://rustup.rs"
command -v cygpath >/dev/null 2>&1 || die "未找到 cygpath，请在 Git Bash / MSYS2 里运行。"
[ -f "$ROOT/Cargo.toml" ] || die "脚本的上一级目录不是 totp-vault 项目根目录。"
[ -f "$ROOT/assets/icons/totp-vault.ico" ] || die "缺少 Windows 图标：assets/icons/totp-vault.ico"

HOST="$(rustc -vV | sed -n 's/^host: //p')"
case "$HOST" in
    x86_64-pc-windows-msvc)  ARCH=x86_64 ;;
    aarch64-pc-windows-msvc) ARCH=arm64 ;;
    x86_64-pc-windows-gnu)   ARCH=x86_64; warn "当前是 MinGW 工具链；产物可能还需要同目录的 MinGW DLL 才能双击运行。" ;;
    aarch64-pc-windows-gnu)  ARCH=arm64;  warn "当前是 MinGW 工具链；产物可能还需要同目录的 MinGW DLL 才能双击运行。" ;;
    *) die "当前工具链不是 Windows 目标（host: $HOST）。请安装 Windows 版 Rust：https://rustup.rs" ;;
esac

if [ "$PROFILE" = release ] && [ "$FAST" -eq 1 ]; then
    export CARGO_PROFILE_RELEASE_LTO=false
    export CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
    export CARGO_PROFILE_RELEASE_OPT_LEVEL=2
fi

case "$PROFILE:$FAST" in
    release:1) BUILD_MODE=fast ;;
    release:0) BUILD_MODE=ship ;;
    *)         BUILD_MODE=debug ;;
esac

VERSION="$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n1)"
[ -n "$VERSION" ] || die "无法从 Cargo.toml 读取版本号。"

PKG="${APP}-${VERSION}-windows-${ARCH}"
ZIP_FILE="$DIST/${PKG}.zip"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
BIN="$TARGET_DIR/$PROFILE/${APP}.exe"

# 旧实例会锁住 dist 里的 exe，也会被单实例机制带到前台，让人误以为新构建没生效。
stop_running_instances() {
    local count
    count="$(powershell.exe -NoProfile -Command "@(Get-Process -Name '${APP}' -ErrorAction SilentlyContinue).Count" 2>/dev/null | tr -d '\r' || true)"
    if [ -n "${count:-}" ] && [ "$count" -gt 0 ] 2>/dev/null; then
        say "关闭正在运行的旧实例（$count 个）"
        powershell.exe -NoProfile -Command "Get-Process -Name '${APP}' -ErrorAction SilentlyContinue | Stop-Process -Force" >/dev/null 2>&1 || true
    fi
}

# ---- 缓存判定 ----
# 源码没变就复用上次的 dist 产物：cargo 自己也会跳过编译，但这里连复制、压缩
# 和上面的检查一起跳过，重复运行就接近“直接打开窗口”。
STAMP="$TARGET_DIR/.totp-vault-build.stamp"

input_fingerprint() {
    {
        printf 'mode=%s profile=%s arch=%s version=%s toolchain=%s\n' \
            "$BUILD_MODE" "$PROFILE" "$ARCH" "$VERSION" "$(rustc -vV | tr '\n' ' ')"
        if [ -f "$ROOT/rust-toolchain.toml" ]; then
            sha256sum "$ROOT/rust-toolchain.toml"
        fi
        find "$ROOT/Cargo.toml" "$ROOT/Cargo.lock" "$ROOT/build.rs" \
             "$ROOT/src" "$ROOT/crates" "$ROOT/assets" -type f -print0 \
            | LC_ALL=C sort -z | xargs -0 sha256sum
    } | sha256sum | cut -d' ' -f1
}

INPUT_HASH="$(input_fingerprint)"
SKIP_BUILD=0
if [ "$FORCE" -eq 0 ] && [ "$RUN_CHECKS" -eq 0 ] \
    && [ -f "$STAMP" ] && [ -f "$OUT_DIR/${APP}.exe" ]; then
    STAMP_INPUT=""
    STAMP_EXE=""
    { IFS= read -r STAMP_INPUT || true; IFS= read -r STAMP_EXE || true; } < "$STAMP"
    DIST_HASH="$(sha256sum "$OUT_DIR/${APP}.exe" | cut -d' ' -f1)"
    if [ "$STAMP_INPUT" = "$INPUT_HASH" ] && [ -n "$STAMP_EXE" ] && [ "$STAMP_EXE" = "$DIST_HASH" ]; then
        SKIP_BUILD=1
    fi
fi

# ---- 构建 ----
if [ "$SKIP_BUILD" -eq 1 ]; then
    say "源码没变，复用上次的构建：$OUT_DIR/${APP}.exe（强制重编用 --rebuild）"
else
    # 旧实例可能锁着 target 里的 exe，导致链接失败；先关掉再编译。
    stop_running_instances

    if [ "$RUN_CHECKS" -eq 1 ]; then
        say "1/2 编译检查 (cargo check --all-targets)"
        cargo check --all-targets --locked
        say "2/2 单元与 UI 测试 (cargo test --workspace)"
        cargo test --workspace --locked
    fi

    case "$BUILD_MODE" in
        fast) say "构建 release（快速模式：关闭 LTO）" ;;
        ship) say "构建 release（完整 LTO，较慢，产物体积最小）" ;;
        *)    say "构建 debug（最快，带调试信息）" ;;
    esac
    build_started=$(date +%s)
    build_log="$(mktemp)"
    trap 'rm -f "$build_log"' EXIT
    set +e
    # 只转发进度与错误：依赖的 warning 太多，会把真正要看的内容埋掉。
    cargo build ${CARGO_PROFILE_ARGS[@]+"${CARGO_PROFILE_ARGS[@]}"} --locked --bin "$APP" 2>&1 \
        | tee "$build_log" \
        | grep --line-buffered -E '^ *(Compiling|Finished)|^error'
    status=${PIPESTATUS[0]}
    set -e
    if [ "$status" -ne 0 ]; then
        echo >&2
        if grep -q '^error' "$build_log"; then
            sed -n '/^error/,$p' "$build_log" >&2
        else
            tail -n 80 "$build_log" >&2
        fi
        if grep -qiE 'link\.exe.*not found|linker.*not found|msvc.*not found|Visual Studio' "$build_log"; then
            warn "看起来缺少 MSVC 链接器：安装 Visual Studio Build Tools 的「使用 C++ 的桌面开发」组件后重试。"
        fi
        die "构建失败，先修上面的错误。"
    fi
    rm -f "$build_log"
    trap - EXIT
    say "编译用时 $(( $(date +%s) - build_started )) s"

    [ -f "$BIN" ] || die "没有找到构建产物：$BIN"

    # ---- 收集到 dist/Windows ----
    stop_running_instances
    say "复制到 dist/Windows"
    rm -rf "$OUT_DIR"
    mkdir -p "$OUT_DIR"
    cp "$BIN" "$OUT_DIR/${APP}.exe"
    for f in LICENSE README.md SECURITY.md; do
        [ -f "$ROOT/$f" ] && cp "$ROOT/$f" "$OUT_DIR/$f"
    done
    # 记下输入与产物指纹：下次源码没变就直接复用这一份。
    printf '%s\n%s\n' "$INPUT_HASH" "$(sha256sum "$OUT_DIR/${APP}.exe" | cut -d' ' -f1)" > "$STAMP"
    say "程序就绪：$OUT_DIR/${APP}.exe（$(du -h "$OUT_DIR/${APP}.exe" | cut -f1)）"

    # ---- 发布 zip ----
    if [ "$BUILD_ZIP" -eq 1 ]; then
        mkdir -p "$DIST"
        rm -f "$ZIP_FILE"
        WIN_OUT="$(cygpath -w "$OUT_DIR")"
        WIN_ZIP="$(cygpath -w "$ZIP_FILE")"
        if powershell.exe -NoProfile -Command "Compress-Archive -Path '${WIN_OUT}\\*' -DestinationPath '${WIN_ZIP}' -Force" >/dev/null 2>&1; then
            say "压缩包：$ZIP_FILE（$(du -h "$ZIP_FILE" | cut -f1)）"
        else
            warn "zip 打包失败；dist/Windows 里的 exe 仍然可以直接双击运行。"
        fi
    fi
fi

# ---- 启动 ----
if [ "$OPEN_APP" -eq 1 ]; then
    say "启动 dist/Windows/${APP}.exe"
    WIN_EXE="$(cygpath -w "$OUT_DIR/${APP}.exe")"
    if ! powershell.exe -NoProfile -Command "Start-Process -FilePath '${WIN_EXE}'" >/dev/null 2>&1; then
        "$OUT_DIR/${APP}.exe" &
    fi
fi

say "完成"
printf '    双击运行：%s\n' "$OUT_DIR/${APP}.exe"
printf '    以后改了代码：重新运行 ./scripts/编译为视窗版本.sh（源码没变会直接复用）\n'
printf '    本地快速调试：加上 --fast 关闭 LTO，编译更快\n'
