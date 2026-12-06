#!/usr/bin/env bash
# 把 TOTP Vault 编译成 Ubuntu 上可直接运行或安装的版本：
#
#   dist/totp-vault-<版本>-linux-<架构>.tar.gz   解压即用：./totp-vault
#   dist/totp-vault_<版本>_<架构>.deb            sudo dpkg -i 安装，开始菜单可见
#
#   ./scripts/编译为乌班图版本.sh                 构建 release，产出上面两个包
#   ./scripts/编译为乌班图版本.sh --install       构建后安装到 ~/.local（无需 sudo）
#   ./scripts/编译为乌班图版本.sh --system        构建 .deb 后用 sudo dpkg 装到系统
#   ./scripts/编译为乌班图版本.sh --no-deb        只产便携 tar.gz
#   ./scripts/编译为乌班图版本.sh --check         打包前先跑 cargo check --all-targets + cargo test --workspace
#   ./scripts/编译为乌班图版本.sh --fast          关掉 LTO 并放宽 codegen-units，构建更快、体积略大
#
# 依赖：Rust 工具链（cargo）、dpkg-deb。Rune 框架从 GitHub 拉取（Cargo.toml 里固定 rev）。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

APP=totp-vault
DIST="$ROOT/dist"
ICON_DIR="$ROOT/assets/icons"
ICON_SIZES="16 24 32 48 64 128 256 512"
MODE=package          # package | install-user | install-system
BUILD_DEB=1
RUN_CHECKS=0
FAST=0

say()  { printf '\n\033[1;36m==> %s\033[0m\n' "$*"; }
warn() { printf '\033[1;33m警告: %s\033[0m\n' "$*" >&2; }
die()  { printf '\n\033[1;31m错误: %s\033[0m\n' "$*" >&2; exit 1; }

usage() {
    cat <<'EOF'
用法: 编译为乌班图版本.sh [开关]

  （无开关）      构建 release，产出 portable tar.gz 与 .deb 到 dist/
  -i, --install   构建后安装到 ~/.local（二进制、桌面项、图标），无需 sudo
  -s, --system    构建 .deb 并用 sudo dpkg -i 安装到系统
      --no-deb    跳过 .deb，只产便携 tar.gz
  -c, --check     打包前跑 cargo check --all-targets 与 cargo test --workspace
  -f, --fast      更快的优化构建（关闭 LTO），产物体积略大
  -h, --help      显示本帮助

产物：
  dist/totp-vault-<版本>-linux-<架构>.tar.gz   解压后直接运行其中的 totp-vault
  dist/totp-vault_<版本>_<架构>.deb            sudo dpkg -i 安装；sudo dpkg -r totp-vault 卸载
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        -i|--install) MODE=install-user ;;
        -s|--system)  MODE=install-system ;;
        --no-deb)     BUILD_DEB=0 ;;
        -c|--check)   RUN_CHECKS=1 ;;
        -f|--fast)    FAST=1 ;;
        -h|--help)    usage; exit 0 ;;
        *)            die "未知参数：$1（用 --help 查看用法）" ;;
    esac
    shift
done

if [ "$MODE" = install-system ] && [ "$BUILD_DEB" -eq 0 ]; then
    die "--system 需要 .deb，不能和 --no-deb 一起用。"
fi

# ---- 前置检查 ----
command -v cargo >/dev/null 2>&1 || die "未找到 cargo，请先安装 Rust 工具链：https://rustup.rs"
[ -f "$ROOT/Cargo.toml" ] || die "脚本的上一级目录不是 totp-vault 项目根目录。"
# Rune 从 GitHub 拉取（Cargo.toml 固定 rev），无需本地检出；首次构建 cargo 会自行 clone。
if [ "$BUILD_DEB" -eq 1 ] && ! command -v dpkg-deb >/dev/null 2>&1; then
    warn "未找到 dpkg-deb，跳过 .deb 打包。"
    BUILD_DEB=0
    [ "$MODE" = install-system ] && die "系统安装需要 dpkg-deb。"
fi

[ -f "$ICON_DIR/app-icon.svg" ] || die "缺少应用图标：$ICON_DIR/app-icon.svg"
for size in $ICON_SIZES; do
    [ -f "$ICON_DIR/png/$APP-$size.png" ] || die "缺少应用图标：$ICON_DIR/png/$APP-$size.png"
done

missing_build_libs=()
for p in x11 wayland-client xkbcommon; do
    if command -v pkg-config >/dev/null 2>&1 && ! pkg-config --exists "$p" 2>/dev/null; then
        missing_build_libs+=("$p")
    fi
