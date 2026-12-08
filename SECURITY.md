# 安全边界

## 密钥层级（无应用口令）

随机 32 字节 `vault_key` → 平台受保护存储（Linux Secret Service、macOS/iOS Keychain、Windows Credential Manager；Android 为 Keystore 密钥加密的应用私有存储）→ HKDF-SHA256 派生本地库文件 key（`file-v1`）和 Cloudflare 凭据 key（`cloud-credential-v1`）。云端记录不用 `vault_key`，而是用编译进应用的共享密钥、以 `account_key` 为上下文派生（见「同步」）。

**没有用户口令，没有口令 KDF，没有恢复密钥，没有加密备份容器，也没有旧库兼容路径。** 数据 key 只存在于平台受保护存储（系统钥匙串；Android 为 Keystore 密钥保护的私有存储）和解锁后的进程内存；`vault.dat` 和云端 `meta` 都无法单独解出它。设置页的「清除本机数据」会删除本机库、设置、Cloudflare 凭据、日志（含轮转文件）、残留临时文件和上述钥匙串条目，并回到首次运行；云端 D1 不在清除范围内。

- 本地 v2 文件头 68 字节：magic `TOTPVLT` + 版本字节 `03`、salt 与 key_epoch（保留字段，不参与当前 key 派生）、vault_id、body_nonce(24B)。外层 XChaCha20-Poly1305 以整个头部为 AAD。
- 每条记录独立 AEAD，AAD = `account_key ‖ rev(大端)`；`vault_id` 由外层文件头绑定（整个头部是外层 AAD），不在记录 AAD 里。其中 `account_key` 是账号 TOTP 密钥的域分隔 SHA-256 摘要（记录的唯一身份，不含独立 id）；推给 D1 的 nonce/ct 就是本地这一份字节。
- 解密后重新跑 `totp::normalize`；校验失败一律拒绝，不猜。

## 失败即关闭

错误 key、位翻转、截断、schema 不符或文件头被改（`vault_id`、`key_epoch`、salt、nonce 都在外层 AAD 里）都返回错误；同步出错时整轮回滚，本地记录逐字不变。文件写入用同目录临时文件 + fsync + rename + 目录 fsync，会话持有文件指纹，保存时发现外部改动报 `Changed`；本地生成的 HLC 只增不减，合并时用 `max_seen_hlc` 压制旧副本，较旧的推送不会覆盖云端较新的行。POSIX 0600/0700。

## 打开应用的门禁

没有应用口令，也没有应用 PIN；`gate.json`、Argon2 校验和「记住 PIN」标记都已删除。门禁只有一层：**平台自己的用户验证**。

- 启动时在门禁工作线程上探测本机是否有可用的平台验证（Windows Hello、macOS/iOS 的 Touch ID / Face ID、Linux 的 pkexec 与图形会话）。答案经 `poll` 回到 UI，`view` 从不直接调用平台 API。
- **有平台验证**：每次冷启动、每次闲置解锁都调用系统弹窗，验证通过后才从系统钥匙串读取 `vault_key`；验证失败就拒绝打开，没有应用侧的降级路径。Windows Hello 由系统决定用 face / 指纹 / 安全密钥 / Hello PIN，Hello PIN 是系统因素，应用既不保存也读不到。
- **没有平台验证**：应用直接以钥匙串的静态保护打开，首次运行页和解锁页明说这一点。未录入指纹的 Linux 桌面、未配置 Hello 的 Windows、没有锁屏凭据或生物识别的 Android 都属于这一类。探测本身失败（传感器被锁定、OS 调用出错）不属于这一类：那是有门禁却无法验证，按失败关闭处理，不会退回钥匙串直开。
- iOS/Android 上一旦有平台验证，自动锁定固定为「立即」，设置页隐藏自动锁定栏；没有门禁的设备不提供闲置计时，因为锁上之后没有任何东西可以再验证。
- **平台验证只是“谁在使用这台设备”的检查，不改变钥匙串的加密**：能读当前用户钥匙串的进程仍然能读 `vault_key`。真正把 key 绑到用户验证上的实现（Android Keystore 的 `setUserAuthenticationRequired`、Apple 的 `SecAccessControl`、Windows Hello 的 key credential）尚未接入，见 `docs/PLATFORM-AUTH.md`。

