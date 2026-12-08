# CrossDesk 浏览器控制端

轻舟内置的运行文件取自 CrossDesk Web Client 2026.12.06.2，提交 94f9d14076b5430d3707178b2eee1d55d5117098。作者及版权归原项目及其贡献者。上游使用 LGPL-3.0。随包的 LICENSE 和 COPYING 分别提供 LGPLv3 和 GPLv3 文本。JavaScript、HTML 与 CSS 以可修改的源码形式提供。[固定版本](https://github.com/kunkundi/crossdesk-web-client/tree/94f9d14076b5430d3707178b2eee1d55d5117098)

轻舟调整了 index.html、styles.css、clipboard.js、web_client.js，并增加 provider.js。用户先选择 WSS 服务，再提交 CrossDesk 自己的设备 ID 与六位密码。地址可通过 URL 片段 server 预填。重复的 server 参数配合 mode=parallel 可并发匿名探测。仅在获选服务器提交设备凭据。初次打开页面不会建立信令连接，自动剪贴板同步默认关闭。轻舟移除了上游页面的推广、CDN 和默认公网 ICE 回退，保留同一信令主机的 STUN 回退与服务端发放的会话 ICE/TURN 配置。本实现依赖现代浏览器原生 WebRTC。

## 验证记录

本机临时启动官方 crossdesk-server v1.1.48，通过 WSS 完成被控测试端注册、网页控制端登录、设备密码校验及 SDP/ICE 转发。采用正式内容安全策略的 Edge 页面解码 160 × 90 的 H.264 动态视频，接收统计确认解码帧数大于零，WebRTC 数据通道对端收到浏览器键盘和鼠标事件，结束后会话释放。测试被控端使用合成视频，实测覆盖官方信令及浏览器控制链路。另用两个本机 WSS 节点验证并发匿名探测，只有获选节点收到设备配对请求。仓库中的节点回归可运行 `node --test web/viewer/crossdesk.test.mjs`。[官方服务器 v1.1.48](https://github.com/kunkundi/crossdesk-server/releases/tag/v1.1.48)

## 协议与平台

官方信令服务处理 WSS 登录、配对和临时 TURN 凭据，SQLite 保存设备及会话记录，Coturn 提供 STUN/TURN。被控桌面与浏览器需接入同一信令服务。浏览器以 web 身份登录，用户确认后发送 join_transmission。该消息的 transmission_id 包含设备 ID 和密码，所选服务器能够读取这些信息。被控端发来 SDP offer，浏览器回复 answer，双方以 new_candidate_mid 交换 ICE 候选。音视频使用 WebRTC，控制指令通过数据通道传输。可用功能取决于被控端版本、浏览器能力及被控端授权。[Web 协议实现](https://github.com/kunkundi/crossdesk-web-client/blob/94f9d14076b5430d3707178b2eee1d55d5117098/web_client.js) · [官方服务端及许可 LGPLv3](https://github.com/kunkundi/crossdesk-server/tree/f73e3a377c9c216497e56d0b98a4f67f271fb741)

官方 Windows、macOS、Linux 桌面端支持主控与被控。iOS、Android、浏览器可用作主控。HarmonyOS PC、移动端及终端 CLI 的开发状态见官方平台表。主客户端采用 GPLv3。CLI 的 npm 包分发原生可执行程序。MiniRTC 提供 C++17 静态媒体库与 extern C 链接的接口，公共头使用 C++ 类型。Rust/egui 若直接集成，需要 C++ 封装和各平台编解码、显示、输入适配；本模块使用本地浏览器控制端代码。[官方平台与客户端](https://github.com/kunkundi/crossdesk/tree/cc26eb5c342b8a4d912c7db38c05754019948581) · [MiniRTC 与 LGPLv3 许可](https://github.com/kunkundi/minirtc) · [MiniRTC API](https://github.com/kunkundi/minirtc/blob/main/src/api/minirtc.h)
