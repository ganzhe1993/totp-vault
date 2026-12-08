#!/usr/bin/env bash
# Build, bundle, sign and install the iOS app: a connected iPhone or the Simulator.
#
#   ./scripts/编译为苹果手机版本.command                          build + install + launch on the paired iPhone
#   ./scripts/编译为苹果手机版本.command --simulator              build + install + launch in the iOS Simulator
#   ./scripts/编译为苹果手机版本.command --build-only             build and sign into dist/ios, do not install
#   ./scripts/编译为苹果手机版本.command --simulator --build-only leave dist/ios-sim/"TOTP Vault".app, no install
#   ./scripts/编译为苹果手机版本.command --no-launch              build + install, but do not launch
#   ./scripts/编译为苹果手机版本.command --debug                  debug profile (faster incremental builds)
#   ./scripts/编译为苹果手机版本.command --unsigned --build-only  unsigned .app for CI / re-signing (device)
#
# The framework is a local Rune checkout (see Cargo.toml). The iOS host lives in
# src/ios_host.rs and embeds the Rune view through rune::ios::view_app.
#
# Prerequisites: Xcode + iOS SDK and rustup target aarch64-apple-ios (device) or
# aarch64-apple-ios-sim (simulator). A device build also needs a development
# certificate and a provisioning profile; set IOS_SIGN_IDENTITY / IOS_PROFILE to
# override discovery, or pass --unsigned to skip signing entirely (CI output that
# is re-signed before install). The simulator build uses the booted Simulator, or
# boots the first available iPhone when none is booted; set SIM_DEVICE to a name
# or UDID.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

APP_NAME="TOTP Vault"
APP_EXE="totp-vault"
BUNDLE_ID="dev.totpvault.app"
ICON="$ROOT/assets/icons/ios/Assets.xcassets"
VERSION="$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n1)"
INSTALL=1
LAUNCH=1
SIMULATOR=0
UNSIGNED=0
PROFILE=release
CARGO_PROFILE_ARGS=(--release)

say() { printf '\n\033[1;36m==> %s\033[0m\n' "$*"; }
die() { printf '\n\033[1;31m错误: %s\033[0m\n' "$*" >&2; exit 1; }

[ "$(uname -s)" = Darwin ] || die "iOS 只能在 macOS 上构建。"
command -v xcodebuild >/dev/null 2>&1 || die "未安装 Xcode。"

while [ $# -gt 0 ]; do
    case "$1" in
        --simulator|--sim) SIMULATOR=1 ;;
        --debug) PROFILE=debug; CARGO_PROFILE_ARGS=() ;;
        --build-only) INSTALL=0 ;;
        --no-launch) LAUNCH=0 ;;
        --unsigned) UNSIGNED=1 ;;
        -h|--help) sed -n '2,21p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) die "未知参数: $1" ;;
    esac
    shift
done

if [ "$UNSIGNED" -eq 1 ] && [ "$SIMULATOR" -eq 1 ]; then
    die "--unsigned 只用于真机构建；模拟器构建固定 ad-hoc 签名。"
fi
if [ "$UNSIGNED" -eq 1 ] && [ "$INSTALL" -eq 1 ]; then
    die "--unsigned 只能配合 --build-only：未签名的 .app 不能安装。"
fi

if [ "$SIMULATOR" -eq 1 ]; then
    RUST_TARGET=aarch64-apple-ios-sim
    SDK=iphonesimulator
    PLATFORM=iphonesimulator
    OUT="$ROOT/dist/ios-sim"
else
    RUST_TARGET=aarch64-apple-ios
    SDK=iphoneos
    PLATFORM=iphoneos
    OUT="$ROOT/dist/ios"
fi

xcrun --sdk "$SDK" --show-sdk-version >/dev/null 2>&1 || die "Xcode 里没有 iOS SDK (${SDK})。"
rustup target list --installed 2>/dev/null | grep -qx "$RUST_TARGET" \
    || die "缺少 Rust 目标。执行: rustup target add ${RUST_TARGET}"
