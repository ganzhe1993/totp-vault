#!/usr/bin/env bash
# 在 macOS 上把 TOTP Vault 打成带图标的 .app：
#
#   dist/TOTP Vault.app          双击运行；Finder / Dock / 应用切换器显示应用图标
#
#   ./scripts/编译为苹果电脑版本.command              构建 release 并产出 .app
#   ./scripts/编译为苹果电脑版本.command --install    构建后复制到 ~/Applications
#   ./scripts/编译为苹果电脑版本.command --debug      用 debug profile 构建（更快，体积更大）
#   ./scripts/编译为苹果电脑版本.command --check      打包前跑 cargo check --all-targets + cargo test --workspace
#
# 依赖：macOS、Rust 工具链、Xcode Command Line Tools（codesign）。Rune 从 GitHub 拉取。
# 签名默认 ad-hoc；需要 Developer ID 时设置 MAC_SIGN_IDENTITY。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

APP_NAME="TOTP Vault"
APP_EXE="totp-vault"
BUNDLE_ID="dev.totpvault.app"
ICON="$ROOT/assets/icons/totp-vault.icns"
DIST="$ROOT/dist"
PROFILE="release"
CARGO_FLAG="--release"
RUN_CHECKS=0
INSTALL=0

say()  { printf '\n\033[1;36m==> %s\033[0m\n' "$*"; }
die()  { printf '\n\033[1;31m错误: %s\033[0m\n' "$*" >&2; exit 1; }

usage() {
    cat <<'EOF'
用法: 编译为苹果电脑版本.command [开关]

  （无开关）      构建 release，产出 dist/TOTP Vault.app
  -i, --install   构建后复制到 ~/Applications
  -d, --debug     使用 debug profile
  -c, --check     打包前跑 cargo check --all-targets 与 cargo test --workspace
  -h, --help      显示本帮助

产物：
  dist/TOTP Vault.app    带 Info.plist、.icns 与 ad-hoc 签名，可直接双击运行
  MAC_SIGN_IDENTITY="Developer ID Application: ..." ./scripts/编译为苹果电脑版本.command  使用正式证书签名
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        -i|--install) INSTALL=1 ;;
        -d|--debug)   PROFILE="debug"; CARGO_FLAG="" ;;
        -c|--check)   RUN_CHECKS=1 ;;
        -h|--help)    usage; exit 0 ;;
        *)            die "未知参数：$1（用 --help 查看用法）" ;;
    esac
    shift
done

[ "$(uname -s)" = Darwin ] || die "编译为苹果电脑版本.command 只能在 macOS 上运行。"
command -v cargo >/dev/null 2>&1 || die "未找到 cargo，请先安装 Rust 工具链：https://rustup.rs"
[ -f "$ROOT/Cargo.toml" ] || die "脚本的上一级目录不是 totp-vault 项目根目录。"
# Rune 从 GitHub 拉取（Cargo.toml 固定 rev），无需本地检出；首次构建 cargo 会自行 clone。
[ -f "$ICON" ] || die "缺少应用图标：$ICON"

VERSION="$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n1)"
[ -n "$VERSION" ] || die "无法从 Cargo.toml 读取版本号。"

if [ "$RUN_CHECKS" -eq 1 ]; then
    say "1/2 编译检查 (cargo check --all-targets)"
    cargo check --all-targets
    say "2/2 单元与 UI 测试 (cargo test --workspace)"
    cargo test --workspace
fi

say "构建 $PROFILE"
cargo build --locked --bin "$APP_EXE" $CARGO_FLAG

TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
BIN="$TARGET_DIR/$PROFILE/$APP_EXE"
[ -x "$BIN" ] || die "没有找到构建产物：$BIN"

APP="$DIST/$APP_NAME.app"
# 产物目录不参与 Spotlight 索引：否则每个构建出的 .app 都会被 LaunchServices
# 按同一 bundle id 注册，系统里看起来像安装了多份。
mkdir -p "$DIST"
: > "$DIST/.metadata_never_index"
say "打包 $APP"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
install -m 0755 "$BIN" "$APP/Contents/MacOS/$APP_EXE"
install -m 0644 "$ICON" "$APP/Contents/Resources/$APP_EXE.icns"
printf 'APPL????' > "$APP/Contents/PkgInfo"

cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>$APP_NAME</string>
    <key>CFBundleDisplayName</key>
    <string>$APP_NAME</string>
    <key>CFBundleIdentifier</key>
    <string>$BUNDLE_ID</string>
    <key>CFBundleExecutable</key>
    <string>$APP_EXE</string>
    <key>CFBundleIconFile</key>
    <string>$APP_EXE</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>$VERSION</string>
    <key>CFBundleVersion</key>
    <string>$VERSION</string>
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.utilities</string>
    <key>NSCameraUsageDescription</key>
    <string>Scan TOTP QR codes. Frames are decoded on this Mac and never uploaded.</string>
    <key>NSScreenCaptureUsageDescription</key>
    <string>Capture the screen once to find a TOTP QR code. The image stays on this Mac and is never uploaded.</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSHumanReadableCopyright</key>
    <string>MIT License</string>
</dict>
</plist>
EOF

# TCC keys a Screen Recording grant to the app's code-signing requirement. An
# ad-hoc signature has only the CDHash, so every rebuild looks like a different app:
# System Settings can show the old copy as enabled while macOS keeps prompting the
# new one. Prefer a stable Apple identity when one is installed; ad-hoc remains the
# fallback for a machine with no signing certificate.
SIGN_IDENTITY="${MAC_SIGN_IDENTITY:-}"
if [ -z "$SIGN_IDENTITY" ]; then
    SIGN_IDENTITY="$(security find-identity -v -p codesigning 2>/dev/null \
        | sed -n 's/.*"\(Developer ID Application:.*\)"/\1/p' | head -n1)"
fi
if [ -z "$SIGN_IDENTITY" ]; then
    SIGN_IDENTITY="$(security find-identity -v -p codesigning 2>/dev/null \
        | sed -n 's/.*"\(Apple Development:.*\)"/\1/p' | head -n1)"
fi
if [ -z "$SIGN_IDENTITY" ]; then
    SIGN_IDENTITY="-"
    printf '\n\033[1;33m警告: 没有找到稳定的代码签名证书，使用 ad-hoc 签名。\033[0m\n'
    printf '      macOS 会把每次重建当成新应用，屏幕录制权限可能反复询问。\n'
    printf '      安装 Apple Development 或 Developer ID 证书后重新打包即可。\n'
fi
say "签名（${SIGN_IDENTITY}）"
codesign --force --sign "$SIGN_IDENTITY" "$APP" >/dev/null
codesign --verify --strict "$APP"

if [ "$INSTALL" -eq 1 ]; then
    DEST="$HOME/Applications/$APP_NAME.app"
    say "安装到 ~/Applications"
    mkdir -p "$HOME/Applications"
    rm -rf "$DEST"
    cp -R "$APP" "$DEST"
    printf '    启动：open "%s"\n' "$DEST"
    printf '    卸载：rm -rf "%s"\n' "$DEST"
    exit 0
fi

say "产物"
printf '    %s\n' "$APP"
printf '    启动：open "%s"\n' "$APP"
