#!/usr/bin/env bash
# 改完就自动重启：盯着源码，构建通过后先关闭所有旧窗口、再用新二进制重新打开。
# 应用本身只允许一个实例，所以漏掉旧窗口时新进程会直接退出、停在旧版本上。
#
#   ./scripts/乌班图-自动重启.sh                  构建 + 开窗；之后每次保存 .rs 都重建并重开窗口
#   ./scripts/乌班图-自动重启.sh --check          每次保存跑门禁（check + test），不开窗
#   ./scripts/乌班图-自动重启.sh --release        用 release 构建
#   ./scripts/乌班图-自动重启.sh --scene codes    其余参数原样交给应用（--snap / --tree / --settle …）
#
# 构建失败时不动正在跑的窗口：修好再保存，会自动重试。
# 退出方式：Ctrl-C 结束监听并关闭它打开的窗口。
#
# 需要 cargo-watch（cargo install cargo-watch）。真正的构建与开窗仍走 scripts/乌班图-启动.sh，
# 本脚本只负责“什么时候跑”，两个脚本的记忆点只需要维护一份。
#
# 注意：应用按设计每次冷启动都要过门禁（PIN / 生物识别），重开窗口后需要重新解锁。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

START="$ROOT/scripts/乌班图-启动.sh"
APP=totp-vault
target_dir="${CARGO_TARGET_DIR:-$ROOT/target}"
LOG="$target_dir/auto-restart.log"
# 记住“自己开的那个窗口”：Ctrl-C 只关它，不误伤手动启动的实例；重启则扫描所有实例。
PIDFILE="${XDG_RUNTIME_DIR:-${TMPDIR:-/tmp}}/totp-vault-auto-restart-$(id -u).pid"

mode=app
profile=debug
args=()
once=""

say() { printf '\n\033[1;36m==> %s\033[0m\n' "$*"; }
warn() { printf '\n\033[1;33m==> %s\033[0m\n' "$*" >&2; }
die() { printf '\n\033[1;31m错误: %s\033[0m\n' "$*" >&2; exit 1; }

usage() {
    cat <<'EOF'
用法: 乌班图-自动重启.sh [开关] [传给应用的参数]

  （无开关）       构建 + 开窗，之后每次保存源码都重建并重开窗口
  -c, --check     每次保存改为跑门禁：cargo check --all-targets + cargo test --workspace
  -r, --release   用 release 构建（更慢，跑起来更流畅）
  -h, --help      显示本帮助

其余参数原样交给应用，例如：
  ./scripts/乌班图-自动重启.sh --scene codes --snap codes.png --settle --scale 2

Ctrl-C 结束监听，并关闭本脚本打开的窗口。
EOF
}

# ---- 参数 ----
while [ $# -gt 0 ]; do
    case "$1" in
        -h|--help) usage; exit 0 ;;
        -c|--check) mode=check; shift ;;
        -r|--release) profile=release; shift ;;
        --run-once=*) once="${1#--run-once=}"; shift ;;   # 内部：cargo-watch 每次触发都调用自己
        *) args+=("$1"); shift ;;
    esac
done

build_flag=()
[ "$profile" = release ] && build_flag+=(--release)

# ---- 窗口进程管理 ----
# 构建成功才动旧窗口，所以新进程必须脱离 cargo-watch 的进程组：
# watchexec 每次触发都会先杀掉上一次命令的整组进程，留在组里就等于“先关窗再编译”。
#
# 单实例由应用自己保证（rune::single_instance）：第二次启动只会把已有窗口带到前台。
# 因此重启必须先把旧的都关掉，否则新进程会直接退出，窗口还停在旧版本上。

# 进程还活着吗？被 SIGKILL 但尚未被回收的僵尸进程 /proc/<pid>/exe 不可读，算已退出。
app_live() {
    [ -e "/proc/$1/exe" ]
}

# 当前用户下所有本应用窗口，包括手动启动的和别的 profile。重建会覆盖二进制，
# 旧进程的 /proc/<pid>/exe 会带 " (deleted)" 后缀，比较前先去掉。
running_apps() {
    local d p exe
    for d in /proc/[0-9]*; do
        p="${d#/proc/}"
        exe="$(readlink "$d/exe" 2>/dev/null || true)"
        [ -n "$exe" ] || continue
        exe="${exe% (deleted)}"
        [ "${exe##*/}" = "$APP" ] && printf '%s\n' "$p"
    done
    return 0
}

# 本脚本自己启动的那个窗口（pid 文件里的，且可执行文件仍是本应用）。
app_pid() {
    local p exe
    p="$(cat "$PIDFILE" 2>/dev/null || true)"
    [ -n "$p" ] || return 1
    exe="$(readlink "/proc/$p/exe" 2>/dev/null || true)"
    [ -n "$exe" ] || return 1
    exe="${exe% (deleted)}"
    [ "${exe##*/}" = "$APP" ] || return 1
    printf '%s' "$p"
}