[ -n "$VERSION" ] || die "无法从 Cargo.toml 读取版本号。"
[ -d "$ICON" ] || die "缺少 iOS 图标: $ICON"

say "编译 $APP_NAME $VERSION ($RUST_TARGET, $PROFILE)"
# Match the Info.plist/actool deployment target. Leaving Rust's default at iOS 10
# makes prebuilt NEON objects (blake3/ring) reference newer libSystem helpers such as
# ___chkstk_darwin, which the 10.0 link then cannot resolve.
IPHONEOS_DEPLOYMENT_TARGET=15.0 \
CARGO_TARGET_DIR="$ROOT/target" cargo build \
    "${CARGO_PROFILE_ARGS[@]+"${CARGO_PROFILE_ARGS[@]}"}" \
    --target "$RUST_TARGET" -p totp-vault --bin "$APP_EXE"

APP="$OUT/$APP_NAME.app"
# Keep build outputs out of Spotlight so LaunchServices does not register every
# .app under the same bundle id as another installed copy.
mkdir -p "$ROOT/dist"
: > "$ROOT/dist/.metadata_never_index"
# A previous build already carries the profile Xcode installed for this device. Keep a
# copy across the rebuild: if the profile is no longer in the usual caches, deleting the
# old .app first would make an otherwise valid rebuild fail with "profile not found".
PREV_PROFILE=""
if [ -f "$APP/embedded.mobileprovision" ]; then
    PREV_PROFILE="$(mktemp "${TMPDIR:-/tmp}/totp-ios-prev.XXXXXX")"
    cp "$APP/embedded.mobileprovision" "$PREV_PROFILE"
fi
rm -rf "$APP"
mkdir -p "$APP"
cp "target/$RUST_TARGET/$PROFILE/$APP_EXE" "$APP/"
printf 'APPL????' >"$APP/PkgInfo"

PLIST="$(mktemp "${TMPDIR:-/tmp}/totp-ios-plist.XXXXXX")"
ICON_PLIST="$(mktemp "${TMPDIR:-/tmp}/totp-ios-icon.XXXXXX")"
ENTITLEMENTS="$(mktemp "${TMPDIR:-/tmp}/totp-ios-ent.XXXXXX")"
PROFILE_FULL="$(mktemp "${TMPDIR:-/tmp}/totp-ios-profile.XXXXXX")"
cleanup() { rm -f "$PLIST" "$ICON_PLIST" "$ENTITLEMENTS" "$PROFILE_FULL" "$PREV_PROFILE"; }
trap cleanup EXIT

# Icon: compile the asset catalog and keep the primary-icon keys iOS 26 needs.
xcrun actool "$ICON" --compile "$APP" --platform "$PLATFORM" \
    --minimum-deployment-target 15.0 --app-icon AppIcon \
    --output-partial-info-plist "$ICON_PLIST" >/dev/null

