# 轻舟远程

[官方网站](http://120.220.76.234:81/) · [软件更新与下载](http://120.220.76.234:81/#updates)

轻量、简洁、开源可自托管的远程桌面工具。目标是覆盖 Windows / macOS / Linux / Android / iOS / Web，
默认 P2P 直连，直连不通时走中继，界面保持简洁，安装包与内存占用尽量小。

首次使用可直接输入局域网主机，或导入自己的连接配置。Sunshine 提供串流主机，Moonlight 负责配对、解码和实际串流窗口。[串流使用说明](docs/Sunshine与Moonlight.md) · [节点配置和邀请](docs/节点配置格式.md)

## 当前阶段

**第一阶段：自托管 + 开源发布，暂不接入收费。**

已交付：

- [x] **服务端**：信令 + 中继 + 管理后台，x86_64 / ARM64 两种架构，systemd 一键部署
- [x] **服务端运营**：详细日志分级（运行时切换）、全站/单设备无限流量、设备详情与权益修改
- [x] **桌面客户端**：Rust + egui 原生主界面与轻舟会话。使用 Osmium 或 CrossDesk 时，Windows 按需打开应用内 WebView2 控制窗口
- [x] **安卓客户端**：Kotlin + Compose 界面，协议与网络复用 Rust 核心（JNI），三 ABI
- [x] **完整远控链路**：P2P 直连优先，打不通自动切中继（**被控端也参与配对**，跨网可连）；**假直连自动识别**（7 秒无画面即判定并切中继），全程可端到端加密
- [x] **被控端接入状态**：对方接受后到真正连上之间，首页显示「谁在接入 / 走到哪步 / 等多久」，失败明确报错，不再干转圈
- [x] **安卓触控控制**：触控板语义（移动不误触左键、点按=左键、长按=右键、双指缩放/滚动）+ 悬浮控制板（左/右/中键、滚轮）；画面 FILL/FIT 可切，消除竖屏黑边；真画面到达才报连接成功
- [x] **文件传输**：桌面 ↔ 安卓双向分片传输，显示传输进度。断线后需重新发送。
- [x] **系统托盘**：自有 Win32 消息窗口，菜单同步返回，退出必摘图标，点击必亮窗口
- [x] **客户端锁定**：与 UU 远程对齐的「总开关 + 子项」结构，无密码先引导设密码
- [x] **开机自启**：Windows 注册表 Run 键 / Linux XDG Autostart / Android BOOT_COMPLETED，静默进托盘
- [x] **无线副屏**：框选一块屏幕区域作为独立屏投送，触控可回操作，无需驱动
- [x] **远程终端**：会话工具栏一键打开对方 shell（PTY/ConPTY），窗口尺寸实时同步
- [x] **端口转发**：把对方机器上的服务搬到本机 127.0.0.1，一条连接一个通道
- [x] **网页被控**：浏览器打开 `/web`，用 `getDisplayMedia` 共享屏幕，无需装客户端
- [x] **服务端限速与白名单**：按设备限速、后台访问白名单，回环地址永久放行
- [x] **安卓收到文件存系统「下载」**：Android 10+ 走 MediaStore，低版本写公共目录
- [x] **回归测试**：单元 20 项（native）+ 5 项（android-core）+ 9 项（服务端）+ 托盘护栏 17 项 + 确认框护栏 15 项 + Android 校验 42 项 + 服务端管理 19 项 + 端到端 3 场景 + 工具链路 14 项 + **跨网中继 12 项** + 网页被控 16 项 + 健壮性 11 项

当前客户端支持画面、键鼠和文件传输；尚未实现麦克风转发或远端系统声音播放。

各平台交付件见 [deploy/output/](deploy/output/)：

| Release 附件 | 平台 | 说明 |
|---|---|---|
| `QingzhouRemote-Setup-1.0.0.exe` | Windows | 安装向导，带图标，免管理员 |
| `QingzhouRemote-Portable-1.0.0.exe` | Windows | 免安装单文件 |
| `QingzhouRemote-Android-1.0.0.apk` | Android 8.0+ | 手机/平板主控端 |
| `QingzhouRemote-Server-Linux-x64.zip` | Linux x86_64 | 含一键部署脚本 |
| `QingzhouRemote-Server-Linux-arm64.zip` | Linux ARM64 | 树莓派/鲲鹏/倚天 |
| `QingzhouRemote-Server-Windows.zip` | Windows | 服务端 + PowerShell 脚本 |

下载：[最新 Release](https://github.com/sqdcz/qingzhou-remote/releases/latest)。

正式版和预览版也可从[官网更新中心](http://120.220.76.234:81/#updates)下载。新客户端首次启动默认使用官方信令 `xn--eprp19h.xn--0iv.gay:21116`，已有显式配置继续保留。节点设置可恢复官方服务器，局域网可直接使用已发现设备或手工地址。管理员发布新版本或升级 Linux 服务端见[软件更新](docs/软件更新.md)。
附件名用英文是因为 GitHub 会把中文转义成 `-`，看不出是什么；仓库内文档与界面仍是中文。

上手看这三份：
[怎么安装](deploy/output/怎么安装.md) ·
[安卓怎么装](deploy/output/安卓怎么装.md) ·
[服务端怎么部署](deploy/output/服务端怎么部署.md)

无线副屏：[无线副屏怎么用](deploy/output/无线副屏怎么用.md)

远程终端与端口转发：[会话里的两个工具](docs/远程终端与端口转发.md)

技术细节与踩坑记录见 [docs/本机验证记录.md](docs/本机验证记录.md)。当前局域网体验重点及尚待交付的能力见 [局域网体验与后续方向](docs/局域网体验与后续方向.md)。

## 浏览器体验预览

`/viewer` 是网页主控，可以在被控端确认后查看 Windows 或 Linux 画面。`/web` 是浏览器屏幕共享入口，Chrome / Edge 扩展可打开它。网页共享由被控方主动选择范围，只发送获准共享的画面。安装说明、边界和验收流程见[浏览器主控与共享](docs/浏览器主控.md)。

## 客户端节点与 beta.5 验收

Windows 和 Android 设置可使用轻舟官方信令 `120.220.76.234:29964`，也可保存自托管轻舟地址。RustDesk 使用独立协议。已安装官方 RustDesk 的设备可在轻舟设置中填写对方的 RustDesk 数字 ID，由系统启动 RustDesk 进行认证和连接。留空则只打开 RustDesk。Windows 双引擎便携包可并排放置官方 RustDesk 1.5.3，只有用户主动选择 RustDesk 时才调用，便携引擎按上游 SHA-256 核对。轻舟不会传递自己的临时密码。网页主控提供 RustDesk 官方网页客户端入口。目标设备需要运行相应协议的客户端。 [RustDesk 客户端与自托管配置](https://rustdesk.com/docs/en/self-host/client-configuration/)

升级 Windows 客户端时，先从托盘选择「退出」。旧进程仍在运行时，重复双击可能只唤醒旧进程。Android 预览包在桌面显示为「轻舟远程预览版」。两端均可在设置的关于页核对版本。

beta.5 验收分别覆盖真实 Windows 通知区回调、加密首帧与认证拒绝、缩放坐标映射和 Android 解码队列。局域网 IPv4、原生 IPv6 和 UPnP 的候选可按发现进度参与直连；UDP STUN 观察值只用作诊断。打洞成功率和游戏端到端输入延迟需要在相同网络和设备上实测。

## 架构

```text
                    ┌──────────────────┐
   桌面客户端 ───────│  信令服务 :21116  │─────── 安卓客户端
   (Rust + egui)    │  撮合 / 在线状态   │        (Kotlin + JNI)
        │           └──────────────────┘                │
        │                    │                          │
        │                    ▼                          │
        │           ┌──────────────────┐                │
        │           │  中继服务 :21117  │                │
        │           └──────────────────┘                │
        │                    │                          │
        └──────── P2P 直连 :21118（优先）────────────────┘
```

协议定义在 [shared/](shared/)（`qzoj-proto`），桌面端与安卓端共用同一份：
帧格式、消息类型、密码摘要、端到端加密密钥派生。

安卓端不把 egui 移植过去，而是让 Kotlin 做 UI、Rust 做协议与网络：
两者的输入模型（触摸手势 vs 鼠标键盘）差别太大，硬合只会两边都别扭。

## 许可证

本项目以 **AGPL-3.0** 发布，见 [LICENSE](LICENSE)。

本项目在协议与部分服务端实现上参考并基于以下开源项目：

- [RustDesk](https://github.com/rustdesk/rustdesk)（AGPL-3.0）— 信令协议、服务端架构
- [WebRTC](https://webrtc.googlesource.com/src)（BSD-3-Clause）— 传输层
- [frp](https://github.com/fatedier/frp)（Apache-2.0）— 隧道实现参考

根据 AGPL-3.0，修改后的服务端若以网络服务形式提供给用户，必须向用户提供对应源码。
本项目所有改动均在 [server/](server/) 目录下公开，构建脚本见 [scripts/](scripts/)。

## 客户端

**原生程序，不是网页套壳。** 界面用 Rust + [egui](https://github.com/emilk/egui) 自己画，
没有 WebView、没有浏览器内核、没有 HTML/CSS。

```bash
scripts/build.sh --run    # 编译并启动
scripts/native-smoke.sh   # 冒烟测试：起虚拟显示、逐页截图、检查崩溃
```

| 指标 | 实测（Ubuntu + 软件渲染，无 GPU） |
|---|---|
| 二进制 | **4.8 MB** |
| 冷启动到首帧 | **58 ms** |
| 常驻内存 | 150 MB，其中 137 MB 是软件渲染栈（libLLVM 57 MB + 渲染缓冲 69 MB），真机 GPU 下预期 40–60 MB |

![首页浅色 · 原生运行](docs/screens/native-home-light.png)

![全部设备 · 深色](docs/screens/native-devices-dark.png)

Windows / macOS 出安装包见 [docs/原生客户端.md](docs/原生客户端.md) 第四节。
单文件二进制，打包基本就是把 exe 塞进安装器外壳。

`docs/design-ref/ui/` 是早期的 HTML 设计稿，仅作为视觉参照保留，**不是交付物**。

## 目录结构

```
client/native/ 原生客户端（Rust + egui，自绘界面）
docs/design-ref/ui/  早期 HTML 设计稿（仅视觉参照）
server/       服务端（信令 + 中继）
relay-meter/  中继流量计量与配额逻辑
deploy/       部署配置（systemd / docker）
docs/         设计与验证文档
scripts/      构建与验证脚本
  local-server.sh  启停本机 hbbs/hbbr
  start-b.sh       起被控端实例 B（独立 netns + 用户 + 显示）
  xvfb.sh          管理虚拟显示
  xclick.py        合成鼠标键盘事件（无硬件光标环境用）
  build.sh         编译原生客户端（--debug / --run）
  native-smoke.sh  冒烟测试（起 Xvfb、逐页截图、检查崩溃）
  gen_icons.py     生成全套应用图标（ico / icns / png，纯标准库）
```

## 自愿捐赠与中继用量

如愿支持轻舟的开发与维护，可在官网或客户端的“自愿捐赠”入口使用微信扫码。捐赠不绑定账号或解锁权益。自托管管理员可按部署需求设置中继配额，或开启全站、单设备无限流量。
详见 [服务端怎么部署 · 流量策略](deploy/output/服务端怎么部署.md#51-流量策略无限流量)。

计量规则实现在 [relay-meter/src/lib.rs](relay-meter/src/lib.rs)，可独立运行测试：

```bash
cd relay-meter && cargo test && cargo run
```

## 构建服务端

```bash
cd server
git submodule update --init --recursive
cargo build --release
./target/release/hbbs -r <中继地址>:21117 -k _
./target/release/hbbr -k _
```

密钥生成：

```bash
./target/release/rustdesk-utils genkeypair
```

## 端口

| 端口 | 协议 | 服务 |
|---|---|---|
| 21115 | TCP | NAT 类型测试 |
| 21116 | TCP + UDP | 信令 / ID 注册（UDP 为打洞） |
| 21117 | TCP | 中继 |
| 21118 | TCP | 信令 WebSocket（Web 客户端） |
| 21119 | TCP | 中继 WebSocket |