Linux 只用 polkit：`pkexec /usr/bin/true` 由会话里的 polkit 代理弹出管理员密码验证、再执行一个空操作，应用只看退出码。它验证的是“一个管理员”，多管理员机器上不一定是当前用户；Ubuntu 的默认动作是 `auth_admin_keep`，系统可能把授权缓存几分钟，应用无法阻止。没有图形会话（无 `DISPLAY` / `WAYLAND_DISPLAY`）时不把 pkexec 当作可用门禁，否则代理无法弹窗、应用会永远打不开。

平台门禁的实现边界见 `docs/PLATFORM-AUTH.md`：Linux 用 polkit（pkexec）要求管理员密码，macOS/iOS 用 LocalAuthentication（Touch ID / Face ID，仅生物识别策略，无系统密码降级），Windows 用 Windows Hello（`UserConsentVerifier`，系统决定用 face / 指纹 / 安全密钥 / Hello PIN），Android 用 Rune 的 `Tx::request_user_presence`（`BiometricPrompt`，API 26+，允许设备 PIN / 图案 / 密码），不再另写一套原生桥；Android 的密钥绑定（`setUserAuthenticationRequired` + `CryptoObject`）仍待接入，钥匙串存储本身已按平台切换。Apple、Windows 与 Android 的系统弹窗由系统进程绘制，应用只收到成功/失败，人脸、指纹与系统凭据不进入应用内存、日志或文件。Apple/Windows/Linux 在门禁工作线程上等待系统结论，Android 由 Rune 在 `poll` 里发起并接收；两者都经 `poll` 回到 UI 线程，窗口在弹窗期间保持可绘制。验证结果决定是否释放钥匙串里的 `vault_key`，按钮点击本身不释放。每次冷启动与每次闲置自动锁定都重新验证；"不锁定"只取消闲置计时，不代表跳过门禁。

## 同步

单用户、单库、密文上行。D1 里只有 `meta` / `devices` 行和逐条记录的同步元数据（`account_key`、rev、HLC、state、时间戳、`vault_id`）与 `nonce/ct`；**没有账号名、发行方或密钥明文**。记录载荷用编译进应用的共享密钥加密（HKDF-SHA256 按账号密钥派生记录密钥）：这是"换设备只填 API token 就能把数据同步下来"的取舍——任何拿到 token 的安装都能解密，只挡随手翻数据库的人，不构成对拿到 token 或应用二进制者的保密边界。本机 `vault.dat` 仍由系统钥匙串里的 key 加密，门禁与本地静态保护不变。条件写用 `>=`（幂等重放不产生重复行），每轮先整库拉取、合并，再推送，按记录的最后修改时间（HLC 全序）双向同步：较新的编辑/软删除覆盖较旧的，时间相同不做操作。删除有三态：正常、回收站（90 天可恢复）、彻底删除；到期或主动彻底删除后 `nonce/ct` 被清空，本地与云端只留无载荷墓碑。墓碑永久保留，任何客户端都不会物理删除它——否则旧设备或旧的云端副本会把已彻底删除的密钥重新插回云端。

Cloudflare 侧即使整库被拖走，拿到的也只是逐条 AEAD 密文；但解密所需的共享密钥就在应用二进制里，因此不把它当作保密边界，密钥只用于遮挡非针对性的浏览。

本机的 `credentials.enc`（Cloudflare 账户/库 id 与 token）由 `vault_key` 派生的密钥加密，AAD 绑定 `vault_id`，**不绑沙盒绝对路径**：iOS 重装或从备份恢复会更换应用数据容器的 UUID，文件随容器移动后内容仍然有效；绑定路径会让存活的凭据文件无法解密，而 `vault.dat` 仍能打开，表现为「账号都在，但同步说从未配置」。

## 账号转移

「账号转移」页提供两条**明文**分支，均不加密、不写文件：

- **转移到本应用**：每个二维码最多 8 个账号，载荷是 `totpvault-transfer://v1?data=<base64url(JSON)>`，包含 name / issuer / secret / digits / period / algorithm 全部字段；多张二维码各自独立可导入，不需要任何密钥或第二帧。
- **转移到其他验证器**：`otpauth-migration://`（Google Authenticator 兼容），每个二维码最多 10 个账号；周期不是 30 秒的账号无法用该格式表达，会被跳过并计数。