cat >"$PLIST" <<PLISTEOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleDisplayName</key>
    <string>$APP_NAME</string>
    <key>CFBundleExecutable</key>
    <string>$APP_EXE</string>
    <key>CFBundleIdentifier</key>
    <string>$BUNDLE_ID</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>$APP_NAME</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>$VERSION</string>
    <key>CFBundleVersion</key>
    <string>$VERSION</string>
    <key>CFBundleIconName</key>
    <string>AppIcon</string>
    <key>CFBundleIcons</key>
    <dict>
        <key>CFBundlePrimaryIcon</key>
        <dict>
            <key>CFBundleIconFiles</key>
            <array>
                <string>AppIcon60x60</string>
            </array>
            <key>CFBundleIconName</key>
            <string>AppIcon</string>
        </dict>
    </dict>
    <key>CFBundleIcons~ipad</key>
    <dict>
        <key>CFBundlePrimaryIcon</key>
        <dict>
            <key>CFBundleIconFiles</key>
            <array>
                <string>AppIcon60x60</string>
                <string>AppIcon76x76</string>
            </array>
            <key>CFBundleIconName</key>
            <string>AppIcon</string>
        </dict>
    </dict>
    <key>LSRequiresIPhoneOS</key>
    <true/>
    <key>MinimumOSVersion</key>
    <string>15.0</string>
    <key>NSCameraUsageDescription</key>
    <string>Scan TOTP QR codes. Frames are decoded on this iPhone and never uploaded.</string>
    <key>NSFaceIDUsageDescription</key>
    <string>Unlock your TOTP vault with Face ID. The vault key stays in the Keychain.</string>
    <key>UILaunchScreen</key>
    <dict>
        <key>UIColorName</key>
        <string>LaunchBackground</string>
        <key>UIImageName</key>
        <string>LaunchLogo</string>
        <key>UIImageRespectsSafeAreaInsets</key>
        <true/>
    </dict>
    <key>UIApplicationSceneManifest</key>
    <dict>
        <key>UIApplicationSupportsMultipleScenes</key>
        <false/>
        <key>UISceneConfigurations</key>
        <dict>
            <key>UIWindowSceneSessionRoleApplication</key>
            <array>
                <dict>
                    <key>UISceneConfigurationName</key>
                    <string>Default Configuration</string>
                    <key>UISceneDelegateClassName</key>
                    <string>TotpIosSceneDelegate</string>
                </dict>
            </array>
        </dict>
    </dict>
    <key>UIDeviceFamily</key>
    <array>
        <integer>1</integer>
        <integer>2</integer>
    </array>
    <key>UIRequiredDeviceCapabilities</key>
    <array>
        <string>arm64</string>
    </array>
    <key>UISupportedInterfaceOrientations</key>
    <array>
        <string>UIInterfaceOrientationPortrait</string>
        <string>UIInterfaceOrientationLandscapeLeft</string>
        <string>UIInterfaceOrientationLandscapeRight</string>
    </array>
    <key>UISupportedInterfaceOrientations~ipad</key>
    <array>
        <string>UIInterfaceOrientationPortrait</string>
        <string>UIInterfaceOrientationPortraitUpsideDown</string>
        <string>UIInterfaceOrientationLandscapeLeft</string>
        <string>UIInterfaceOrientationLandscapeRight</string>
    </array>
</dict>
</plist>
PLISTEOF
cp "$PLIST" "$APP/Info.plist"

if [ "$SIMULATOR" -eq 1 ]; then
    # Simulator apps are not provisioned; an ad-hoc signature is all simctl needs.
    say "签名并验证（模拟器 ad-hoc）"
    codesign --force --sign - "$APP"
    codesign --verify --strict "$APP"
elif [ "$UNSIGNED" -eq 1 ]; then
    # CI has no Apple Development identity. Keeping the .app unsigned keeps the
    # artifact re-signable with any team (Xcode, or a sideload tool).
    say "未签名（CI 产物，安装前需签名）"
