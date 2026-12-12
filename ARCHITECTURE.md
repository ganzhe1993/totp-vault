# 架构

```
src/main.rs      桌面入口：单实例 claim（headless 除外）→ totp_vault::start()
src/lib.rs       AppSpec、poll/on_key/焦点回调、Runtime 装配；模块树与审计过的 unsafe 岛屿
src/scenes.rs    命名无头状态：快照与测试共用的夹具
src/tests/       按领域拆分的 Runtime 测试（codes / entry / gate / layout / scan / scenes / sync / transfer / trash）
src/view.rs      纯 view(s, cx) -> El，浮层（回收站确认、URI、删凭据）
src/ui/mod.rs    共享绘制：外壳、卡片、按钮、输入框、浮层与字号
src/ui/codes/    验证码列表、添加/编辑、回收站、底部导航（list / add / trash / nav）
src/ui/settings/ 设置页与它的子页：设置、云同步、账号转移、导入、关于（page / cloud / backup / transfer / about）
src/ui/session.rs 首次运行开始页与打开门禁页
src/ui/scan.rs   共享扫码屏：实时预览 + 自动解码（添加账号 / Google 转移 / 本应用转移共用）
src/ui/icons.rs  矢量图标；只含图标的控件在调用处补 label
src/model/<area>.rs 状态与纯逻辑：state / types / gate / vault / sync / scan / transfer / prefs
src/cloud/       D1 行映射、凭据文件加解密、token 导入、一轮同步、错误分类
src/prefs.rs     非敏感设置（prefs.json）：锁定（移动端有平台门禁时固定「立即」，设置页隐藏）/语言/外观/设备 ID/栏位几何与手机安全区留白
src/keystore.rs  vault_key 的唯一持久位置：平台系统钥匙串（可注入测试实现）
src/gate.rs      打开门禁：只有平台验证（Linux=polkit(pkexec)，macOS/iOS=LocalAuthentication，Windows=Windows Hello；Android 走 Rune 的 Tx::request_user_presence），没有应用 PIN
src/diag.rs      当前 256 KiB、超限轮转的诊断日志，导入/同步/转移码/写入失败留痕
src/theme.rs     双主题与 rune-kit 调色
src/i18n.rs      九种语言的 UI 文案查找 + 系统语言探测（EN/ZH 人工校对；其余七表在 i18n_tables.rs，键集必须与 EN 完全一致）
src/i18n_tables.rs 德/希/西/法/意/印地/繁中校对文案表（守卫禁止空表/缺键；查找仍保留英文兜底）
src/camera.rs    摄像头采集：桌面走 nokhwa 原生后端、iOS 走 AVFoundation 桥，帧转 RGBA；spawn 抓帧线程
src/screen.rs    桌面自动截图：Linux XDG portal、macOS screencapture、Windows PowerShell；移动端桩实现
src/android_jni.rs Android 入口：JNI_OnLoad 把 JavaVM / Application 交给 Rune 与 ndk-context（审计过的 unsafe）
src/ios_host.rs  iOS 入口：scene 生命周期的 UIKit 外壳，经 rune::ios::view_app 挂载视图（审计过的 unsafe）

android/         AndroidManifest.xml（cdylib 构建）
scripts/         启动 / 构建 / 安装 / 重置脚本（.sh / .command / .cmd / .ps1）
crates/totp      RFC 6238 + otpauth URI
crates/qrimg     QR 解码（decode_bytes 图片 / decode_rgba 摄像头帧）
crates/vault     v2 文件 + 明文账号转移格式
crates/sync      纯逻辑：HLC、merge、outbox、游标、故障注入（无 IO）
crates/d1        D1 REST 客户端（SQL 常量、参数化、白名单 id、退避）
```

分层铁律：`sync` 不知道 HTTP，`d1` 不知道合并规则；只通过 `SyncTransport` 交互。`view` 不做 IO、不持锁、不打印；所有动作在 handler / `poll` 中。场景与测试全部 headless。

`unsafe` 在整个 crate 被禁止，只有五处审计过的岛屿 `#[allow(unsafe_code)]`：`android_jni`、`ios_host`、`camera` 的 iOS AVFoundation 桥、`gate` 的 LocalAuthentication 与 Windows COM 初始化。

