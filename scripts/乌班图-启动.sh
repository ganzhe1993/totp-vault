#!/usr/bin/env bash
# 一键启动 TOTP Vault：默认增量构建后直接开窗，不再把测试挂在启动路径上。
#
#   ./scripts/乌班图-启动.sh                    构建（增量）后打开窗口，缓存热时约 0.2 秒
#   ./scripts/乌班图-启动.sh --check            只跑门禁：check --all-targets + test --workspace，不开窗
#   ./scripts/乌班图-启动.sh --quick            不构建，直接跑现有二进制
#   ./scripts/乌班图-启动.sh --build-only       只构建，不开窗（给自动重启脚本用）
#   ./scripts/乌班图-启动.sh --release          优化构建（构建更慢，跑起来更流畅）
#   ./scripts/乌班图-启动.sh --scene codes --snap codes.png --settle --scale 2
#   ./scripts/乌班图-启动.sh --list-scenes
#
# 除上面四个开关外，其余参数原样交给应用（--scene / --snap / --tree / --script /
# --frames / --scale / --settle …）。热补丁式开发仍用 `rune dev`，本脚本只负责构建与启动。
#
# 为什么门禁不默认跑：vault 那 18 个测试要按生产参数跑真实强度的 Argon2id
# （64 MiB × 3 轮 × 4 lane，每个约 0.9 秒），再加 app 的 UI 测试，整套约 35 秒。
# 交付前跑一次 `--check` 就够，不必每次开窗都付这个账。
set -euo pipefail

# 无论从哪个目录调用，都回到项目根目录再执行。
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

APP=totp-vault
profile=debug
mode=run
args=()

say() { printf '\n\033[1;36m==> %s\033[0m\n' "$*"; }
die() { printf '\n\033[1;31m错误: %s\033[0m\n' "$*" >&2; exit 1; }

usage() {
    cat <<'EOF'
用法: 乌班图-启动.sh [开关] [传给应用的参数]

  （无开关）      增量构建后打开窗口
  -c, --check     只跑门禁：cargo check --all-targets + cargo test --workspace
  -q, --quick     跳过构建，直接跑现有二进制
  -b, --build-only 只构建，不开窗
  -r, --release   构建 release 版
  -h, --help      显示本帮助

其余参数原样交给应用，例如：
  ./scripts/乌班图-启动.sh --scene codes --snap codes.png --settle --scale 2
  ./scripts/乌班图-启动.sh --list-scenes
  ./scripts/乌班图-启动.sh --tree tree.json --scene codes --settle
EOF
}

# ---- 参数 ----
while [ $# -gt 0 ]; do
    case "$1" in
        -h|--help) usage; exit 0 ;;
        -c|--check) mode=check; shift ;;
        -q|--quick) mode=quick; shift ;;
        -b|--build-only) mode=build; shift ;;
        -r|--release) profile=release; shift ;;
        *) args+=("$1"); shift ;;
    esac
done

# ---- 前置检查 ----
command -v cargo >/dev/null 2>&1 || die "未找到 cargo，请先安装 Rust 工具链。"
[ -f "$ROOT/Cargo.toml" ] || die "脚本的上一级目录不是 totp-vault 项目根目录。"
# Rune 从 GitHub 拉取（Cargo.toml 固定 rev），无需本地检出；首次构建 cargo 会自行 clone。

target_dir="${CARGO_TARGET_DIR:-$ROOT/target}"
bin="$target_dir/$profile/$APP"

# ---- 门禁：只在 --check 时跑 ----
if [ "$mode" = check ]; then
    started=$SECONDS
    say "1/2 编译检查 (cargo check --all-targets)"
    cargo check --all-targets

    say "2/2 单元与 UI 测试 (cargo test --workspace)"
    cargo test --workspace

    say "门禁全绿，用时 $((SECONDS - started))s"
    exit 0
fi

# ---- 构建 ----
if [ "$mode" = quick ]; then
    [ -x "$bin" ] || die "没有可执行的 $bin；先跑一次不带 --quick 的启动。"
else
    build_flags=()
    if [ "$profile" = release ]; then
        build_flags+=(--release)
    fi

    say "构建（$profile）"
    # 只转发编译进度和错误：vendored 依赖的 warning 有上百行，会把真正要看的两行埋掉。
    # 失败时把整段日志原样打出来，错误一条不漏。
    log="$(mktemp)"
    trap 'rm -f "$log"' EXIT
    set +e
    cargo build ${build_flags[@]+"${build_flags[@]}"} 2>&1 \
        | tee "$log" \
        | grep --line-buffered -E '^ *(Compiling|Finished)|^error'
    status=${PIPESTATUS[0]}
    set -e
    if [ "$status" -ne 0 ]; then
        if grep -q '^error' "$log"; then
            sed -n '/^error/,$p' "$log" >&2
        else
            cat "$log" >&2
        fi
        die "构建失败，先修上面的错误。"
    fi
    rm -f "$log"
    trap - EXIT
fi

[ -x "$bin" ] || die "没有找到二进制：$bin"

# ---- 只构建：给 scripts/乌班图-自动重启.sh 当“先编好再关旧窗口”的一步 ----
if [ "$mode" = build ]; then
    exit 0
fi

# ---- 开窗前确认有图形环境 ----
headless=0
for a in ${args[@]+"${args[@]}"}; do
    case "$a" in
        --snap|--snap=*|--tree|--tree=*|--script|--script=*|--list-scenes|--html|--video)
            headless=1
            ;;
    esac
done
if [ "$headless" -eq 0 ] && [ -z "${DISPLAY:-}" ] && [ -z "${WAYLAND_DISPLAY:-}" ]; then
    die "没有 DISPLAY / WAYLAND_DISPLAY，窗口开不起来。
       只要图就别开窗：./scripts/乌班图-启动.sh --scene codes --snap codes.png --settle"
fi

if [ "$headless" -eq 0 ]; then
    say "启动应用（关闭窗口即可退出）"
fi

exec "$bin" ${args[@]+"${args[@]}"}
