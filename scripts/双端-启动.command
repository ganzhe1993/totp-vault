#!/usr/bin/env bash
# 同一个 src/，两个窗口一起看：macOS 原生窗口 + iOS 模拟器。
#
#   ./scripts/双端-启动.command                    增量构建后同时打开 macOS 窗口和 iOS 模拟器
#   ./scripts/双端-启动.command --release          release 构建（更慢，动画/性能更接近真机）
#   ./scripts/双端-启动.command --build-only       只构建两端产物，不开窗
#   ./scripts/双端-启动.command --watch            窗口开着，保存源码就重建并重开两个窗口
#   SIM_DEVICE="iPhone 17 Pro" ./scripts/双端-启动.command   指定模拟器机型
#
# macOS 端跑 target/<profile>/totp-vault；iOS 端调 scripts/编译为苹果手机版本.command --simulator，产物在
# dist/ios-sim/"TOTP Vault".app 并装进模拟器。两端共用同一份视图代码，改完再跑一遍
# 本脚本就能对照效果（--watch 会在保存时自动重来）。
#
# 模拟器默认用已启动的那台；一台都没启动时取第一个可用的 iPhone 并启动它。
#
# 注意：应用每次冷启动都要过门禁（PIN / 生物识别），重开窗口后需要重新解锁；
# --watch 每次保存也会重开两个窗口，调界面时请用测试场景或临时 PIN。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

APP=totp-vault
IOS_BUILD="$ROOT/scripts/编译为苹果手机版本.command"
profile=debug
mode=run
watch=0

say()  { printf '\n\033[1;36m==> %s\033[0m\n' "$*"; }
warn() { printf '\n\033[1;33m==> %s\033[0m\n' "$*" >&2; }
die()  { printf '\n\033[1;31m错误: %s\033[0m\n' "$*" >&2; exit 1; }

usage() {
    cat <<'EOF'
用法: 双端-启动.command [开关]

  （无开关）      增量构建后同时打开 macOS 窗口和 iOS 模拟器
  -r, --release   release 构建（更慢，跑起来更流畅）
  -b, --build-only 只构建两端的产物，不开窗
  -w, --watch     窗口开着，之后每次保存源码都重建并重开两个窗口
  -h, --help      显示本帮助

模拟器机型用环境变量指定：
  SIM_DEVICE="iPhone 17 Pro" ./scripts/双端-启动.command
  SIM_DEVICE=<模拟器 UDID>   ./scripts/双端-启动.command
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        -h|--help) usage; exit 0 ;;
        -r|--release) profile=release; shift ;;
        -b|--build-only) mode=build; shift ;;
        -w|--watch) watch=1; shift ;;
        *) die "未知参数：$1（用 --help 查看用法）" ;;
    esac
done

[ "$(uname -s)" = Darwin ] || die "scripts/双端-启动.command 需要 macOS（iOS 模拟器依赖 Xcode）。"
command -v cargo >/dev/null 2>&1 || die "未找到 cargo，请先安装 Rust 工具链。"
[ -f "$ROOT/Cargo.toml" ] || die "脚本的上一级目录不是 totp-vault 项目根目录。"
[ -x "$IOS_BUILD" ] || die "缺少可执行的 scripts/编译为苹果手机版本.command。"

target_dir="${CARGO_TARGET_DIR:-$ROOT/target}"
bin="$target_dir/$profile/$APP"
preview_dir="$target_dir/preview"
mkdir -p "$preview_dir"

cargo_flags=()
ios_flags=()
if [ "$profile" = release ]; then
    cargo_flags+=(--release)
else
    ios_flags+=(--debug)
fi