## 数据流

打开 → 门禁验证：启动时在门禁工作线程探测本机是否有平台验证，结果经 `Latest` + `poll` 落回；结果是 `rune::UserPresenceResult` 而不是 bool——`Unavailable`/`NotEnrolled` 表示本机没有门禁，`LockedOut`/`Failed` 表示有门禁但拒绝并失败关闭。有验证时每次冷启动/闲置解锁都调用 `gate::platform_verify`（Windows Hello / Touch ID / pkexec；Android 交给 Rune 的 `Tx::request_user_presence`），每次 prompt 带一个 generation，锁库后旧结论一律丢弃；验证通过后才 `key_store.load(vault_id)` 从系统钥匙串取 `vault_key`；没有验证时直接读取，并在开始页说明这是钥匙串的静态保护。平台验证不改变钥匙串的加密，真正把 key 绑到验证上的实现尚未接入。随后 `Vault::unlock_with_key` 验头/验外层 AEAD/逐条验 AEAD → `Entry`（明文只在解锁期间驻留内存）。首次运行先随机生成 `vault_key` 写入系统钥匙串并建库（有平台验证时先验证一次）；文件、云端 `meta` 与账号转移码里都不存在口令、口令 KDF 或应用 PIN。
编辑 → entry.dirty=true → `persist()` 用 `vault.encrypt()` 生成新的 per-record nonce/ct 与 HLC（载荷密钥编译在应用内，任何安装都能解，换设备只填 token 即可同步）→ 临时文件 + fsync + rename。
同步 → `local_rows` 复用本地 ciphertext → `sync_round` pull/merge/push → `sync_once` 把胜出行写回 Entry。整轮在 `rune::Latest` 工作线程上跑，`poll` 里落回状态；阶段通过 `cloud::Progress` 的原子发布给 UI，收尾写一行带分阶段耗时的 `diag::info`。
账号转移 → 两条明文分支：本应用格式 `vault::transfer`（每码 ≤8 个完整 `PlainRecord`，JSON/base64url，单张即可导入）与 Google 兼容 `totp::build_migration_export`（`otpauth-migration`，每码 ≤10 个账号）→ 二维码逐张手动翻页，**不写任何文件、不加密**。添加账号页的扫码/图片/截图入口自动区分两种转移码与单个 `otpauth://` URI。

另一条独立路径是 Google 转移码导入（与本应用的账号转移码不同）：扫码屏解码 → `totp::parse_migration_uri`（手写 protobuf wire reader，base64url/标准 base64 都接受）→ `State.google_import` 预览（逐条统计 HOTP / MD5 / 无效 / 重复）→ 用户确认 → `import_google_accounts` 按秘密去重写入 `vault` → `persist`。解析与预览都在 UI 线程、无文件 IO；预览态的明文种子在锁定与离开页面时清空。

三处二维码入口共用 `Screen::Scan`：`ScanTarget` 决定命中文本走哪条严格解析器，`ScanPhase` 驱动 UI 状态。桌面端添加账号页另有「从屏幕截图识别」：`request_screen_scan` 一次点按启动全自动流程，先用可见窗口截一张（二维码常在窗口旁边），`decode_screen_bytes` 找不到时才把状态切到 `ScanPhase::Retrying`、最小化窗口再截一张（窗口仍在任务栏，结束后恢复），结果经 `AppHandle::update` 回到 UI 线程、走 `apply_add_qr`（单账号 URI、本应用转移码或 Google 转移码）；移动端 `screen::supported()` 为 false，入口不渲染；添加账号页的「从剪贴板图片识别」在 `s.mobile` 下同样不渲染，只留系统图片选择器。`camera` 模块按 target 分后端（Linux V4L2 / Windows MSMF / macOS AVFoundation 走 nokhwa，iOS 走 AVFoundation 的 objc2 桥，Android 的实时摄像头待接、使用图片路径），帧数据是 straight-alpha RGBA8，同时喂给 `Pixels`（预览）与 `decode_rgba`（识别）。采集在专用线程，停止用 `Arc<AtomicBool>`；结果经 `Arc<Latest<Result<String, Error>>>` 落到 `poll`，与导入/同步同一范式。

