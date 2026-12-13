# 使用 Sunshine 和 Moonlight 串流

Windows 组合包提供同一目录中的轻舟、Sunshine 和 Moonlight。解压整个包后运行根目录的 `qingzhou-native.exe`。进入首页「高性能串流」。被控 Windows 选择「共享本机」，主控 Windows 选择「连接电脑」。Android 主控从「高性能串流」进入官方 Moonlight，分辨率和码率在 Moonlight 里调节。轻舟原生远控与 Sunshine 串流使用各自的会话权限和配对身份。

## 首次配对

1. 在被控 Windows 电脑的「高性能串流 → 共享本机」中启用 Sunshine。可使用组合包携带的引擎，或选择已安装的官方 Sunshine。按界面提示启动；在这台电脑的本机 Sunshine 管理界面设置管理凭据和允许串流的应用，例如 Desktop。保持被控端有可捕获的显示器。管理界面默认是 `https://localhost:47990`。
2. 在主控的连接配置内添加该台 Sunshine 的实际地址，例如 `192.168.1.20:47989`。确认主机标识，将本机或同一主机的公网、Tailscale 地址归在同一配置。信令节点和 Sunshine 主机使用各自的端口。
3. 在轻舟中选择 Moonlight 配对。Windows 组合包调用随包的 Moonlight，Android 调起已安装的官方 Moonlight；Android 官方入口需要在 Moonlight 的“添加电脑”中粘贴轻舟选出的主机地址。在被控电脑的 Sunshine PIN 页确认主控显示的 PIN。随后选择 Sunshine 发布的 Desktop 或应用开始串流。设备配对和证书检查由上游引擎完成。

## 网络和锁定

自动模式检查同一 Sunshine 主机的各个候选地址，优先就绪的局域网，随后比较可用的直连路径。普通模式下，直连不可用时可在已授权的轻舟会话内申请 Sunshine 串流通道；被控方需另外允许“Sunshine 串流”。通道使用本地回环地址和默认 GameStream 端口，管理端口 47990 始终由被控电脑本地访问。绑定端口失败时，先检查本机是否已有 Sunshine 或其他程序占用相同端口。

锁定信令仅影响按轻舟设备 ID 查找主机。强制指定中继适用于轻舟原生会话，连接失败时保留锁定。当前官方 Moonlight 窗口有独立的主机地址选择逻辑，轻舟会在严格强制中继模式下禁用该外部串流入口。社区中继上的 TCP 承载保留 UDP 报文边界；长距离或丢包线路会增加延时，实际画质取决于两端和路径。[节点配置格式](节点配置格式.md) · [服务端部署](服务端部署.md)

在轻舟会话工具中选择低延迟、均衡或高画质，分辨率、目标码率、目标帧率和编码质量可以分别修改。实际收到的画面尺寸、FPS 和码率随画面变化与链路能力变化。Windows 首页的 Moonlight 预设为局域网 1080p60（20 Mbps）和公网 720p60（5 Mbps），也可选「沿用轻舟」。预设是请求目标，实际解码和帧率取决于设备、显卡和网络条件。Android 官方 Moonlight 的串流画质在其设置页调整。

## 组合包来源

Windows 组合包使用未修改的官方 Windows x64 程序，分别放在 `engines/Sunshine/` 和 `engines/Moonlight/`。两者的上游许可、第三方组件和数据文件随各自目录保留。对本机驱动、服务和开机启动的安装操作由用户另行决定。组合包脚本验证两个发行资产的固定 SHA-256 后打包；仓库不保存上游可执行文件。[Sunshine v2026.914.233613](https://github.com/SunshineStream/Sunshine/releases/tag/v2026.914.233613) · [Moonlight Qt v6.2.0](https://github.com/moonlight-stream/moonlight-qt/releases/tag/v6.2.0) · [Moonlight Android v12.2](https://github.com/moonlight-stream/moonlight-android/releases/tag/v12.2)