# ---- macOS 窗口 ----
# 应用只允许一个实例（rune::single_instance）。同一份二进制再启动一次会直接退出，
# 所以重开窗口前先结束上一次的进程：任何宿主上的 totp-vault 都算，模拟器里那份除外
# （它也叫 totp-vault，但可执行文件在 CoreSimulator 目录里）。
macos_pids() {
    local p cmd
    for p in $(pgrep -x "$APP" 2>/dev/null || true); do
        cmd="$(ps -o command= -p "$p" 2>/dev/null || true)"
        case "$cmd" in
            *CoreSimulator*) continue ;;
            "$APP"|*"/$APP") printf '%s\n' "$p" ;;
        esac
    done
    return 0
}

stop_macos() {
    local pids p i alive
    pids="$(macos_pids)"
    [ -n "$pids" ] || return 0
    say "关闭上一次的 macOS 窗口（pid $(printf '%s ' $pids)）"
    kill -TERM $pids 2>/dev/null || true
    for i in $(seq 1 40); do
        alive=0
        for p in $pids; do
            kill -0 "$p" 2>/dev/null && alive=1
        done
        [ "$alive" -eq 0 ] && return 0
        sleep 0.05
    done
    kill -KILL $pids 2>/dev/null || true
}

build_macos() {
    say "构建 macOS（${profile}）"
    cargo build ${cargo_flags[@]+"${cargo_flags[@]}"} --bin "$APP"
}

start_macos() {
    [ -x "$bin" ] || die "没有找到 macOS 二进制：$bin"
    stop_macos
    say "打开 macOS 窗口（日志：$preview_dir/macos.log）"
    nohup "$bin" >"$preview_dir/macos.log" 2>&1 &
    local pid=$!
    sleep 0.3
    if ! kill -0 "$pid" 2>/dev/null; then
        warn "macOS 窗口启动后退出了，看日志：$preview_dir/macos.log"
    fi
}

# ---- iOS 模拟器窗口 ----
# scripts/编译为苹果手机版本.command 一次完成编译、打包、安装和启动，失败会自己带着错误退出。
build_ios() {
    say "构建 iOS 模拟器包（${profile}）"
    "$IOS_BUILD" --simulator --build-only ${ios_flags[@]+"${ios_flags[@]}"}
}

start_ios() {
    say "构建并打开 iOS 模拟器窗口"
    "$IOS_BUILD" --simulator ${ios_flags[@]+"${ios_flags[@]}"}
}

# ---- --watch：保存即重建 ----
watch_loop() {
    local stamp="$preview_dir/.watch-stamp"
    touch "$stamp"
    say "监听 src/、crates/、assets/ 和构建文件，保存即重建（Ctrl-C 结束）"
    warn "每次重启后都要重新过门禁（PIN / 生物识别），这是应用的设计。"
    trap 'stop_macos; xcrun simctl terminate booted dev.totpvault.app >/dev/null 2>&1 || true; exit 130' INT TERM
    while :; do
        sleep 1
        if ! find "$ROOT/src" "$ROOT/crates" "$ROOT/assets" \
                "$ROOT/Cargo.toml" "$ROOT/Cargo.lock" "$ROOT/build.rs" "$ROOT/rune.toml" \
                -newer "$stamp" -type f -print -quit 2>/dev/null | grep -q .; then
            continue
        fi
        touch "$stamp"
        say "检测到修改，重新构建两端"
        if ! build_macos; then
            warn "macOS 构建失败：保留旧窗口，修好再保存会自动重试。"
            continue
        fi
        start_macos
        if ! start_ios; then
            warn "iOS 构建失败：macOS 窗口已是新版本，修好再保存会再试。"
        fi
    done
}

# ---- 主流程 ----
build_macos

if [ "$mode" = build ]; then
    build_ios
    say "两端产物已就绪：$bin 与 dist/ios-sim/\"TOTP Vault\".app"
    exit 0
fi

start_macos
start_ios

if [ "$watch" -eq 1 ]; then
    watch_loop
else
    say "两个窗口已打开；改完代码再跑一次本脚本即可对照（或加 --watch 自动重建）"
fi
