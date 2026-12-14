# 轻舟远程 · 服务端离线安装（Windows，用 PowerShell 运行）
#
#   .\install-server.ps1                # 装到 C:\qingzhou，注册为开机自启服务
#   .\install-server.ps1 -NoService -SignalPort 32116  # 生成 run.cmd，供前台启动
#
# 做的事：建目录 → 拷二进制 → 写配置 → 按需注册与启动 Windows 服务

[CmdletBinding()]
param(
    [string]$InstallDir = "C:\qingzhou",
    [Alias("Port")] [ValidateRange(1, 65535)] [int]$SignalPort = 21116,
    [ValidateRange(1, 65535)] [int]$RelayPort = 21117,
    [ValidateRange(1, 65535)] [int]$ApiPort = 8080,
    [string]$Secret = "",
    [string]$AdminToken = "",
    [switch]$NoService,
    [switch]$OpenFirewall
)

$ErrorActionPreference = "Stop"

function Fail($msg) { Write-Host "错误：$msg" -ForegroundColor Red; exit 1 }

if (@(($SignalPort, $RelayPort, $ApiPort) | Select-Object -Unique).Count -ne 3) {
    Fail "信令、中继和管理后台的 TCP 端口必须各不相同"
}
if ($NoService -and $OpenFirewall) { Fail "-NoService 不能和 -OpenFirewall 一起使用" }

if (-not $NoService) {
    $isAdmin = ([Security.Principal.WindowsPrincipal] `
        [Security.Principal.WindowsIdentity]::GetCurrent()
    ).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    if (-not $isAdmin) { Fail "请以管理员身份运行，或使用 -NoService 生成前台启动脚本" }
}

$src = Join-Path $PSScriptRoot "qzoj-server.exe"
if (-not (Test-Path $src)) { Fail "找不到 qzoj-server.exe，请和本脚本放在同一目录" }

# 随机密钥
function New-Secret {
    $bytes = New-Object byte[] 24
    [Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
    ($bytes | ForEach-Object { $_.ToString("x2") }) -join ""
}
if (-not $Secret) { $Secret = New-Secret }
if (-not $AdminToken) { $AdminToken = New-Secret }

# 对外地址：取本机默认路由的源地址
$publicHost = (Get-NetIPAddress -AddressFamily IPv4 |
    Where-Object { $_.IPAddress -notlike "127.*" -and $_.IPAddress -notlike "169.254.*" } |
    Select-Object -First 1).IPAddress
if (-not $publicHost) { $publicHost = "127.0.0.1" }

Write-Host "==> 安装目录：$InstallDir"
Write-Host "==> 对外地址：$publicHost"

# 目录
New-Item -ItemType Directory -Force -Path $InstallDir, "$InstallDir\data" | Out-Null
Copy-Item $src "$InstallDir\qzoj-server.exe" -Force

# 前台和服务使用同一个启动脚本及端口配置。
$launcher = @"
@echo off
setlocal DisableDelayedExpansion
set "QZOJ_LISTEN=0.0.0.0"
set "QZOJ_PUBLIC=$publicHost"
set "QZOJ_SIGNAL_PORT=$SignalPort"
set "QZOJ_RELAY_PORT=$RelayPort"
set "QZOJ_DATA_PORT=21118"
set "QZOJ_API_PORT=$ApiPort"
set "QZOJ_SECRET=$($Secret.Replace('%', '%%'))"
set "QZOJ_ADMIN_TOKEN=$($AdminToken.Replace('%', '%%'))"
set "QZOJ_DB=%~dp0data\qzoj.db"
set "QZOJ_LOG=%~dp0data\server.log"
"%~dp0qzoj-server.exe" all
"@
$launcherPath = Join-Path $InstallDir "run.cmd"
Set-Content -Path $launcherPath -Value $launcher -Encoding ASCII

if ($NoService) {
    Write-Host "前台启动命令：& '$launcherPath'"
    Write-Host "管理后台：http://${publicHost}:$ApiPort"
    Write-Host "登录令牌：$AdminToken"
    Write-Host "客户端填的地址：${publicHost}:$SignalPort（设置 → 连接 → 服务器地址）"
    return
}

# 注册为服务（用 sc.exe，不依赖 NSSM）
$existing = Get-Service -Name "qingzhou-server" -ErrorAction SilentlyContinue
if ($existing) {
    Write-Host "==> 已存在同名服务，先停止并删除"
    Stop-Service "qingzhou-server" -Force -ErrorAction SilentlyContinue
    sc.exe delete "qingzhou-server" | Out-Null
    Start-Sleep -Seconds 2
}
sc.exe create "qingzhou-server" binPath= "cmd.exe /c `"$launcherPath`"" start= auto DisplayName= "轻舟远程 服务端" | Out-Null
sc.exe description "qingzhou-server" "轻舟远程 信令 + 中继 + 管理后台" | Out-Null
sc.exe failure "qingzhou-server" reset= 86400 actions= restart/3000/restart/5000/restart/10000 | Out-Null

try {
    Start-Service "qingzhou-server"
} catch {
    Fail "Windows 服务启动失败：$_。日志：$InstallDir\data\server.log。也可前台执行 & '$launcherPath' 查看绑定错误。"
}
Start-Sleep -Seconds 2

$svc = Get-Service "qingzhou-server"
if ($svc.Status -ne "Running") {
    Fail "服务未启动，查看 $InstallDir\data\server.log"
}

if ($OpenFirewall) {
    foreach ($p in @($SignalPort, $RelayPort)) {
        if (-not (Get-NetFirewallRule -DisplayName "轻舟远程 TCP $p" -ErrorAction SilentlyContinue)) {
            New-NetFirewallRule -DisplayName "轻舟远程 TCP $p" -Direction Inbound `
                -Protocol TCP -LocalPort $p -Action Allow | Out-Null
        }
    }
}

Write-Host ""
Write-Host "================ 部署完成 ================" -ForegroundColor Green
Write-Host "管理后台：http://${publicHost}:$ApiPort"
Write-Host "登录令牌：$AdminToken"
Write-Host ""
Write-Host "客户端填的地址：${publicHost}:$SignalPort（设置 → 连接 → 服务器地址）"
Write-Host ""
Write-Host "常用命令："
Write-Host "  Get-Service qingzhou-server"
Write-Host "  Restart-Service qingzhou-server"
Write-Host "  Get-Content '$InstallDir\data\server.log' -Wait"
Write-Host "=========================================="
