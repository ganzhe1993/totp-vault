# 平台接入边界

本文件只记录每个目标**已经接了哪条代码路径**。没接的能力不宣传也不假装可用；
门禁与凭据存储先于功能（见 `SECURITY.md`）。

## 解锁门禁

| 目标 | 生物识别 | 未接时的行为 |
|---|---|---|
| Linux | fprintd（`fprintd-list` / `fprintd-verify`），已录入指纹才算可用 | — |
| Windows | Windows Hello（WinRT `UserConsentVerifier`），系统已配置 Hello 才算可用；face / 指纹 / 安全密钥 / Hello PIN 由系统决定 | PIN 门禁（4–12 字符，Argon2id） |
| macOS / iOS | LocalAuthentication（`LAContext`，仅 `DeviceOwnerAuthenticationWithBiometrics`）：macOS 为 Touch ID，iOS 为 Face ID / Touch ID；未录入或 API 不可用才算没有 | PIN 门禁 |
| Android | BiometricPrompt 未接 | PIN 门禁 |

规则：一旦绑定生物识别，就没有 PIN 降级；传感器或 API 失败直接拒绝打开。Windows Hello
由系统选择验证方式，可能要求 Hello PIN——它是 Hello 的一个因素，不是应用的 Argon2 PIN；
绑定 Hello 后应用仍然不提供自己的 PIN 入口。
移动端（iOS/Android）绑定生物识别后，自动锁定固定为「立即」，设置页隐藏整个自动锁定栏：
窗口离开屏幕（应用进入后台）立即锁定；回到前台并重新获得焦点时自动发起一次生物识别，
不需要点解锁按钮；PIN 门禁仍使用可选的闲置时长。桌面端（Windows / Linux / macOS）绑定平台
门禁后，闲置自动锁定在窗口仍处于前台时立即发起一次系统验证；锁定发生时窗口不在前台，则在
重新获得焦点时发起；手动锁定不自动弹窗。
`src/gate.rs` 的 `platform` 模块是唯一开关，未接平台返回 `false`，因此首次运行会绑定 PIN。

Apple 实现要点：
- 只用生物识别策略，不请求 `DeviceOwnerAuthentication`，因此系统不会弹「使用密码」降级按钮。
- 系统拥有传感器和弹窗（`LocalAuthentication.framework`），应用只拿到 `BOOL`；人脸/指纹数据不进入进程、日志或文件。
- `evaluatePolicy` 的回调在框架私有队列执行，平台验证在门禁工作线程上用带 90 秒超时的通道等待；超时会 `invalidate` 取消弹窗并失败关闭。UI 线程不等待系统弹窗。
- iOS 必须在 `Info.plist` 带 `NSFaceIDUsageDescription`（`scripts/编译为苹果手机版本.command` 已写入）；macOS 的 Touch ID 由签名后的 `.app` 使用，无需额外 entitlement。
- 无 Touch ID 的 Mac（Mac mini / Mac Pro / 无 Touch ID 键盘的 iMac）与未录入 Face ID/Touch ID 的设备会正常落到 PIN 门禁。

Windows 实现要点：
- 使用 WinRT `Windows.Security.Credentials.UI.UserConsentVerifier`：`CheckAvailabilityAsync` 判断
  系统是否已配置 Hello，`IUserConsentVerifierInterop::RequestVerificationForWindowAsync` 以应用
  自己的 HWND 为宿主弹出系统验证（桌面应用用普通 `RequestVerificationAsync` 可能把弹窗
  留在主窗口后面）；应用只收到 `UserConsentVerificationResult`，不接触人脸、指纹或 PIN 数据。
- 检查与验证都在门禁工作线程（`Latest`）上执行，弹窗结论经 `poll` 回到 UI 线程；视图只读
  `platform_gate` 缓存，绝不在绘制时调用平台 API。不能在 UI 线程上 `IAsyncOperation::join`：
  该等待不泵消息，STA 的完成回调投递到同一个被阻塞的线程，界面会卡成「未响应」。
- 工作线程进入 MTA（`COINIT_MULTITHREADED`），完成回调走线程池而不是消息循环；`join` 因此
  不会自锁。
- 只有 `Verified` 放行；`Canceled`、`RetriesExhausted`、`DeviceNotPresent`、
  `NotConfiguredForUser`、`DisabledByPolicy`、`DeviceBusy` 都失败关闭，不回落应用 PIN。
- Hello 的验证方式由系统决定，可能是 face、指纹、安全密钥或 Hello PIN；应用无法只请求
  生物识别。设置页和首次运行页因此使用「Windows Hello」而不是「生物识别」文案。
- Rune 关闭了 winit 的拖放，也就没有 winit 在 UI 线程上的 `OleInitialize`；因此
  `gate::platform::windows_hello` 在第一次 WinRT 调用前自己 `CoInitializeEx`，并用 `Drop`
  平衡 `CoUninitialize`。这是 `AGENTS.md` 所列审计过的 `unsafe` 小岛之一。
- `cfg(test)` 下 `available()` 固定为 `false`：测试机即使配置了 Hello，首次运行测试仍绑定
  PIN，不会弹系统验证或改绑门禁。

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
