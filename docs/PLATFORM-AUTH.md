# 平台接入边界

本文件只记录每个目标**已经接了哪条代码路径**。没接的能力不宣传也不假装可用；
门禁与凭据存储先于功能（见 `SECURITY.md`）。

## 解锁门禁

应用没有自己的口令或 PIN。门禁只有平台验证一层；平台没有可用验证时，应用直接以系统
钥匙串的静态保护打开，并在开始页/解锁页说明这一点。

| 目标 | 平台验证 | 没有已验证的凭据时 |
|---|---|---|
| Linux | polkit：`pkexec /usr/bin/true` 要求管理员密码；有图形会话且 `pkexec` 在 PATH 上才算可用 | 无门禁步骤 |
| Windows | Windows Hello（WinRT `UserConsentVerifier`），系统已配置 Hello 才算可用；face / 指纹 / 安全密钥 / Hello PIN 由系统决定 | 无门禁步骤 |
| macOS / iOS | LocalAuthentication（`LAContext`，仅 `DeviceOwnerAuthenticationWithBiometrics`）：macOS 为 Touch ID，iOS 为 Face ID / Touch ID；未录入或 API 不可用才算没有 | 无门禁步骤 |
| Android | Rune 的 `Tx::request_user_presence`（`BiometricPrompt`，API 26+，无 AndroidX）：API 30+ 允许生物识别 + 设备凭据，API 29 用 `setDeviceCredentialAllowed`，API 26–28 用 `KeyguardManager` 确认锁屏凭据；PIN / 图案 / 密码由系统验证 | 无门禁步骤 |

规则：探测和验证都返回 `rune::UserPresenceResult`，不是一个裸 `bool`。三种结果分开处理：

- `Unavailable` / `NotEnrolled`：**本机没有门禁**，按钥匙串静态保护打开，页面说明这一点。
- `LockedOut` / `Failed`：**有门禁但拒绝**（传感器锁定、重试耗尽、OS 调用出错、探测失败），失败关闭，不回落到钥匙串直开。
- `Cancelled`：用户关掉了系统弹窗，不是验证失败：不报错、不写日志、按钮恢复可点。

Linux 只走 pkexec；它的“可用”要求有图形会话（`DISPLAY` 或
`WAYLAND_DISPLAY`）且 `pkexec` 在 PATH 上——polkit 代理需要图形会话才能画弹窗，否则
应用会陷入永远打不开的解锁页。pkexec 退出码 126（用户取消）映射为 `Cancelled`，127 和其他
非零退出码是 `Failed`（失败关闭）。Windows Hello
由系统选择验证方式，可能要求 Hello PIN——它是 Hello 的一个因素，应用既不保存也读不到。
移动端（iOS/Android）有平台验证后，自动锁定固定为「立即」，设置页隐藏整个自动锁定栏：
窗口离开屏幕（应用进入后台）立即锁定；回到前台并重新获得焦点时自动发起一次验证，不需要
点解锁按钮。没有门禁的设备不显示自动锁定项；已保存的自动锁定时间仍会执行（默认 5 分钟），
锁定后直接读钥匙串解锁。桌面端有平台验证时，闲置自动锁定在窗口仍处于前台时立即发起一次
系统验证；锁定发生时窗口不在前台，则在重新获得焦点时发起；手动锁定不自动弹窗。
`src/gate.rs` 的 `platform` 模块是桌面/iOS 的唯一开关；Android 走 Rune 的同名接口，不在这里
另写一套。每次 prompt 带一个 generation，锁库会推进它，旧 prompt 的结论一律丢弃；锁库还会
翻 `CancelToken`，让 Apple 立即 `invalidate` 自己的系统弹窗。

**尚未接入：把 key 绑到用户验证。** 目前的平台验证只决定“是否去读钥匙串里的
`vault_key`”，钥匙串条目本身仍由当前 OS 用户会话保护；能读该会话钥匙串的进程可以绕过
弹窗直接读 key。要把它变成加密绑定，各平台需要：