**安全代价必须写明**：二维码就是账号密钥的明文载体。谁拍到或截到二维码，谁就拿到对应账号的 2FA 种子；本应用没有恢复密钥，也没有加密备份容器来掩盖这一点。缓解手段只有「只在他人看不到的屏幕上显示」以及用完立即离开此页（锁定或离开时二维码与预览像素会被清空）。添加账号页的扫码、屏幕截图与图片入口会自动区分本应用转移码、Google 转移码和单个 `otpauth://` URI，分别进入对应预览，非匹配码失败关闭。

## 摄像头扫码

三处二维码入口（添加账号 / 本应用转移 / Google 转移）默认进入共享扫码屏：采集线程从摄像头抓帧，RGBA 像素本地交给 `rxing`（ZXing 的 Rust 移植）解码，命中后按各入口自己的严格解析器处理，非匹配码一律失败关闭。预览帧只写入 `rune::Pixels` 用于显示，解码结果经 `Latest` 落到 UI 线程，后台线程从不直接改状态；离开扫码屏、锁定或退出窗口都会置停止标志释放设备。摄像头帧与识别结果都不写盘、不进日志、不上传网络。设备不存在、被占用或权限被拒时，扫码屏只明示原因；添加账号页的剪贴板图片与图片文件入口仍走同一套解析逻辑。采集库 nokhwa 的 unsafe 内部止于依赖边界；iOS 的 AVFoundation 桥在 `src/camera.rs` 的 `platform` 模块内，是本应用自己的受审 `unsafe` 岛（objc2 的每个 Objective-C 调用都是 unsafe），只做采集、像素拷贝和释放设备，不写盘、不记录帧。其余代码保持 `#![deny(unsafe_code)]`。

## 从 Google 验证器转移账号

这是与本应用的账号转移码**完全不同**的通道，入口在「添加账号」的摄像头扫码、屏幕截图、剪贴板图片与图片文件路径。`otpauth-migration://offline?data=...` 是 Google 用 protobuf 明文携带一批种子的二维码；`crates/totp/src/migration.rs` 手工解码 wire format，不引入 protobuf 运行时。结构错误（错误 scheme、非法 base64、截断、非法 wire type、过大载荷、没有可用 TOTP 账号）直接失败；单条 HOTP / MD5 / 无效秘密则计数跳过，不静默丢弃。解析结果只是预览，按确认后逐条写入 `vault` 并用同一 AEAD 加密；按秘密去重，重复扫描同一批码不会双写。预览中的明文种子只活在内存里，锁定或离开页面即清空。

**安全代价**：转移码本身就是明文种子的一次性载体，谁拍到截图谁拿到这些账号的 2FA 种子。界面明确提示「只在可信设备上导入、不要分享截图」；日志只记失败类别，不写 URI、秘密或截图内容。导入的账号随后与普通账号一样参与端到端加密同步，但**不会**自动清除 Google 那边的原始账号。

## 诊断日志

配置目录的 `totp-vault.log` 记录导入、同步、转移码、门禁、钥匙串、库文件和设置保存失败的类别与原因；当前日志超过 256 KiB 时轮转为 `totp-vault.log.1`，两份都受同一上限约束。写日志前对已知秘密做替换，且调用方只传错误文本，不传 token、key、PIN、URI、响应体或明文记录。

## 明确不防

- 设备已解锁时的本地内存/剪贴板读取（剪贴板 15 秒清理仅防事后遗留）。
- 已登录系统账户的进程直接调用平台钥匙串 API（这是"信任设备"模型的固有边界）。
- 没有平台验证的设备上的第二因素：只有系统钥匙串的静态保护，没有应用级验证。
- 同账号 Cloudflare token 被滥用：token 权限由用户在 CF 侧控制。
- 恶意 OS/输入法/屏幕录制。
- 两次会话之间把 `vault.dat` 整体换成同一 key 的旧副本：文件格式不保存版本历史，AAD 只保证单次打开的内容完整；同步的 HLC 高水位只约束记录合并，不证明本机文件未被替换。