# Ctrl-C / 退出：只关本脚本启动的窗口，不误伤手动打开的实例。
stop_started_app() {
    local p i
    p="$(app_pid)" || { rm -f "$PIDFILE"; return 0; }
    say "关闭窗口（pid $p）"
    kill -TERM "$p" 2>/dev/null || true
    for i in $(seq 1 60); do
        app_live "$p" || break
        sleep 0.05
    done
    app_live "$p" && kill -KILL "$p" 2>/dev/null || true
    rm -f "$PIDFILE"
}

# 重启前：关掉所有旧实例（脚本启动的、手动的、别的 profile 的），给新进程腾出单实例。
stop_app() {
    local -a pids=()
    local p i alive
    mapfile -t pids < <(running_apps | sort -un)
    rm -f "$PIDFILE"
    [ ${#pids[@]} -eq 0 ] && return 0
    say "关闭旧窗口（pid ${pids[*]}）"
    kill -TERM "${pids[@]}" 2>/dev/null || true
    for i in $(seq 1 80); do
        alive=0
        for p in "${pids[@]}"; do
            if app_live "$p"; then alive=1; break; fi
        done
        [ "$alive" -eq 0 ] && return 0
        sleep 0.05
    done
    warn "旧窗口没有响应，强制结束"
    for p in "${pids[@]}"; do
        app_live "$p" && kill -KILL "$p" 2>/dev/null || true
    done
    for i in $(seq 1 40); do
        alive=0
        for p in "${pids[@]}"; do
            if app_live "$p"; then alive=1; break; fi
        done
        [ "$alive" -eq 0 ] && return 0
        sleep 0.05
    done
    warn "仍有进程未退出：${pids[*]}"
}

start_app() {
    rm -f "$PIDFILE"
    # 新会话 + 自己写 pid：exec 一路替换下去，pid 文件里就是窗口进程本身。
    setsid bash -c 'printf "%s" "$$" > "$1"; shift; exec "$@"' _ "$PIDFILE" \
        "$START" --quick ${build_flag[@]+"${build_flag[@]}"} ${args[@]+"${args[@]}"} \
        </dev/null >>"$LOG" 2>&1 &
}

# ---- 单次触发 ----
once_app() {
    if ! "$START" --build-only ${build_flag[@]+"${build_flag[@]}"}; then
        warn "构建失败：保留上一版的窗口，改好再保存会自动重试。"
        return 0   # 让监听继续活着
    fi
    stop_app
    start_app
    say "窗口已重启（应用输出：$LOG）"
}

once_check() {
    if "$START" --check; then
        say "门禁全绿"
    else
        warn "门禁有失败项，见上面的输出。"
    fi
}

if [ -n "$once" ]; then
    case "$once" in
        app) once_app ;;
        check) once_check ;;
        *) die "--run-once 只接受 app / check" ;;
    esac
    exit 0
fi

# ---- 监听 ----
command -v cargo >/dev/null 2>&1 || die "未找到 cargo，请先安装 Rust 工具链。"
command -v cargo-watch >/dev/null 2>&1 || die "未找到 cargo-watch，先跑：cargo install cargo-watch"
command -v setsid >/dev/null 2>&1 || die "未找到 setsid（util-linux），无法让窗口脱离监听的进程组。"
[ -x "$START" ] || die "缺少可执行的 scripts/乌班图-启动.sh。"
mkdir -p "$target_dir"

# cargo watch 是常驻前台命令：直接等它，信号处理会被一直推迟到它自己退出，
# 于是 Ctrl-C 之后监听还活着。放后台 + wait，wait 可被信号打断，trap 才会立刻跑。
watch_pid=""
shutdown() {
    if [ -n "$watch_pid" ]; then
        kill -TERM "$watch_pid" 2>/dev/null || true
    fi
    stop_started_app
}
trap 'shutdown; exit 130' INT TERM
trap 'shutdown' EXIT

if [ "$mode" = check ]; then
    say "监听源码，保存即跑门禁（Ctrl-C 结束）"
    forward=()
else
    say "监听源码，保存即重建并重开窗口（Ctrl-C 结束并关闭窗口）"
    warn "每次重启后都要重新过门禁（PIN / 生物识别），这是应用的设计。"
    forward=(${build_flag[@]+"${build_flag[@]}"} ${args[@]+"${args[@]}"})
fi

cargo watch -q \
    -w src -w crates -w assets \
    -w Cargo.toml -w Cargo.lock -w build.rs -w rune.toml \
    -- "$ROOT/scripts/乌班图-自动重启.sh" --run-once="$mode" ${forward[@]+"${forward[@]}"} &
watch_pid=$!
wait "$watch_pid" || true