| 目标 | 需要的机制 |
|---|---|
| Android | Keystore 密钥 `setUserAuthenticationRequired(true)` + `BiometricPrompt` 的 `CryptoObject`，用它包裹 `vault_key` |
| macOS / iOS | SecItem 的 `kSecAccessControlUserPresence` / `kSecAccessControlBiometryCurrentSet`，每次读取由系统验证 |
| Windows | Windows Hello `KeyCredential`（`RequestSignAsync` 每次弹 Hello）派生的 KEK，包裹 `vault_key` |
| Linux | 没有等价机制：Secret Service 读取不验证身份，pkexec 只回一个退出码 |

Apple 实现要点：
- 只用生物识别策略，不请求 `DeviceOwnerAuthentication`，因此系统不会弹「使用密码」降级按钮。
- 系统拥有传感器和弹窗（`LocalAuthentication.framework`），应用只拿到 `BOOL`；人脸/指纹数据不进入进程、日志或文件。
- `evaluatePolicy` 的回调在框架私有队列执行，平台验证在门禁工作线程上用带 90 秒超时的通道等待；等待期间每 50 ms 检查 `CancelToken`，锁库会 `invalidate` 并立即返回 `Cancelled`，超时同样 `invalidate` 并失败关闭。UI 线程不等待系统弹窗。
- `LAError` 按类型映射：`BiometryNotEnrolled` / `PasscodeNotSet` → `NotEnrolled`（无门禁），`BiometryNotAvailable` → `Unavailable`，`BiometryLockout` → `LockedOut`（失败关闭，冷启动也不会因为锁定期而直开钥匙串），用户/系统取消 → `Cancelled`。
- iOS 必须在 `Info.plist` 带 `NSFaceIDUsageDescription`（`scripts/编译为苹果手机版本.command` 已写入）；macOS 的 Touch ID 由签名后的 `.app` 使用，无需额外 entitlement。
- 无 Touch ID 的 Mac（Mac mini / Mac Pro / 无 Touch ID 键盘的 iMac）与未录入 Face ID/Touch ID 的设备没有门禁步骤，直接以钥匙串保护打开。

Windows 实现要点：
- 使用 WinRT `Windows.Security.Credentials.UI.UserConsentVerifier`：`CheckAvailabilityAsync` 判断
  系统是否已配置 Hello，`IUserConsentVerifierInterop::RequestVerificationForWindowAsync` 以应用
  自己的 HWND 为宿主弹出系统验证（桌面应用用普通 `RequestVerificationAsync` 可能把弹窗
  留在主窗口后面）；应用只收到 `UserConsentVerificationResult`，不接触人脸、指纹或 PIN 数据。
- 检查与验证都在门禁工作线程（`Latest`）上执行，弹窗结论经 `poll` 回到 UI 线程；视图只读
  `gate.platform` 缓存，绝不在绘制时调用平台 API。不能在 UI 线程上 `IAsyncOperation::join`：
  该等待不泵消息，STA 的完成回调投递到同一个被阻塞的线程，界面会卡成「未响应」。
- 工作线程进入 MTA（`COINIT_MULTITHREADED`），完成回调走线程池而不是消息循环；`join` 因此
  不会自锁。
- 只有 `Verified` 放行；`Canceled` → `Cancelled`（静默），`RetriesExhausted` → `LockedOut`，
  `NotConfiguredForUser` → `NotEnrolled`（无门禁），`DeviceNotPresent` / `DisabledByPolicy` →
  `Unavailable`（失败关闭），`DeviceBusy` 和 `join` 失败 → `Failed`（失败关闭）。
  可用性探测把 `NotConfiguredForUser` 当 `NotEnrolled`、`DeviceNotPresent` / `DisabledByPolicy`
  当 `Unavailable`（无门禁）。没有应用侧密码/PIN 可回落。
