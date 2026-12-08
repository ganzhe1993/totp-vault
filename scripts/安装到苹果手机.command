#!/usr/bin/env bash
# 构建、签名并安装到已配对的 iPhone（真机），同一 bundle id 原地替换。
#
#   ./scripts/安装到苹果手机.command                  release 构建 + 安装 + 启动
#   ./scripts/安装到苹果手机.command --debug          debug 构建（更快，体积更大）
#   ./scripts/安装到苹果手机.command --device <UDID>  指定设备（也可用 DEVICE 环境变量）
#   ./scripts/安装到苹果手机.command --check          安装前跑 cargo check --all-targets + cargo test --workspace
#
# 不会先卸载：iOS 按 bundle id 覆盖安装，应用数据（密码库）保留，设备上始终只有一份。
# 安装完成后会删除 dist/ios 里的 .app，只把 provisioning profile 缓存在 target/ios-install/，
# 避免构建产物又被 Spotlight/LaunchServices 当成另一份“已安装”应用。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

APP_NAME="TOTP Vault"
BUNDLE_ID="dev.totpvault.app"
BUILD="$ROOT/scripts/编译为苹果手机版本.command"
DIST_APP="$ROOT/dist/ios/$APP_NAME.app"
PROFILE_CACHE="$ROOT/target/ios-install/embedded.mobileprovision"
LSREG=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
DEVICE="${DEVICE:-}"
BUILD_ARGS=()
RUN_CHECKS=0

say() { printf '\n\033[1;36m==> %s\033[0m\n' "$*"; }
warn() { printf '\n\033[1;33m警告: %s\033[0m\n' "$*" >&2; }
die() { printf '\n\033[1;31m错误: %s\033[0m\n' "$*" >&2; exit 1; }

usage() {
    cat <<'EOF'
用法: 安装到苹果手机.command [开关]

  （无开关）            release 构建，安装到第一台已配对的 iPhone 并启动
  -D, --device <UDID>   指定设备（UDID、ECID、序列号或设备名）
  -d, --debug           使用 debug profile 构建（更快，体积更大）
  -c, --check           安装前跑 cargo check --all-targets 与 cargo test --workspace
  -h, --help            显示本帮助

也可以用环境变量指定设备：
  DEVICE=<UDID> ./scripts/安装到苹果手机.command

只安装真机；模拟器请继续用 scripts/编译为苹果手机版本.command --simulator。
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        -D|--device)
            shift
            [ $# -gt 0 ] || die "--device 需要一个设备标识。"
            DEVICE="$1"
            ;;
        --device=*) DEVICE="${1#*=}" ;;
        -d|--debug) BUILD_ARGS+=(--debug) ;;
        -c|--check) RUN_CHECKS=1 ;;
        -h|--help)  usage; exit 0 ;;
        *) die "未知参数：$1（用 --help 查看用法）" ;;
    esac
    shift
done

[ "$(uname -s)" = Darwin ] || die "安装到苹果手机.command 只能在 macOS 上运行。"
command -v xcrun >/dev/null 2>&1 || die "未找到 xcrun，请先安装 Xcode。"
[ -x "$BUILD" ] || die "缺少可执行的 scripts/编译为苹果手机版本.command。"
[ -f "$ROOT/Cargo.toml" ] || die "脚本的上一级目录不是 totp-vault 项目根目录。"

# 无论安装成功还是中途失败，都不把 .app 留在 dist/ios 里。
# 成功后设备上只有一份；失败时也不会留下一个被 Spotlight 登记的构建产物。
cleanup_ios_build() {
    if [ -f "$DIST_APP/embedded.mobileprovision" ]; then
        mkdir -p "$(dirname "$PROFILE_CACHE")"
        cp "$DIST_APP/embedded.mobileprovision" "$PROFILE_CACHE" 2>/dev/null || true
    fi
    if [ -x "$LSREG" ] && [ -d "$DIST_APP" ]; then
        "$LSREG" -u "$DIST_APP" >/dev/null 2>&1 || true
    fi
    rm -rf "$DIST_APP"
    rm -rf "$ROOT/dist/ios/Payload"
    mkdir -p "$ROOT/dist"
    : > "$ROOT/dist/.metadata_never_index"
}