done
if [ "${#missing_build_libs[@]}" -gt 0 ]; then
    warn "缺少构建期系统库（${missing_build_libs[*]}）。若编译失败，先执行："
    printf '        sudo apt install build-essential pkg-config libx11-dev libwayland-dev libxkbcommon-dev libgl1-mesa-dev\n' >&2
fi

# ---- 版本与架构 ----
VERSION="$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n1)"
[ -n "$VERSION" ] || die "无法从 Cargo.toml 读取版本号。"

case "$(uname -m)" in
    x86_64|amd64)  ARCH=x86_64; DEB_ARCH=amd64 ;;
    aarch64|arm64) ARCH=aarch64; DEB_ARCH=arm64 ;;
    *) die "暂不支持的架构：$(uname -m)（只支持 x86_64 / aarch64）。" ;;
esac

PKG_NAME="totp-vault-$VERSION-linux-$ARCH"
DEB_FILE="$DIST/totp-vault_${VERSION}_${DEB_ARCH}.deb"
TAR_FILE="$DIST/$PKG_NAME.tar.gz"

# ---- 构建 ----
if [ "$RUN_CHECKS" -eq 1 ]; then
    say "1/2 编译检查 (cargo check --all-targets)"
    cargo check --all-targets
    say "2/2 单元与 UI 测试 (cargo test --workspace)"
    cargo test --workspace
fi

if [ "$FAST" -eq 1 ]; then
    export CARGO_PROFILE_RELEASE_LTO=false
    export CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
    export CARGO_PROFILE_RELEASE_OPT_LEVEL=2
fi

say "构建 release（$ARCH，首次构建耗时较长）"
build_log="$(mktemp)"
trap 'rm -f "$build_log"' EXIT
set +e
# 只转发进度与错误：依赖的 warning 太多，会把真正要看的内容埋掉。
cargo build --release --locked --bin "$APP" 2>&1 \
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
    die "构建失败，先修上面的错误。"
fi
rm -f "$build_log"
trap - EXIT

TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
BIN="$TARGET_DIR/release/$APP"
[ -x "$BIN" ] || die "没有找到构建产物：$BIN"
say "二进制就绪：$BIN（$(du -h "$BIN" | cut -f1)）"

# 二进制要求的最低 glibc：在本机发行版上构建，就只能在同样新或更新的系统上运行。
GLIBC_MIN=""
if command -v objdump >/dev/null 2>&1; then
    GLIBC_MIN="$(objdump -T "$BIN" 2>/dev/null \
        | grep -o 'GLIBC_[0-9][0-9.]*' | sort -Vu | tail -n1 | sed 's/^GLIBC_//')" || true
fi

# ---- 打包暂存区 ----
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
PAYLOAD="$STAGE/$PKG_NAME"
mkdir -p "$PAYLOAD"

install -m 0755 "$BIN" "$PAYLOAD/$APP"
install -m 0644 "$ROOT/LICENSE" "$PAYLOAD/LICENSE"

write_desktop() {
    cat > "$1" <<'EOF'
[Desktop Entry]
Type=Application
Name=TOTP Vault
Name[zh_CN]=TOTP 验证器
GenericName=TOTP Authenticator
GenericName[zh_CN]=TOTP 验证器
Comment=Private, offline-first TOTP authenticator
Comment[zh_CN]=离线优先的 TOTP 验证器，可选加密云同步
Exec=totp-vault
Icon=totp-vault
Terminal=false
Categories=Utility;Security;
Keywords=totp;otp;2fa;authenticator;
StartupWMClass=totp-vault
EOF
}

write_desktop "$PAYLOAD/$APP.desktop"
install -m 0644 "$ICON_DIR/app-icon.svg" "$PAYLOAD/$APP.svg"

mkdir -p "$DIST"

# ---- 便携 tar.gz ----
if [ "$MODE" != install-user ]; then
    say "打包便携版：dist/$PKG_NAME.tar.gz"
    rm -f "$TAR_FILE"
    tar -C "$STAGE" -czf "$TAR_FILE" "$PKG_NAME"
fi