- Hello 的验证方式由系统决定，可能是 face、指纹、安全密钥或 Hello PIN；应用无法只请求
  生物识别。设置页和首次运行页因此使用「Windows Hello」而不是「生物识别」文案。
- Rune 关闭了 winit 的拖放，也就没有 winit 在 UI 线程上的 `OleInitialize`；因此
  `gate::platform::windows_hello` 在第一次 WinRT 调用前自己 `CoInitializeEx`，并用 `Drop`
  平衡 `CoUninitialize`。这是 `AGENTS.md` 所列审计过的 `unsafe` 小岛之一。
- `cfg(test)` 下 `available()` 固定为 `Unavailable`，门禁 prompt 也不启动真实 worker：测试机
  即使配置了 Hello 也不会弹系统验证；需要门禁的用例直接设 `gate.platform = PlatformGate::Present`
  并调用 `finish_gate_job`。

Android 实现要点：
- prompt 由 Rune 的 `Tx::request_user_presence` 负责（`dev.rune.RuneUserPresence` 的
  `BiometricPrompt` / `KeyguardManager` 路径），应用只在 `poll` 里把请求交给它；`RuneView` /
  `RuneActivity` 已经由 `scripts/安卓-启动.sh` 一起编译进 APK，没有第二套 Kotlin 桥。
- 请求用默认的 `allow_device_credential`（允许系统 PIN / 图案 / 密码），与 Windows Hello 允许
  Hello PIN 一致；Android 不允许 `setNegativeButton` 与设备凭据并存，这一点由 Rune 的
  `effective_cancel()` 处理。
- Android 没有单独的可用性探测：第一次 prompt 就是探测。`NotEnrolled` / `Unavailable`（API 26–27
  且没有可用的锁屏凭据）把设备降为「无门禁」，下一次打开走钥匙串。
- 结论按 Rune 的 request id 与应用的 generation 双重校验；进入后台时 Rune 会取消
  `BiometricPrompt`，应用同步锁库并丢弃迟到的结论。
- `android/AndroidManifest.xml` 声明 `android.permission.USE_BIOMETRIC`（`BiometricPrompt`
  在没有它的安装包里无法弹出）；相机权限仍不声明，Android 用图片路径。

## 数据密钥

| 目标 | 存储 |
|---|---|
| Linux | Secret Service（`keyring` + zbus） |
| macOS / iOS | Keychain（`keyring` apple-native） |
| Windows | Credential Manager（`keyring` windows-native） |
| Android | Android Keystore（`android-native-keyring-store`，context 来自 `src/android_jni.rs`） |

## 摄像头与二维码

| 目标 | 实时摄像头 | 备注 |
|---|---|---|
| Linux | V4L2（nokhwa） | |
| Windows | MediaFoundation（nokhwa） | |
| macOS | AVFoundation（nokhwa） | |
| iOS | AVFoundation（objc2 桥，`src/camera.rs`） | 首次进入扫码屏请求相机权限；模拟器没有摄像头，扫码屏只显示原因 |
| Android | 未接 Camera2 | 扫码屏只显示原因；图片入口在添加账号页 |

iOS 的相机权限由 `AVCaptureDevice` 在采集线程请求；`Info.plist` 的
`NSCameraUsageDescription` 由 `scripts/编译为苹果手机版本.command` 写入。拒绝权限时
扫码屏显示「摄像头被占用或没有权限」，图片路径仍然可用。

## 全屏截图识别

| 目标 | 实现 |
|---|---|
| Linux | XDG desktop portal Screenshot（D-Bus） |
| macOS | `screencapture` |
| Windows | PowerShell `CopyFromScreen` |
| iOS / Android | 不支持，入口不渲染 |

`screen::supported()` 为 `false` 时界面不出现入口；`camera::available()` 失败时扫码屏
只明示原因，图片入口在添加账号页。

## 更新这份文件

新增一个平台的桥接模块时，同时更新对应表格和 `SECURITY.md` 的门禁段落；
删除或暂缓某条路径时也要改这里，不要只改代码。
