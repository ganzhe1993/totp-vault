#!/usr/bin/env bash
# 构建 macOS 版并安装到 ~/Applications，只保留这一份。
#
#   ./scripts/安装到苹果电脑.command               release 构建 + 安装
#   ./scripts/安装到苹果电脑.command --open        安装后打开
#   ./scripts/安装到苹果电脑.command --debug       debug 构建（更快，体积更大）
#   ./scripts/安装到苹果电脑.command --check       安装前跑 cargo check --all-targets + cargo test --workspace
#
# 和 scripts/编译为苹果电脑版本.command --install 的区别：这里先把产物复制到暂存位置，
# 校验后替换 ~/Applications 里的旧版本，再删除 dist 里的副本，所以构建目录不会
# 留下第二份被 Spotlight/LaunchServices 登记成“已安装”的 .app。重复运行只会替换
# ~/Applications 里的那一份。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

APP_NAME="TOTP Vault"
BUNDLE_ID="dev.totpvault.app"
BUILD="$ROOT/scripts/编译为苹果电脑版本.command"
DEST="$HOME/Applications/$APP_NAME.app"
DIST_APP="$ROOT/dist/$APP_NAME.app"
STAGE="$HOME/Applications/.$APP_NAME.app.installing"
LSREG=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
OPEN_AFTER=0
BUILD_ARGS=()

say() { printf '\n\033[1;36m==> %s\033[0m\n' "$*"; }
die() { printf '\n\033[1;31m错误: %s\033[0m\n' "$*" >&2; exit 1; }

usage() {
    cat <<'EOF'
用法: 安装到苹果电脑.command [开关]

  （无开关）      release 构建，替换安装到 ~/Applications，不自动打开
  -o, --open      安装后打开应用
  -d, --debug     使用 debug profile 构建（更快，体积更大）
  -c, --check     构建前跑 cargo check --all-targets 与 cargo test --workspace
  -h, --help      显示本帮助

安装位置固定为 ~/Applications/TOTP Vault.app。每次运行都会替换同一份，
不会在 dist/ 或别处留下第二个 .app。
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        -o|--open)  OPEN_AFTER=1 ;;
        -d|--debug) BUILD_ARGS+=(--debug) ;;
        -c|--check) BUILD_ARGS+=(--check) ;;
        -h|--help)  usage; exit 0 ;;
        *) die "未知参数：$1（用 --help 查看用法）" ;;
    esac
    shift
done

[ "$(uname -s)" = Darwin ] || die "安装到苹果电脑.command 只能在 macOS 上运行。"
command -v cargo >/dev/null 2>&1 || die "未找到 cargo，请先安装 Rust 工具链：https://rustup.rs"
[ -x "$BUILD" ] || die "缺少可执行的 scripts/编译为苹果电脑版本.command。"
[ -f "$ROOT/Cargo.toml" ] || die "脚本的上一级目录不是 totp-vault 项目根目录。"

# 无论构建/安装成功还是中途失败，都不把 .app 留在 dist/ 里：
# LaunchServices 会按 bundle id 把它登记成另一份“已安装”应用。
cleanup_macos_build() {
    rm -rf "$DIST_APP" "$STAGE"
    mkdir -p "$ROOT/dist"
    : > "$ROOT/dist/.metadata_never_index"
}
trap cleanup_macos_build EXIT

say "构建 macOS 应用"
"$BUILD" ${BUILD_ARGS[@]+"${BUILD_ARGS[@]}"}
[ -d "$DIST_APP" ] || die "没有找到构建产物：$DIST_APP"

# 构建产物一旦被 LaunchServices 看到，就会按 bundle id 多登记一份；
# 安装前先注销，再把 .app 移走。
if [ -x "$LSREG" ]; then
    "$LSREG" -u "$DIST_APP" >/dev/null 2>&1 || true
fi

say "安装到 $DEST"
mkdir -p "$HOME/Applications"
rm -rf "$STAGE"
ditto "$DIST_APP" "$STAGE"

INSTALLED_ID="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$STAGE/Contents/Info.plist" 2>/dev/null || true)"
[ "$INSTALLED_ID" = "$BUNDLE_ID" ] || die "安装包 bundle id 不是 ${BUNDLE_ID}。"
codesign --verify --strict "$STAGE" >/dev/null 2>&1 || die "安装包签名校验失败。"

# 先校验暂存副本，再替换旧版本。
rm -rf "$DEST"
mv "$STAGE" "$DEST"

cleanup_macos_build

say "安装完成"
printf '    应用：%s\n' "$DEST"
if pgrep -f "$DEST/Contents/MacOS/totp-vault" >/dev/null 2>&1; then
    printf '    提示：应用正在运行；退出后重新打开即可使用新版本（不会影响已保存的数据）。\n'
fi

# 只提示，不擅自删除用户自己放在别处的副本。
OTHERS="$(mdfind "kMDItemCFBundleIdentifier == '$BUNDLE_ID'" 2>/dev/null | while IFS= read -r p; do
    [ -d "$p/Contents/MacOS" ] || continue
    [ "$p" = "$DEST" ] && continue
    printf '%s\n' "$p"
done || true)"
if [ -n "$OTHERS" ]; then
    printf '\n\033[1;33m提示: 还发现其它 macOS 副本（未自动删除）：\033[0m\n'
    printf '    %s\n' "$OTHERS"
fi

if [ "$OPEN_AFTER" -eq 1 ]; then
    say "打开"
    open "$DEST"
fi
