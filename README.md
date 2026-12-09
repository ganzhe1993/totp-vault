# TOTP Vault

离线优先的 TOTP 验证器，用 Rust 编写，界面基于 Rune UI 框架由 GPU 直接渲染，桌面和手机共用一套视图。界面按手机 App 设计：窗口固定 390 点宽，桌面端运行时也保持手机大小（高度可拉伸），不做宽屏重排。密钥只在本机加密保存；可选把自己的 Cloudflare D1 当作同步后端，多台设备共用一个密码库。

## 界面

截图来自 Windows 版（390 点宽的手机布局，深色主题）。

| 验证码 | 添加账号 | 系统验证 |
|:---:|:---:|:---:|
| ![验证码列表](docs/screenshots/codes.png) | ![添加账号](docs/screenshots/add.png) | ![系统验证](docs/screenshots/unlock.png) |

| 云端同步 | 设置 | 关于 |
|:---:|:---:|:---:|
| ![云端同步](docs/screenshots/cloud-sync.png) | ![设置](docs/screenshots/settings.png) | ![关于](docs/screenshots/about.png) |

## 功能

- **原生启动**：没有 WebView、JS 引擎和前端资源要加载，Windows 上实测从双击到窗口出现约 0.1 秒（热启动约 0.03 秒），其它平台走同一套原生渲染路径，比 Electron 这类网页前端壳快一个数量级。
- **Cloudflare D1 多端同步**：填一个 API token 即可，自动发现账户、缺库自动建、逐条加密同步；换设备只填 token 就能取回全部账号。同步在后台执行并显示进度，打开密码库和窗口重新获得焦点时自动同步（至少隔 30 秒），也能随时手动同步。D1 里只有密文，记录密钥内置在应用里，只防随手浏览。
- **系统验证，没有应用口令**：密钥交给系统钥匙串；设备有 Windows Hello、Touch ID / Face ID、polkit 或 Android 锁屏就每次打开都验证，自动锁定默认 5 分钟，手机上离开即锁。
- **验证码管理**：倒计时环、点击复制（15 秒后清空剪贴板）、搜索、编辑、90 天回收站、彻底删除后无法复活。
- **导入导出**：摄像头实时扫码、桌面截图 / 剪贴板 / 图片识别、`otpauth://` URI、Google 转移码批量导入；也能生成转移码给其他验证器。
- **九种语言**：English、简体中文、繁體中文、Deutsch、Ελληνικά、Español、Français、Italiano、हिन्दी；浅色 / 深色 / 跟随系统。
- **五个平台**：Windows、macOS、Linux、iOS、Android，同一份 Rust 代码、原生窗口，不套 WebView。

构建与打包脚本在 `scripts/`，模块划分见 [`ARCHITECTURE.md`](ARCHITECTURE.md)。
