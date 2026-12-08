# TOTP Vault 的 Windows 启动器：默认增量构建后直接开窗。
# 入口是 scripts/视窗-启动.cmd（双击即可），也可以直接：
#   powershell -NoProfile -ExecutionPolicy Bypass -File windows-launch.ps1
#
# 参数与 scripts/乌班图-启动.sh 保持一致：
#   （无开关）      增量构建后打开窗口
#   --check         只跑门禁：cargo check --all-targets + cargo test --workspace
#   --quick         不构建，直接跑现有二进制
#   --build-only    只构建，不开窗
#   --release       构建 release 版
#   --help          显示本帮助
# 其余参数原样交给应用（--scene / --snap / --tree / --script / --frames /
# --scale / --settle …）。
#
# Windows 会锁住正在运行的 exe，cargo 重新链接时会以 Access is denied 失败，
# 所以默认模式先关掉旧窗口再构建；--quick 不构建，不受影响。

$ErrorActionPreference = 'Stop'

# PowerShell 默认按控制台代码页输出，中文会变成乱码；这里把输出改成 UTF-8。
try { [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false } catch { }

function Say([string]$text) {
    Write-Host ''
    Write-Host "==> $text" -ForegroundColor Cyan
}

function Die([string]$text) {
    Write-Host ''
    Write-Host "错误: $text" -ForegroundColor Red
    exit 1
}

function Show-Usage {
    Write-Host '用法: scripts\视窗-启动.cmd [开关] [传给应用的参数]'
    Write-Host ''
    Write-Host '  （无开关）       增量构建后打开窗口'
    Write-Host '  -c, --check     只跑门禁：cargo check --all-targets + cargo test --workspace'
    Write-Host '  -q, --quick     跳过构建，直接跑现有二进制'
    Write-Host '  -b, --build-only 只构建，不开窗'
    Write-Host '  -r, --release   构建 release 版'
    Write-Host '  -h, --help      显示本帮助'
    Write-Host ''
    Write-Host '其余参数原样交给应用，例如：'
    Write-Host '  scripts\视窗-启动.cmd --scene codes --snap codes.png --settle --scale 2'
    Write-Host '  scripts\视窗-启动.cmd --list-scenes'
    Write-Host '  scripts\视窗-启动.cmd --tree tree.json --scene codes --settle'
}

# 构建只转发编译进度与错误：Rune 依赖的 warning 有上百行，会把真正要看的两行埋掉。
# 全部输出同时写进临时日志，失败时从第一条 error 起原样打出来。
function Invoke-CargoBuild([string[]]$buildArgs) {
    $log = [System.IO.Path]::GetTempFileName()
    try {
        $line = 'cargo build ' + ($buildArgs -join ' ')
        # 交给 cmd 合并 stdout/stderr：PowerShell 会把原生命令的 stderr 当成错误记录。
        & cmd.exe /c "$line 2>&1" | Tee-Object -FilePath $log | Where-Object {
            $_ -match '^\s*(Compiling|Finished)|^error'
        } | Write-Host
        $code = $LASTEXITCODE

        if ($code -ne 0) {
            $all = @(Get-Content -LiteralPath $log)
            $start = -1
            for ($i = 0; $i -lt $all.Count; $i++) {
                if ($all[$i] -match '^error') { $start = $i; break }
            }
            if ($start -ge 0) {
                $all[$start..($all.Count - 1)] | Write-Host
            }
            elseif ($all.Count -gt 0) {
                $all | Select-Object -Last 80 | Write-Host
            }
        }
        return $code
    }
    finally {
        Remove-Item -LiteralPath $log -ErrorAction SilentlyContinue
    }
}

# 没有 param 块：$args 拿到的是原样参数，--scene 之类不会被当成 PowerShell 开关。
$mode = 'run'
$profileName = 'debug'
$appArgs = New-Object 'System.Collections.Generic.List[string]'
foreach ($a in $args) {
    if ($a -eq '-h' -or $a -eq '--help') { $mode = 'help' }
    elseif ($a -eq '-c' -or $a -eq '--check') { $mode = 'check' }
    elseif ($a -eq '-q' -or $a -eq '--quick') { $mode = 'quick' }
    elseif ($a -eq '-b' -or $a -eq '--build-only') { $mode = 'build-only' }
    elseif ($a -eq '-r' -or $a -eq '--release') { $profileName = 'release' }
    else { $appArgs.Add([string]$a) }
}

if ($mode -eq 'help') {
    Show-Usage
    exit 0
}

# ---- 前置检查 ----
$root = Split-Path -Parent $PSScriptRoot
if (-not (Test-Path (Join-Path $root 'Cargo.toml'))) {
    Die "脚本的上一级目录不是 totp-vault 项目根目录：$PSScriptRoot"
}
Set-Location $root

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Die '未找到 cargo，请先安装 Rust 工具链：https://rustup.rs'
}