## 后台任务

导入、同步、摄像头采集都不在 UI 线程执行：`Latest<T>` 负责"最新一次请求获胜"，结果只会从 `poll` 落到状态（`take_import_result` / `take_sync_result` / `take_scan_result`），因此 `view` 与 `poll`都不做网络与文件 IO。摄像头抓帧循环的生命周期由 `Arc<AtomicBool>` 控制，离开扫码屏 / 锁定 / 关窗都会置位释放设备。运行中的阶段用 `cloud::Progress`（几个原子 + 仅工作线程写的阶段轨迹）对外发布，UI 每个 1 s 心跳读一次，不额外唤醒、不持锁。同步期间用户仍可编辑：结果落地时若 `edit_seq` 变了，就逐条合并而不是整体替换，本地改动留给下一轮 push。

自动同步的触发点全部只"起一个工作线程"，判断都在 `State` 里：`adopt_vault`（建库与门禁解锁共用）在打开有凭据的库时置 `unlock_sync`，由 `tick` 消费并调用 `request_sync`；窗口获焦走 `App::on_focus` → `resume_gate_unlock`（移动端生物门禁在后台锁库后回前台自动再验证一次）与 `sync_after_focus`。两者共用 `sync_allowed()` 闸门（有库、有凭据、无在飞任务、距上次成功至少 30 s），所以反复切窗口不会变成请求循环，没有凭据的纯本地库一条请求都不发。一次在传输层失败的轮次（`cloud.offline`）不会被丢下：`take_sync_result` 按 2 / 5 / 15 / 30 s 退避把下一次排进 `tick`，成功或用户动作重置这条 streak；需要用户处理的拒绝（token、别的库、额度）不排重试。传输层自身在复用连接已被对端关闭时（ENOTCONN / EPIPE / ECONNRESET / 提前 EOF）换一条新连接重发一次，因为 D1 的调用都是带 body 的 POST，ureq 自带的 recycled-connection 重试不覆盖它们。

## 一致性取舍

REST 直连没有跨请求事务，D1 单库单线程且条件写 `>=` 提供 CAS；因此重跑即收敛，不依赖事务。每条记录的身份就是账号密钥的稳定摘要（`account_key`），没有独立 id：两台设备录入同一个密钥得到同一条记录。每轮**先整库拉取、合并，再推送**，避免旧设备在读到墓碑前先把旧行写回云端。编辑和软删除按记录的最后修改时间（HLC 全序）双向覆盖；时间大者胜，时间相同不做操作。

数据库 schema 不提供就地迁移：`meta.schema_ver` 与当前版本不一致时客户端直接拒绝同步，由用户删库重建。删除有三态（`state`）：0 正常、1 回收站、2 彻底删除。软删除保留载荷 90 天；这 90 天里名称、服务商和 secret 加密后随行上云，其他设备才能展示并恢复，到期后任何一次同步或解锁都会清空 `nonce/ct`、转为永久墓碑，但**不修改 HLC**——到期是时间函数，不是一次新的用户编辑，否则会压过窗口内最后一天在离线设备上做的恢复。用户主动彻底删除则生成新 HLC、立即清空载荷，并把 `state=2` 推到云端。云端是同一个 `account_key` 的条件 upsert，空 `nonce/ct` 会覆盖旧载荷，只留下无载荷墓碑；离网设备下一轮先拉后推，读到墓碑后丢弃旧副本（除非用户显式重新添加）。彻底删除的记录不再出现在回收站、账号列表、账号转移码和 Google 导出里；本地只保留一条无载荷的 `key/state/HLC` marker，用于压制旧副本、保留 HLC 水位并支持显式重新添加。

墓碑永久保留，绝不物理删除：一旦云端忘了某个 key，离线一年以上的设备或旧的云端副本仍能把旧行重新 INSERT 回来。合并时墓碑优先于“时间更新但从未见过墓碑”的旧副本；只有 `max_seen_hlc` 已覆盖墓碑，或用户显式重新添加（`force`，一次性本地标记）时，较新的行才可以复活它。
