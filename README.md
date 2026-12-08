# TOTP Vault v1.0

个人自用的 RFC 6238 验证器：单机可用、密钥本地加密；可选把**密文**同步到你自己的 Cloudflare D1 数据库。手机宽度窗口（390 pt，初始高度 844 pt，可纵向拉伸），桌面/手机同一套视图。

## 运行

```sh
cargo run                       # 正常启动
cargo check && cargo test --workspace
cargo run -- --list-scenes      # headless 场景
cargo run -- --snap out.png --scene codes --settle --scale 2
```

同一个用户只运行一个窗口：再次启动会把已在运行的窗口带到前台并退出，不会开出第二个实例；`--snap` / `--tree` / `--script` 等 headless 运行不占这个名额，可以和窗口同时跑。

`./脚本工具/乌班图-自动重启.sh` 会监听 `src/`、`crates/`、`assets/` 与 `Cargo.toml`，每次保存都增量构建并重开窗口；重开前会先关闭所有正在运行的旧实例（包括手动启动的和别的 profile 的），再启动新版本。构建失败时保留旧窗口不动，修好再保存即可。窗口每次重启都要重新过门禁，这是设计如此。给它加 `--check` 则改为每次保存跑门禁而不是开窗。需要 `cargo install cargo-watch`。

`./脚本工具/双端-启动.command` 同时打开 macOS 原生窗口和 iOS 模拟器（默认用已启动的那台，没有就启动第一个可用 iPhone），用来对照同一份改动在两端的效果；加 `--watch` 保存即重建并重开两端，`--build-only` 只出产物。重开窗口同样要过门禁。

`rune dev` 可热补丁 `src/view.rs`、`src/scenes.rs` 与 `src/ui/**/*.rs`（需先安装 rune CLI）。Rune 框架直接编译同级检出 `../rune`（见 `Cargo.toml`）：`rune`、`rune-kit` 与所有 `[patch.crates-io]` 都指向那棵树，没有 rev 可锁；用户目录里的 `files\scripts\refresh-rune.ps1` 每五小时 fast-forward 它的 `dev` 分支。

## 打包与图标

图标源在 `assets/icons/`（SVG 主稿、多尺寸 PNG、Windows `.ico`、macOS `.icns`、Android mipmap 与 iOS `AppIcon.appiconset`）；桌面运行时还会用内嵌的 512 px PNG 设置窗口与 Dock 图标。