else
    SIGN_ID="${IOS_SIGN_IDENTITY:-}"
    if [ -z "$SIGN_ID" ]; then
        SIGN_ID="$(security find-identity -v -p codesigning 2>/dev/null \
            | sed -n 's/.*"\(Apple Development: [^"]*\)"/\1/p' | head -n1 || true)"
    fi
    [ -n "$SIGN_ID" ] || die "没有可用的签名身份。"

    MOBILEPROVISION="${IOS_PROFILE:-}"
    if [ -z "$MOBILEPROVISION" ]; then
        MOBILEPROVISION="$(ls -t "$HOME"/Library/MobileDevice/Provisioning\ Profiles/*.mobileprovision 2>/dev/null | head -n1 || true)"
    fi
    if [ -z "$MOBILEPROVISION" ]; then
        MOBILEPROVISION="$(ls -t "$HOME"/Library/Developer/Xcode/DerivedData/*/Build/Products/Release-iphoneos/*.app/embedded.mobileprovision 2>/dev/null | head -n1 || true)"
    fi
    if [ -z "$MOBILEPROVISION" ] && [ -n "$PREV_PROFILE" ] && [ -f "$PREV_PROFILE" ]; then
        MOBILEPROVISION="$PREV_PROFILE"
    fi
    [ -n "$MOBILEPROVISION" ] && [ -f "$MOBILEPROVISION" ] || die "找不到 provisioning profile。设置 IOS_PROFILE=<path.mobileprovision>。"
    cp "$MOBILEPROVISION" "$APP/embedded.mobileprovision"

    security cms -D -i "$MOBILEPROVISION" >"$PROFILE_FULL" 2>/dev/null || die "无法解析 profile。"
    plutil -extract Entitlements xml1 -o "$ENTITLEMENTS" "$PROFILE_FULL" 2>/dev/null \
        || die "profile 里没有 Entitlements。"

    say "签名并验证"
    codesign --force --sign "$SIGN_ID" --entitlements "$ENTITLEMENTS" \
        --generate-entitlement-der --timestamp=none --strip-disallowed-xattrs "$APP"
    codesign --verify --strict "$APP"
fi

say "产物: $APP"
if [ "$SIMULATOR" -eq 1 ] && [ "$INSTALL" -eq 1 ]; then
    UDID="${SIM_UDID:-}"
    if [ -z "$UDID" ] && [ -n "${SIM_DEVICE:-}" ]; then
        case "$SIM_DEVICE" in
            *-*-*-*-*) UDID="$SIM_DEVICE" ;;
            *) UDID="$(xcrun simctl list devices available | awk -F'[()]' -v want="$SIM_DEVICE" 'index($0, want) && !/unavailable/ {print $2; exit}')" ;;
        esac
        [ -n "$UDID" ] || die "找不到模拟器：${SIM_DEVICE}"
    fi
    if [ -z "$UDID" ]; then
        UDID="$(xcrun simctl list devices booted | awk -F'[()]' '/\(Booted\)/ {print $2; exit}')"
    fi
    if [ -z "$UDID" ]; then
        UDID="$(xcrun simctl list devices available | awk -F'[()]' '/iPhone/ && /\(Shutdown\)/ {print $2; exit}')"
        [ -n "$UDID" ] || die "没有可用的 iOS 模拟器，先在 Xcode 里装一个 iPhone 模拟器。"
    fi
    if ! xcrun simctl list devices booted | grep -q "(${UDID})"; then
        say "启动模拟器 $UDID"
        xcrun simctl boot "$UDID" 2>/dev/null || true
        open -a Simulator --args -CurrentDeviceUDID "$UDID" 2>/dev/null || open -a Simulator
        xcrun simctl bootstatus "$UDID" -b
    else
        open -a Simulator --args -CurrentDeviceUDID "$UDID" >/dev/null 2>&1 \
            || open -a Simulator >/dev/null 2>&1 || true
    fi
    say "安装到模拟器 $UDID"
    xcrun simctl terminate "$UDID" "$BUNDLE_ID" 2>/dev/null || true
    xcrun simctl install "$UDID" "$APP"
    if [ "$LAUNCH" -eq 1 ]; then
        say "启动"
        xcrun simctl launch --terminate-running-process "$UDID" "$BUNDLE_ID" >/dev/null
    fi
elif [ "$INSTALL" -eq 1 ]; then
    UDID="${UDID:-$(xcrun devicectl list devices 2>/dev/null | awk '/physical/ {print $2; exit}')}"
    [ -n "$UDID" ] || die "没有找到已配对的 iPhone。"
    say "安装到 $UDID"
    xcrun devicectl device install app --device "$UDID" "$APP"
    if [ "$LAUNCH" -eq 1 ]; then
        say "启动"
        xcrun devicectl device process launch --terminate-existing --device "$UDID" "$BUNDLE_ID" || true
    fi
fi
