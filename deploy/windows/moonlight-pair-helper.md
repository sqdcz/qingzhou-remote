# Windows 应用内配对构建

配对辅助程序使用 Moonlight Qt `v6.2.0` 的 Windows x64 构建。正式播放器继续使用固定版本的官方便携发行包。两个程序串行读写同一设备的便携配置。

在独立的上游源码目录检出 `v6.2.0` 提交 `de2467e433821664cdd2224aad8c89a625be1ad9` 并初始化递归子模块。使用与上游 Windows CI 一致的 Qt `6.12.0/msvc2022_64` 与 MSVC 构建环境。在应用 [源码补丁](moonlight-v6.2.0-qingzhou-pair-helper.patch) 前运行 `git apply --check`。运行 `setup-deps.ps1` 后设 `QINGZHOU_PAIR_HELPER=1`，执行 `scripts\build-arch.bat Release x64`。

将辅助程序的完整部署目录制成 ZIP，计算 SHA-256，并向 `scripts/package-streaming-windows.py` 同时传 `--pair-helper-archive` 和 `--pair-helper-sha256`。安装版和便携版会把辅助程序放在 `engines/MoonlightPairHelper`。

辅助程序只在获批的轻舟桥中连接本机回环地址。临时配对凭据通过专用继承管道交付。完成前使用固定证书的 HTTPS 响应核对主机标识，写盘后读回配对记录。未包含辅助程序时，轻舟沿用当前手工配对。