- Linux：`./脚本工具/编译为乌班图版本.sh --install` 装到 `~/.local`，或 `./脚本工具/编译为乌班图版本.sh --system` 生成并安装 `.deb`；菜单与窗口图标来自 hicolor 多尺寸 PNG/SVG。
- macOS：`./脚本工具/编译为苹果电脑版本.command --install` 生成带 `.icns` 的 `TOTP Vault.app` 并装到 `~/Applications`。
- macOS 一键安装：`./脚本工具/安装到苹果电脑.command` 构建后把产物移入 `~/Applications`，只保留这一份（不在 `dist/` 留下第二个 `.app`）；`--open` 安装后打开，`--debug`/`--check` 可用。
- Windows：`./脚本工具/编译为视窗版本.sh` 在 Git Bash / MSYS2 里构建 release，产出 `dist/Windows/totp-vault.exe` 并直接打开。默认是发布构建（完整 LTO + 单 codegen unit）；源码没变时直接复用上次的 exe、不再调用 cargo（`--rebuild` 强制重编）；本地反复调试加 `--fast` 关闭 LTO 换编译速度；另有 `--debug` / `--check` / `--no-open` / `--no-zip` 可用；`build.rs` 把 `assets/icons/totp-vault.ico` 嵌进 exe，资源管理器、任务栏与窗口都显示该图标。不想开 Git Bash 时用 `脚本工具\视窗-启动.cmd`（双击即可）：默认 debug 增量构建后直接开窗，参数与 `乌班图-启动.sh` 相同（`--check` / `--quick` / `--build-only` / `--release`，其余参数原样交给应用）；因为 Windows 会锁住正在运行的 exe，它构建前会先关掉旧窗口，`--quick` 不构建、不受影响。
- Android：`./脚本工具/安卓-启动.sh`（默认 x86_64 模拟器，安装并启动；只产出 APK 用 `./脚本工具/编译为安卓版本.sh`，等价于 `--build-only`）；`--abi arm64-v8a --release --build-only` 产出真机 APK 到 `target/android/totp-vault/arm64-v8a/`，APK 内打包 adaptive icon 与旧版 mipmap。Windows 上用 Git Bash 运行同一脚本即可，需要 JDK 21、Kotlin 编译器与 Python 3（`KOTLINC` / `PYTHON` 可显式指定）。签名默认用一次性的调试密钥（只能全新安装）；要能覆盖升级，把 `ANDROID_KEYSTORE` 指向固定的 keystore，并按需设置 `ANDROID_KEYSTORE_PASS` / `ANDROID_KEY_ALIAS` / `ANDROID_KEY_PASS`。
- iOS（macOS + Xcode）：`./脚本工具/编译为苹果手机版本.command` 构建、签名并安装到已配对的 iPhone，`--build-only` 只产出 `dist/ios/TOTP Vault.app`；`--unsigned --build-only` 跳过签名（CI 产物，安装前需重签）；`./脚本工具/编译为苹果手机版本.command --simulator` 构建并装进模拟器（默认已启动的那台，没有就启动第一个可用 iPhone），`--simulator --build-only` 产出 `dist/ios-sim/TOTP Vault.app`，`--debug` 用 debug profile 快速迭代。设备构建需要 Xcode、`rustup target add aarch64-apple-ios`、开发证书与 provisioning profile；模拟器只需 `rustup target add aarch64-apple-ios-sim`。
- iPhone 一键安装：`./脚本工具/安装到苹果手机.command` 只选已配对的真机，构建、签名后按 bundle id 原地覆盖安装并尝试启动（不卸载，密码库数据保留，设备上不会出现第二份）；`--device <UDID>` 指定设备，`--debug`/`--check` 可用。

### GitHub Actions

`.github/workflows/build.yml` 每次推送与 PR 都会跑：桌面三平台（Linux / Windows / macOS）的格式化、测试、clippy 与 release 构建；安卓 arm64 APK（`脚本工具/安卓-启动.sh --release`）；iOS 真机 `.app`（`--unsigned`，额外跑一遍带 actool 图标与 Info.plist 的打包流程）。供应链作业跑 `cargo audit`、`cargo deny`（策略见 `deny.toml`：许可证白名单、只允许 crates.io；Rune 已是 `../rune` 路径依赖，不是 git 源）与 `cargo geiger`。

推送 `main` 或 `v*` 标签时，`release` 作业用 `scripts/package_release.py` 汇总所有产物：桌面二进制打成 `.tar.gz` / `.zip` 并附 `LICENSE`、`README.md`、`SECURITY.md`；手机产物原样上传（`totp-vault-Android-arm64.apk`、`totp-vault-iOS-arm64.ipa`）；`SHA256SUMS` 覆盖每一个文件。CI 没有 Apple 签名身份，所以 iOS 的 `.ipa` 未签名，安装前要用 Xcode 或重签工具签一次。安卓若在仓库 secret 里配置 `ANDROID_KEYSTORE_BASE64`（keystore 的 base64）与 `ANDROID_KEYSTORE_PASS` / `ANDROID_KEY_ALIAS` / `ANDROID_KEY_PASS`，就用这把固定密钥签名，升级可直接覆盖安装；不配置则用一次性调试密钥，只能全新安装。

## 它做什么

