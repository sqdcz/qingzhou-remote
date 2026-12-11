# 网页公网部署与验收

当前轻舟官网和下载入口使用 HTTPS。[轻舟官网](https://xn--eprp19h.xn--0iv.gay/) · [下载与更新](https://xn--eprp19h.xn--0iv.gay/#updates)

下文的自托管步骤适用于同机已有轻舟 signal、relay、api 拆分服务，且使用 nginx 的部署。将自托管的网页域名指向 nginx TLS 监听，使用目标浏览器信任的证书链。以下命令以仓库根目录为工作目录。

## 现有 API 与资产

在部署机上确认 API 单元、执行用户和现有监听端口。查看已有环境文件时仅在本机操作。对生产数据库做 SQLite 在线备份，并保留原环境文件、权限和可执行文件。反代安装器会逐项比较回环 API 返回的网页、模块、样式与当前仓库内容。

若旧 API 缺少新网页，可在目标 Linux 架构的构建机执行：

	cargo build --locked --release --manifest-path server/qzoj/Cargo.toml

默认产物为 `server/qzoj/target/release/qzoj-server`；设置了 `CARGO_TARGET_DIR` 时以该目录为准。以下示例用于现有 API 单元为 `qingzhou-cloud@api.service`、ExecStart 使用单独的 `api` 参数的主机。先核对该单元的原启动方式，并确认现有 API 监听回环、配置的信令和中继端口在本机可达。安装一个新的二进制路径，只覆盖 API 单元的 ExecStart，沿用其环境、用户、工作目录与数据库。

	systemctl show qingzhou-cloud@api.service -p FragmentPath -p ExecStart -p WorkingDirectory -p User
	sudo install -D -m 755 server/qzoj/target/release/qzoj-server /opt/qingzhou-web/current/qzoj-server
	sudo install -d /etc/systemd/system/qingzhou-cloud@api.service.d
	sudo sh -ec 'set -C; printf "%s\n" "[Service]" "ExecStart=" "ExecStart=/opt/qingzhou-web/current/qzoj-server api" > /etc/systemd/system/qingzhou-cloud@api.service.d/90-web-api.conf'
	sudo systemctl daemon-reload
	sudo systemctl restart qingzhou-cloud@api.service
	systemctl is-active qingzhou-cloud@api.service qingzhou-cloud@signal.service qingzhou-cloud@relay.service

已有同名安装路径时先为本次发布选择新的版本路径。单进程 all 部署需要自己的维护窗口。独立 API 升级失败时移除本次新增的 90-web-api.conf，执行 daemon-reload 并重启原 API 单元。

## HTTPS 与 WSS

将域名、已签发证书路径和 API 实际端口代入。首次执行会新增该域名专用的 conf.d 文件，检查 nginx 是否加载它并执行平滑 reload。路径或资产不匹配时命令报错退出。

	sudo python3 deploy/linux/configure-web-https.py web.example.com /etc/letsencrypt/live/web.example.com/fullchain.pem /etc/letsencrypt/live/web.example.com/privkey.pem --api-port 8080

如果公网使用非标准端口，浏览器入口应包含公网端口；若 nginx 内部监听非标准端口，另传 --listen-port。配置代理网页资产、/ws、/relay-ws 和指定的只读账号设备授权接口。/api/overview 等管理路由继续限于内部管理入口。保留现有官网虚拟主机、原生端口和账号密钥。回退该入口时仅移除本次新增的域名配置，通过 nginx -t 后 reload。

## 从外网验收

在部署主机以外的机器上使用 Node 22+、playwright-core 与 Chromium。QINGZHOU_FIXTURE_TOOLS 指向已安装 playwright-core 的项目目录；QINGZHOU_BROWSER 指向浏览器可执行文件，默认使用 Edge。

	node deploy/linux/verify-public-web.mjs https://web.example.com

脚本从公网加载 /web 和 /viewer，注册一个临时设备，以合成蓝色画面替代手工选择屏幕，使用两个独立浏览器上下文连接。它检查用户同意之前的画面状态、两条 WSS 路径、解密后的实际像素和停止共享，且要求后台路径返回 404。设备密码仅保留在进程内。通过后，再用实际设备手工选择屏幕，核对浏览器系统授权与画面。生产服务会按其既有策略记录本次设备和会话。

## 历史记录：beta.7 临时公网入口

以下配置记录了 beta.7 时期的临时桥接方案，供查阅旧部署使用。当时公网 81 端口映射到官网 HTTP 服务。生产主机经现有信令和中继端口维持原生设备连接。新增的 qingzhou-web-api.service 继承现有数据库及密钥，监听回环 18080。独立的 qingzhou-web-proxy.service 在回环 18081 只接受网页和 WSS 业务路由。外部请求经 Cloudflare HTTPS 边缘、工作站连接器与固定主机公钥的 SSH 转发到这一路由。

受限账户 qingzhou-web-bridge 仅采用专用公钥，可转发至 127.0.0.1:18081。其 SSH 强制命令为 publish-web-lease.py 的已安装副本。它检查域名并原子替换 /var/lib/qingzhou-web-lease/entry.json，官网根目录的 web-entry.json 为指向该文件的符号链接。私钥存放在工作站当前用户的 .ssh 目录中。

当时维护工作站使用以下 PowerShell 启动监督进程。命令中的主机、端口和路径为当时的配置。

    $env:QINGZHOU_CLOUDFLARED = 'D:/deepseek/qingzhou-validation/cloudflared-windows-amd64.exe'
    $env:QINGZHOU_FIXTURE_TOOLS = "$env:LOCALAPPDATA/Temp/qingzhou-viewer-fixture-tools"
    $env:QINGZHOU_BROWSER = 'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe'
    $env:QINGZHOU_BRIDGE_HOST = '120.220.76.234'
    $env:QINGZHOU_BRIDGE_PORT = '40968'
    $env:QINGZHOU_BRIDGE_LOCAL_PORT = '39280'
    $env:QINGZHOU_BRIDGE_KNOWN_HOSTS = "$env:USERPROFILE/.ssh/qingzhou-web-bridge-known-hosts"
    $env:QINGZHOU_BRIDGE_IDENTITY = "$env:USERPROFILE/.ssh/qingzhou-web-bridge-beta7"
    Start-Process node.exe -ArgumentList 'deploy/linux/keep-web-entry.mjs' -WindowStyle Hidden

监督进程独立于构建会话运行。当时的监控工作站通过系统 DNS 取得公网 IPv4 地址，以原域名校验证书、发送 SNI 和浏览器 Origin。每个新域名先做公网双浏览器完整验收，然后周期性比对主控和被控页面字节，并逐一验证两条 WSS 握手。全部通过后，受限账户按服务器 UTC 时间续租五分钟。连接器退出后会重新申请域名并再次验收。工作站关机或无法连接时，五分钟后官网隐藏入口；恢复工作站后重新启动监督进程。正式固定域名需要能到达服务端的公网 TLS 映射或可从服务端持续连接的托管入口。
