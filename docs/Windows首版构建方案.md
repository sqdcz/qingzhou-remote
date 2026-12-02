# Windows 首版构建与验证方案

> 本文档给出可执行路径，而非概念描述。所有命令均在构建机执行，
> 交付物为可直接分发的安装包与"体积 / 启动 / 内存"实测数据。

---

## 1. 构建路线

Windows 客户端的编译需要 Windows SDK 与 MSVC 工具链，**无法在 Linux 沙箱内完成交叉编译**（Vcpkg + MSVC 依赖链）。
因此分两步：

| 阶段 | 环境 | 产物 |
|---|---|---|
| 服务端 | 已在 Linux 完成 | hbbs / hbbr 可执行文件 |
| 客户端 | Windows 构建机（Windows 10/11 + VS 2022 + Rust + Flutter） | `remote-desktop.exe` 与安装包 |

## 2. 构建机准备

```powershell
# 1. 安装 Visual Studio 2022 Build Tools，勾选：
#    - Desktop development with C++
#    - Windows 10/11 SDK

# 2. 安装 Rust（MSVC 工具链）
winget install Rustlang.Rustup
rustup default stable-x86_64-pc-windows-msvc

# 3. 安装 Flutter（客户端 UI 层）
winget install Google.Flutter

# 4. 安装 Vcpkg（依赖 libvpx / libyuv / opus 等）
git clone https://github.com/microsoft/vcpkg C:\vcpkg
C:\vcpkg\bootstrap-vcpkg.bat
C:\vcpkg\vcpkg install libvpx:x64-windows-static libyuv:x64-windows-static opus:x64-windows-static aom:x64-windows-static
```

## 3. 构建命令

```powershell
git clone --recursive <本仓库地址> remote-desktop
cd remote-desktop\client

# 指定自建服务器地址与公钥，编译期烧入（避免用户手填）
$env:RENDEZVOUS_SERVER="relay.example.com"
$env:RS_PUB_KEY="<你的公钥>"

cargo build --release --features "flutter,hwcodec"
```

## 4. 体积与启动指标测量

不测就没有优化依据。以下三条命令分别测安装包、解压体积、冷启动耗时。

```powershell
# 安装包体积
Get-Item .\target\release\bundle\msi\*.msi | Select-Object Name, @{n='MB';e={[math]::Round($_.Length/1MB,2)}}

# 可执行文件体积
Get-Item .\target\release\remote-desktop.exe | Select-Object @{n='MB';e={[math]::Round($_.Length/1MB,2)}}

# 冷启动耗时（连续 5 次，取中位数）
1..5 | ForEach-Object {
  $sw = [System.Diagnostics.Stopwatch]::StartNew()
  $p = Start-Process .\target\release\remote-desktop.exe -PassThru
  while ($p.MainWindowHandle -eq 0) { Start-Sleep -Milliseconds 20 }
  $sw.Stop()
  "$($sw.ElapsedMilliseconds) ms"
  $p.Kill()
}

# 空闲内存
Get-Process remote-desktop | Select-Object @{n='WorkingSetMB';e={[math]::Round($_.WorkingSet64/1MB,1)}}
```

## 5. 建议的优化手段（按性价比排序）

| 手段 | 预期收益 | 代价 |
|---|---|---|
| 仅保留 Windows 目标，去掉 Linux/Android 依赖特性 | 二进制减小 15–25% | 无 |
| 关闭未使用的编解码器（如 AV1、H.265） | 减小 10–20% | 兼容性略降 |
| 开启 LTO 与 `strip` | 减小 10–15% | 编译变慢 |
| 延迟加载非必需模块（如文件传输、端口映射） | 启动更快 | 代码改动 |
| 用系统 WebView2 而非打包浏览器内核 | 安装包减小 60 MB 以上 | 需 Win10+ 自带 WebView2 |

Cargo 配置示例：

```toml
[profile.release]
lto = "thin"
codegen-units = 1
panic = "abort"
strip = "symbols"
opt-level = "s"
```

## 6. 内测发布检查单

- [ ] 安装包数字签名（避免 SmartScreen 拦截）
- [ ] 首次启动引导：屏幕录制 / 辅助功能 / 防火墙授权
- [ ] 关闭与开启隐私黑屏各测一次
- [ ] 在 4 类网络下各连一次：家庭宽带、手机热点、公司内网、公司 VPN
- [ ] 记录每次的连接路径（P2P / 中继）与首次画面出现耗时
- [ ] 中继模式下的实际码率与流量消耗（对照 relay-meter 的估算）
- [ ] 卸载后残留检查（注册表、服务、计划任务）