- 首次运行随机生成 `vault_key` 并交给平台受保护存储（Linux Secret Service / Apple Keychain / Windows 凭据管理器 / Android Keystore）。应用没有口令，也没有自己的 PIN：本机有 Windows Hello / Touch ID / Face ID / Ubuntu 的 polkit 管理员密码 / Android 的锁屏验证（BiometricPrompt，允许 PIN / 图案 / 密码）时，建库前先用系统验证一次，之后每次打开都只走系统验证；本机没有可用的系统验证时，应用直接以钥匙串的静态保护打开，并在开始页说明这一点。有验证但传感器被锁定或系统调用失败时按失败关闭处理，不会退回钥匙串直开。
- 验证码列表：倒计时环、点击复制（15 秒自动清理）、搜索（`/` 聚焦、Esc 清空；搜索框右侧的二维码图标直达扫码屏）、编辑、回收站（90 天）、彻底删除（三态：正常 / 回收站 / 彻底删除；彻底删除后回收站与备份都不再保留载荷，只留无载荷墓碑防止离线设备复活）、二维码扫码导入（默认摄像头，图片识别可选）、手动输入与 `otpauth://` URI。添加账号页第一行的密钥输入框同时接受裸 Base32 密钥和完整的 `otpauth://` URI，粘贴 URI 时会自动拆分成名称、服务商与密钥。所有带返回键的页面（添加、编辑、回收站、云同步、备份、转移码导入、扫码、关于）都能在页面任意位置向右滑动、或用鼠标向右拖动来返回，效果与顶栏返回键完全相同；行程不够的短拖动会放弃。
- **扫码默认调用摄像头实时识别**：添加账号、Google 转移两处入口共用同一个扫码屏，打开即预览摄像头画面并自动识别二维码，识别到本地解析、不上传任何内容。没有摄像头或权限被拒时，扫码屏只显示原因；图片入口在添加账号页。桌面版（Linux / Windows / macOS）在添加账号页另有「从屏幕截图识别」：点按后自动截取整块桌面、在本地搜索二维码并填入，不需要手动框选。第一张截图先保持窗口不动（二维码常在窗口旁边），没找到时才自动最小化窗口再截一次，然后恢复窗口——不会隐藏应用，也不会看起来像重启；识别仍完全在本地完成。移动端不显示该入口。添加账号页的「从剪贴板图片识别」也是桌面入口：手机的截图落在相册里，移动端只保留「选择图片文件」，由系统选择器取图。该入口与摄像头、剪贴板、图片文件共用同一个解析器，单账号二维码与 Google「转移账号」多账号二维码都会自动识别。Linux 走 XDG desktop portal 的截图（Wayland 与 X11 都支持），macOS 用系统自带 `screencapture`，Windows 用 PowerShell `CopyFromScreen` 截取整块桌面，都不需要额外的系统库。摄像头后端按平台选择：Linux = Video4Linux2、Windows = MediaFoundation、macOS = AVFoundation（nokhwa 原生后端）；iOS 走 AVFoundation（objc2 原生桥接，首次扫码时请求相机权限），Android 暂用图片路径（Camera2 接入点见 `docs/PLATFORM-AUTH.md`），其它平台同理。
- 从 Google 验证器批量转移：「添加账号」的扫码、屏幕截图、剪贴板图片与图片文件入口会自动区分单个账号码和官方「转移账号」码，识别到 Google 转移码时进入预览。用摄像头扫描官方「转移账号」二维码（或降级为截图识别），应用解析 `otpauth-migration://` 里的 protobuf，列出可导入的 TOTP 账号（HOTP / MD5 / 无效条目会明确计数跳过），确认后才写入密码库；同一批码重复扫描不会重复添加。转移码是明文种子的载体，界面会给出风险提示。
- 自动锁定（默认 5 分钟；不锁定 / 1 / 2 / 5 / 10 / 15 / 30 分钟；iOS/Android 上启用平台验证后固定为「立即」锁定，设置页隐藏该项）与语言、外观选择都会持久化到配置文件，重启后保持；同步设备 ID 也固定下来。语言支持 English、简体中文、繁體中文、Deutsch、Ελληνικά、Español、Français、Italiano、हिन्दी 九种。设置页只保留底栏高度与底栏内容垂直位置（−/+ 按钮或滑块，范围越界自动夹紧）；顶栏不可配置，设置页本身也不显示标题栏。手机上的设置页没有固定头部，状态栏区域保持透明：列表滚动时从状态栏下方穿过，并按设定的「手机顶部间距」在顶部渐隐，不再在状态栏下面留一条突兀的空色块。失焦不轮询、空闲零请求。
- 可选云同步：Cloudflare token → 自动发现账户与数据库 → 逐条记录加密同步。记录用应用内置的共享密钥加密，**换设备只填 token 就能把 D1 里的账号自动下载并解密**（密钥只为遮挡随手浏览，不作为对抗 token 泄露的边界）。整个发现与同步过程在后台线程执行，界面显示当前阶段（如「正在检查数据库 2/5」）与已用秒数，超时会提示仍在进行而不是卡住；连接复用 + 读写超时，慢在哪一阶段会写进日志。token 用 `vault_key` 派生密钥加密落盘（AAD 绑定 `vault_id`、不绑沙盒路径，iOS 重装换容器后仍能读），界面不再回显。token 错误会显示 Cloudflare 的具体原因并写入日志。配置过凭据的设备**打开密码库时自动同步一轮**，窗口重新获得焦点时也会同步，两次之间至少隔 30 秒；「立即同步」随时可手动触发。刚同步完重开窗口不会再拨一次。
- **设置页可以清除本机数据**：删除本机账号库、设置、Cloudflare 凭据、日志以及系统钥匙串里的 `vault_key`，然后回到首次运行。云端 D1 数据不会被删除；清除后本机数据无法恢复，除非从其他设备或转移码重新导入。
- **每次打开都要过门禁**：冷启动与闲置解锁都先调用平台验证（Windows Hello、Touch ID / Face ID 或 Ubuntu 的 polkit 管理员密码），验证通过后才会从系统钥匙串取出 `vault_key`。闲置自动锁定后会直接弹出系统验证（窗口在前台时；已切到别的应用则等窗口重新获得焦点再弹），不用再点一次「验证」按钮。没有平台验证的设备不提供闲置计时，锁上之后没有任何东西可以再验证。**这与“不锁定”不同**，“不锁定”只取消闲置计时，不会跳过门禁。文件本身不含任何可被口令解开的密钥槽。
- **账号转移有两条明文分支**，都不落盘、不加密：「转移到本应用」每个二维码最多 8 个账号，包含名称、服务商、密钥、位数、周期、算法全部字段；「转移到其他验证器」使用 Google Authenticator 兼容的 `otpauth-migration`，每个二维码最多 10 个账号（周期不是 30 秒的账号会被跳过并计数）。二维码逐张手动翻页（左右滑动二维码、鼠标左右拖动，或点按 ‹ ›），每张都可单独导入。添加账号页的摄像头扫码、屏幕截图、剪贴板图片与图片文件入口会自动区分本应用转移码、Google 转移码和单个 `otpauth://` URI，分别进入对应预览。**代价**：二维码就是账号密钥的明文载体，谁拍到就拿到对应账号的 2FA 种子，因此只在他人看不到的屏幕上显示。

