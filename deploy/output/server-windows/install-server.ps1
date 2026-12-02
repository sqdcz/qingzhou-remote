#!/usr/bin/env bash
# 轻舟远程 · 服务端离线安装（Windows，用 PowerShell 运行）
#
#   .\install-server.ps1                # 装到 C:\qingzhou，注册为开机自启服务
#   .\install-server.ps1 -Port 21116    # 改端口
#
# 做的事：建目录 → 拷二进制 → 写配置 → 注册 Windows 服务 → 放行防火墙 → 启动自检

param(
    [string]$InstallDir = "C:\qingzhou",
    [int]$SignalPort = 21116,
    [int]$RelayPort = 21117,
    [int]$ApiPort = 8080,
    [string]$Secret = "",
    [string]$AdminToken = ""
)

$ErrorActionPreference = "Stop"

function Fail($msg) { Write-Host "错误：$msg" -ForegroundColor Red; exit 1 }

# 必须管理员
$isAdmin = ([Security.Principal.WindowsPrincipal] `
    [Security.Principal.WindowsIdentity]::GetCurrent()
).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) { Fail "请右键 PowerShell → 以管理员身份运行" }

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

# 配置写成 .cmd 包装（Windows 服务没法直接读 env 文件，用包装脚本最稳）
$launcher = @"
@echo off
set QZOJ_LISTEN=0.0.0.0
set QZOJ_PUBLIC=$publicHost
set QZOJ_SIGNAL_PORT=$SignalPort
set QZOJ_RELAY_PORT=$RelayPort
set QZOJ_DATA_PORT=21118
set QZOJ_API_PORT=$ApiPort
set QZOJ_SECRET=$Secret
set QZOJ_ADMIN_TOKEN=$AdminToken
set QZOJ_DB=$InstallDir\data\qzoj.db
set QZOJ_LOG=$InstallDir\data\server.log
"$InstallDir\qzoj-server.exe" all
"@
$launcherPath = Join-Path $InstallDir "run.cmd"
Set-Content -Path $launcherPath -Value $launcher -Encoding ASCII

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

# 防火墙
foreach ($p in @($SignalPort, $RelayPort, $ApiPort)) {
    if (-not (Get-NetFirewallRule -DisplayName "轻舟远程 TCP $p" -ErrorAction SilentlyContinue)) {
        New-NetFirewallRule -DisplayName "轻舟远程 TCP $p" -Direction Inbound `
            -Protocol TCP -LocalPort $p -Action Allow | Out-Null
    }
}

Start-Service "qingzhou-server"
Start-Sleep -Seconds 2

$svc = Get-Service "qingzhou-server"
if ($svc.Status -ne "Running") {
    Write-Host "服务未启动，查看 $InstallDir\data\server.log" -ForegroundColor Red
    exit 1
}

Write-Host ""
Write-Host "================ 部署完成 ================" -ForegroundColor Green
Write-Host "管理后台：http://${publicHost}:$ApiPort"
Write-Host "登录令牌：$AdminToken"
Write-Host ""
Write-Host "客户端填的地址：$publicHost  （设置 → 连接 → 服务器地址）"
Write-Host ""
Write-Host "常用命令："
Write-Host "  Get-Service qingzhou-server"
Write-Host "  Restart-Service qingzhou-server"
Write-Host "  Get-Content '$InstallDir\data\server.log' -Wait"
Write-Host "=========================================="
