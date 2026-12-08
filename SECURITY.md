# 安全边界

## 密钥与本地库

- 随机 32 字节 `vault_key` 只存放在平台凭据存储：Linux Secret Service、macOS/iOS Keychain、Windows Credential Manager、Android Keystore 保护的应用私有存储；解锁后存在进程内存。
- HKDF-SHA256 派生本地文件 key（`file-v1`）和 Cloudflare 凭据 key（`cloud-credential-v1`）。没有应用口令、恢复密钥或加密备份容器。
- 本地 v2 文件头 68 字节：`TOTPVLT\x03`(8) + salt(16) + `vault_id`(16) + `key_epoch`(4) + body_nonce(24)。整个头是外层 XChaCha20-Poly1305 的 AAD。
- 每条记录独立 XChaCha20-Poly1305，AAD = `account_key ‖ rev(大端)`。`account_key` 是 TOTP 密钥的域分隔 SHA-256，记录没有独立 id；持久化记录的 nonce/ct 就是推给 D1 的字节。
- 解密后重新跑 `totp::normalize`。错 key、位翻转、截断、schema 不符或文件头改动都返回错误。
- 保存用同目录临时文件 + fsync + rename + 目录 fsync；会话持有文件指纹，检测到外部改动返回 `Changed`；库文件和凭据目录使用 POSIX 0600/0700。
- 「清除本机数据」删除 `vault.dat`、设置、`credentials.enc`、日志（含 `.1`）和平台钥匙串条目；D1 不删。

## 门禁

- 只有平台验证：Windows Hello、macOS/iOS Touch ID / Face ID、Linux polkit（`pkexec /usr/bin/true`）、Android Rune 的 `Tx::request_user_presence`（`BiometricPrompt`）。
- 启动时在门禁 worker 探测；结果经 `poll` 回 UI，`view` 不调用平台 API。
- `Present`：冷启动和每次锁定后的重新打开都先弹系统验证，通过后才从钥匙串读 `vault_key`；`Failed` / `LockedOut` 保持关闭。
- `Absent`（探测得到 `Unavailable` / `NotEnrolled`，或验证时凭据已撤销）：没有可用的平台门禁，直接以钥匙串的静态保护打开，界面说明这一点。
- 手机有平台门禁时，自动锁定固定为「立即」，设置页隐藏自动锁定项。
- 没有平台门禁时设置页也不显示自动锁定项；已保存的闲置时间仍会执行（默认 5 分钟），锁上后直接读钥匙串解锁。
- 平台验证只确认「谁在使用设备」，不改变钥匙串的加密。能读当前用户钥匙串的进程仍能读 `vault_key`；密钥绑定尚未接入，见 `docs/PLATFORM-AUTH.md`。
- Linux 的 pkexec 只认退出码，验证的是管理员，不一定是当前用户；需要图形会话；授权缓存由 polkit 控制。
- Windows Hello 由系统选择 face / 指纹 / 安全密钥 / Hello PIN；应用只收结果。

## 同步

- D1 只有 `meta`、`devices` 和 `records` 的同步元数据（`account_key`、`vault_id`、rev、HLC、state、时间戳）与 `nonce/ct`；没有账号名、发行方或 TOTP 密钥明文。
- 记录载荷用编译进应用的共享密钥、按 `account_key` 派生；拿到 token 的安装能解密，共享密钥只遮挡随手翻数据库，不构成保密边界。
- 每轮先整库拉取、按 HLC 合并，再推送；条件写用 `>=`，幂等重放不产生重复行。
- 删除三态：正常、回收站（90 天）、彻底删除。到期或彻底删除后只留无载荷墓碑；墓碑永久保留。
- 整库被拿走时得到的是逐条 AEAD 密文加同步元数据。
- `credentials.enc` 由 `vault_key` 派生的 key 加密，AAD 绑定 `vault_id`，不绑路径。

## 二维码、转移与导入

- 「账号转移」是明文：本应用码 `totpvault-transfer://v1?data=<base64url(JSON)>` 每个二维码最多 8 个账号；Google 码 `otpauth-migration://` 每个最多 10 个，周期不是 30 秒的账号跳过并计数。
- 二维码就是 2FA 种子的明文载体；拍到或截到就得到种子。锁定时清除二维码和预览，导入预览在按返回离开时清除。
- 添加账号的扫码、截图、剪贴板和图片入口共用严格解析：本应用码、Google 码、单个 `otpauth://` 分别进入对应预览，其余失败。
- Google 导入在 `crates/totp/src/migration.rs` 手工解 protobuf：结构错误整码失败；单条 HOTP / MD5 / 无效 secret 计数跳过。解析结果只是预览，确认后才写入本地库并加密；按 secret 去重；不会删除 Google 原账号。

## 摄像头

- 摄像头帧只在内存中交给 `rxing` 解码；预览只写入 `rune::Pixels`，结果经 `Latest` 回 UI。不写盘、不进日志、不上传。
- 离开扫码屏、锁定或关闭窗口时停止采集并释放设备。
- Android 未接实时摄像头，只提供图片入口。

## 日志

- `totp-vault.log` 记录导入、同步、转移、门禁、钥匙串、库文件和设置保存失败；超过 256 KiB 轮转到 `.1`。
- 云同步/导入的 token 在写入前用 `diag::redact` 替换；其他调用方只传失败类别和错误文本。

## 不防

- 设备已解锁时的内存或剪贴板读取；剪贴板 15 秒清理只防事后遗留。
- 当前系统账户下的进程直接读平台钥匙串。
- 无平台门禁设备上的应用级二次验证。
- 同账户 Cloudflare token 被滥用；权限由用户在 Cloudflare 侧控制。
- 恶意 OS、输入法或屏幕录制。
- 两次会话之间把 `vault.dat` 换成同一 key 的旧副本：AAD 只保证单次打开的内容完整，HLC 高水位只约束记录合并。