if [ -z "$DEVICE" ]; then
    DEVICE="$(xcrun devicectl list devices \
        --columns identifier --columns reality --hide-default-columns 2>/dev/null \
        | awk '$NF == "physical" { print $1; exit }')"
fi
[ -n "$DEVICE" ] || die "没有找到已配对的 iPhone。用 --device <UDID> 指定，或先在 Xcode 里配对并信任这台设备。"

if ! xcrun devicectl list devices --columns identifier --hide-default-columns --hide-headers 2>/dev/null \
        | grep -q "$DEVICE"; then
    die "devicectl 不认识设备：$DEVICE"
fi

say "目标 iPhone：$DEVICE"

INSTALLED_VERSION="$(xcrun devicectl device info apps --device "$DEVICE" \
    --columns bundleIdentifier --columns version --hide-default-columns --hide-headers 2>/dev/null \
    | awk -v id="$BUNDLE_ID" '$1 == id { print $2; exit }')"
if [ -n "$INSTALLED_VERSION" ]; then
    say "设备上已有 $BUNDLE_ID ${INSTALLED_VERSION}，将原地替换（不卸载，数据保留，不会出现第二份）"
else
    say "设备上还没有 ${BUNDLE_ID}，将首次安装"
fi

if [ "$RUN_CHECKS" -eq 1 ]; then
    say "编译检查 (cargo check --all-targets)"
    cargo check --all-targets
    say "单元与 UI 测试 (cargo test --workspace)"
    cargo test --workspace
fi

# 本脚本安装完会删掉 dist/ios 里的 .app；如果标准位置已经没有可用 profile，
# 用上一次缓存下来的那一份，避免下一次真机构建找不到签名材料。
PROFILE_FOUND=0
if ls "$HOME"/Library/MobileDevice/Provisioning\ Profiles/*.mobileprovision >/dev/null 2>&1; then
    PROFILE_FOUND=1
fi
if ls "$HOME"/Library/Developer/Xcode/DerivedData/*/Build/Products/Release-iphoneos/*.app/embedded.mobileprovision >/dev/null 2>&1; then
    PROFILE_FOUND=1
fi
if [ -z "${IOS_PROFILE:-}" ] && [ "$PROFILE_FOUND" -eq 0 ] && [ -f "$PROFILE_CACHE" ]; then
    export IOS_PROFILE="$PROFILE_CACHE"
fi

say "构建、签名并安装"
trap cleanup_ios_build EXIT
UDID="$DEVICE" "$BUILD" --no-launch ${BUILD_ARGS[@]+"${BUILD_ARGS[@]}"}

# 设备安装已经成功，保存 profile 后清掉本地产物，避免第二个 .app 被 Spotlight 登记。
cleanup_ios_build

# 核对设备上确实只有一份。设备刚装完就可能断开时，不要把核对失败当成安装失败。
if APPS_OUTPUT="$(xcrun devicectl device info apps --device "$DEVICE" \
        --columns bundleIdentifier --hide-default-columns --hide-headers 2>/dev/null)"; then
    COUNT="$(printf '%s\n' "$APPS_OUTPUT" | awk -v id="$BUNDLE_ID" '$1 == id { n++ } END { print n + 0 }')"
    [ "$COUNT" -eq 1 ] || die "设备上找到 $COUNT 份 ${BUNDLE_ID}，预期 1 份。"
else
    warn "无法在安装后核对设备应用列表（设备可能已断开）；安装命令本身已成功。"
fi

if xcrun devicectl device process launch --terminate-existing --device "$DEVICE" "$BUNDLE_ID" >/dev/null 2>&1; then
    LAUNCH_STATUS="应用已启动。"
else
    LAUNCH_STATUS="应用已安装；设备锁定或未就绪，解锁后手动打开即可。"
fi

say "安装完成"
printf '    设备：%s\n' "$DEVICE"
printf '    应用：%s\n' "$BUNDLE_ID"
printf '    提示：%s\n' "$LAUNCH_STATUS"