# ---- .deb ----
make_deb() {
    local deb_root="$STAGE/deb"
    local dep
    dep="libc6, libgcc-s1"
    [ -n "$GLIBC_MIN" ] && dep="libc6 (>= $GLIBC_MIN), libgcc-s1"

    mkdir -p "$deb_root/DEBIAN" \
             "$deb_root/usr/bin" \
             "$deb_root/usr/share/applications" \
             "$deb_root/usr/share/icons/hicolor/scalable/apps" \
             "$deb_root/usr/share/doc/$APP"

    install -m 0755 "$BIN" "$deb_root/usr/bin/$APP"
    install -m 0644 "$PAYLOAD/$APP.desktop" "$deb_root/usr/share/applications/$APP.desktop"
    install -m 0644 "$PAYLOAD/$APP.svg" "$deb_root/usr/share/icons/hicolor/scalable/apps/$APP.svg"
    for size in $ICON_SIZES; do
        install -D -m 0644 "$ICON_DIR/png/$APP-$size.png" \
            "$deb_root/usr/share/icons/hicolor/${size}x${size}/apps/$APP.png"
    done
    install -m 0644 "$ROOT/LICENSE" "$deb_root/usr/share/doc/$APP/copyright"

    cat > "$deb_root/DEBIAN/control" <<EOF
Package: $APP
Version: $VERSION
Section: utils
Priority: optional
Architecture: $DEB_ARCH
Depends: $dep
Recommends: libvulkan1, mesa-vulkan-drivers, gnome-keyring
Maintainer: TOTP Vault Maintainers <totp-vault@localhost>
Description: private offline-first TOTP authenticator
 TOTP Vault keeps TOTP secrets encrypted on this machine and can
 optionally sync only ciphertext to your own Cloudflare D1 database.
 A phone-sized desktop UI, protected by the system biometric or PIN
 gate and the platform credential store.
EOF

    say "打包 deb：dist/$(basename "$DEB_FILE")"
    rm -f "$DEB_FILE"
    dpkg-deb --root-owner-group -Zxz --build "$deb_root" "$DEB_FILE" >/dev/null
}

if [ "$BUILD_DEB" -eq 1 ] && [ "$MODE" != install-user ]; then
    make_deb
fi

# ---- 安装 ----
install_user() {
    local data="${XDG_DATA_HOME:-$HOME/.local/share}"
    say "安装到 ~/.local"
    install -D -m 0755 "$BIN" "$HOME/.local/bin/$APP"
    install -D -m 0644 "$PAYLOAD/$APP.desktop" "$data/applications/$APP.desktop"
    install -D -m 0644 "$ICON_DIR/app-icon.svg" "$data/icons/hicolor/scalable/apps/$APP.svg"
    for size in $ICON_SIZES; do
        install -D -m 0644 "$ICON_DIR/png/$APP-$size.png" \
            "$data/icons/hicolor/${size}x${size}/apps/$APP.png"
    done

    command -v update-desktop-database >/dev/null 2>&1 \
        && update-desktop-database "$data/applications" >/dev/null 2>&1 || true
    command -v gtk-update-icon-cache >/dev/null 2>&1 \
        && gtk-update-icon-cache -f -t "$data/icons/hicolor" >/dev/null 2>&1 || true

    case ":$PATH:" in
        *":$HOME/.local/bin:"*) ;;
        *) warn "$HOME/.local/bin 不在 PATH 里；重新登录，或把下面一行加进 ~/.profile："
           printf '        export PATH="$HOME/.local/bin:$PATH"\n' >&2 ;;
    esac

    say "安装完成"
    printf '    启动：%s/.local/bin/%s\n' "$HOME" "$APP"
    printf '    卸载：rm -f %s/.local/bin/%s %s/applications/%s.desktop\n' \
        "$HOME" "$APP" "$data" "$APP"
    printf '          rm -f %s/icons/hicolor/*/apps/%s.*\n' "$data" "$APP"
}

case "$MODE" in
    install-user)
        install_user
        ;;
    install-system)
        say "dpkg 安装系统包"
        if [ "$(id -u)" -eq 0 ]; then
            dpkg -i "$DEB_FILE"
        else
            command -v sudo >/dev/null 2>&1 || die "需要 root 权限安装；请以 root 运行或安装 sudo。"
            sudo dpkg -i "$DEB_FILE"
        fi
        say "安装完成"
        printf '    启动：在应用菜单里找 “TOTP Vault”，或终端执行 totp-vault\n'
        printf '    卸载：sudo dpkg -r %s\n' "$APP"
        ;;
    package)
        say "产物"
        printf '    便携版：%s（%s）\n' "$TAR_FILE" "$(du -h "$TAR_FILE" | cut -f1)"
        if [ "$BUILD_DEB" -eq 1 ]; then
            printf '    安装包：%s（%s）\n' "$DEB_FILE" "$(du -h "$DEB_FILE" | cut -f1)"
            printf '\n    安装：sudo dpkg -i %s\n' "$DEB_FILE"
        fi
        printf '    直接运行：tar -xzf %s && ./%s/totp-vault\n' "$TAR_FILE" "$PKG_NAME"
        if [ -n "$GLIBC_MIN" ]; then
            printf '    运行要求：glibc >= %s（在本机构建，更老的 Ubuntu 需在对应系统上重新构建）\n' "$GLIBC_MIN"
        fi
        ;;
esac