# Rune 是 Cargo.toml 里的路径依赖（同级 ../rune），没有要拉取的 rev。
$targetDir = Join-Path $root 'target'
if ($env:CARGO_TARGET_DIR) { $targetDir = $env:CARGO_TARGET_DIR }
$bin = Join-Path $targetDir (Join-Path $profileName 'totp-vault.exe')

# ---- 门禁 ----
if ($mode -eq 'check') {
    Say '1/2 编译检查（cargo check --all-targets）'
    & cargo check --all-targets
    if ($LASTEXITCODE -ne 0) { Die '编译检查有失败项，见上面的输出。' }

    Say '2/2 单元与 UI 测试（cargo test --workspace）'
    & cargo test --workspace
    if ($LASTEXITCODE -ne 0) { Die '测试有失败项，见上面的输出。' }

    Say '门禁全绿'
    exit 0
}

# ---- 窗口进程 ----
# 应用自己保证单实例：第二次启动只会把已有窗口带到前台，所以重建必须先关旧的。
function Stop-RunningApp {
    $procs = Get-Process -Name 'totp-vault' -ErrorAction SilentlyContinue
    if (-not $procs) { return }

    Say '关闭正在运行的旧窗口'
    $procs | Stop-Process -Force -ErrorAction SilentlyContinue
    # 等句柄真正释放，否则紧接着的链接仍然会 Access is denied。
    $deadline = (Get-Date).AddSeconds(5)
    while ((Get-Process -Name 'totp-vault' -ErrorAction SilentlyContinue) -and ((Get-Date) -lt $deadline)) {
        Start-Sleep -Milliseconds 100
    }
}

# ---- 构建 ----
if ($mode -eq 'quick') {
    if (-not (Test-Path $bin)) {
        Die "没有可执行的 $bin；先跑一次不带 --quick 的启动。"
    }
}
else {
    Stop-RunningApp

    Say "构建（$profileName）"
    $buildArgs = @()
    if ($profileName -eq 'release') { $buildArgs = @('--release') }
    $code = Invoke-CargoBuild $buildArgs
    if ($code -ne 0) {
        Write-Host ''
        Write-Host '构建失败，先修上面的错误。' -ForegroundColor Red
        Write-Host '若报错是找不到 link.exe 或 Visual Studio：安装 Visual Studio Build Tools 的「使用 C++ 的桌面开发」组件。'
        exit 1
    }

    if ($mode -eq 'build-only') {
        if (-not (Test-Path $bin)) { Die "没有找到构建产物：$bin" }
        Say "只构建完成：$bin"
        exit 0
    }
}

# ---- 启动 ----
if (-not (Test-Path $bin)) { Die "没有找到二进制：$bin" }

# 带 --snap / --tree … 是离屏运行，不弹窗，也不用提示“关闭窗口”。
$headless = $false
foreach ($a in $appArgs) {
    if ($a -match '^--(snap|tree|script|list-scenes|html|video)') { $headless = $true }
}
if (-not $headless) { Say '启动应用（关闭窗口即可退出）' }

& $bin @($appArgs.ToArray())
exit $LASTEXITCODE