## 排错

“关于”页可复制诊断日志路径；日志位于系统配置目录下的 `TOTP Vault/totp-vault.log`（Linux 通常 `~/.config/TOTP Vault/`）。导入 token、同步、备份、密码库写入与设置保存的失败都会带上时间戳记在这里，界面也会显示简要原因。日志不写密钥、token、otpauth URI 或明文账号；文件上限 256 KiB，超出后保留一份 `.log.1`。设置文件是同目录的 `prefs.json`。

macOS 的「从屏幕截图识别二维码」需要“屏幕录制”权限。权限绑定在应用的代码签名上：ad-hoc 签名每次重建都会产生新的 CDHash，系统设置里看着已授权，实际仍会反复询问。打包脚本会优先使用本机的 Apple Development / Developer ID 证书；没有证书时才退回 ad-hoc。若仍提示，先退出应用，执行 `tccutil reset ScreenCapture dev.totpvault.app` 清掉旧授权，再打开 `~/Applications/TOTP Vault.app` 授权一次。直接运行 `cargo run` 或从终端启动时，macOS 会把权限记在终端应用上，而不是 TOTP Vault。

Cloudflare 自定义 token 至少需要 `Account Settings: Read`（列出账户）与 `D1: Edit`（列库、建库、读写），不需要 Zone/DNS 权限。

## 不做

多用户、团队共享、账号体系、服务端解密、后台轮询同步、短信/WebAuthn、网页自动填充。

架构与模块划分见 `ARCHITECTURE.md`；安全边界见 `SECURITY.md`；平台接入状态见 `docs/PLATFORM-AUTH.md`。
