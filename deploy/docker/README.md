# 用 Docker 自部署轻舟远程

在 Docker Engine 28+ 和 Docker Compose v2 环境下，从仓库根目录执行以下命令。Compose 从当前源码构建官方 `qzoj-server`，并启动信令、中继和后台。首次构建需要能访问基础镜像仓库和 crates.io。

```sh
docker compose -f deploy/docker/compose.yaml up -d --build --wait
```

如果有配套的 Linux x86_64 镜像归档，可执行 `docker load -i <镜像文件>`，将输出中的镜像名填到 `QZOJ_IMAGE` 再启动。要体验本页描述的功能，请使用与源码对应的镜像。

```sh
docker load -i ./qingzhou-docker-linux-amd64.tar.gz
QZOJ_IMAGE=qingzhou-qzoj:local docker compose -f deploy/docker/compose.yaml up -d --no-build --wait
```

默认通告的中继地址是 `127.0.0.1:21117`，适用于本机试用。**从其他设备连接前，设置 `QZOJ_PUBLIC` 为客户端可达的宿主机 IP 或域名**，例如 `192.168.1.10` 或 `remote.example.com`。可在 `deploy/docker/.env` 中配置 `QZOJ_PUBLIC=remote.example.com`，或设置同名环境变量，再执行上面的命令。客户端在「设置 → 连接 → 服务器地址」中填入 `remote.example.com:21116`，然后保存并重连。原生设备注册和远控无需创建账号。此部署未启用账号注册或 SMTP 邮件功能。

| 宿主端口 | 用途 |
| --- | --- |
| `21116/tcp` | 原生设备注册与信令 |
| `21117/tcp` | 原生中继 |
| `127.0.0.1:8080/tcp` | 后台和本机网页入口 |

跨机器使用时，在宿主机防火墙、路由器或云安全组放行所需的两个原生 TCP 端口。若修改中继端口，服务内部监听端口和宿主机映射应一致，因为 qzoj 会把监听端口通告给客户端。

## 首次连接

在后台登录后打开「概览」，找到自部署连接卡。两台客户端导入同一份邀请，Android 可扫二维码，Windows 可粘贴邀请链接。安装时若仍使用默认的 127.0.0.1，连接卡只显示本机试用地址。设置可达的 `QZOJ_PUBLIC` 并重建容器后，会生成供其他设备使用的邀请。

连接卡检查容器内的 TCP 监听。若从其他设备连不上，请在那台设备所在网络检查宿主机防火墙、端口映射和路由；监听通过仅代表服务端可以接到本机连接。启用公网页面后，还可以在另一台电脑运行 `python3 deploy/linux/check-node.py <域名>`，同时验证 HTTPS 和两个客户端入口。

## 管理令牌与数据

在 Docker 宿主机打开 `http://127.0.0.1:8080/`。在仓库根目录运行下面的命令，复制输出作为登录令牌。

```sh
docker compose -f deploy/docker/compose.yaml exec -T qzoj cat /data/admin-token
```

首次启动从系统随机源分别生成 32 字节的中继密钥和管理令牌，以十六进制保存。Compose 的 `qzoj-data` 命名卷保留这两个文件和 SQLite 数据库。重启、重建镜像或执行 `docker compose down` 后再次启动会复用该卷。执行 `down -v` 会删除卷，连同数据库和现有凭据一起移除。备份或迁移时，先停止服务，再一起复制卷中的数据库及其附属文件和两份凭据。

若通过 SSH 管理远程宿主机，可以在本机执行 `ssh -N -L 18080:127.0.0.1:8080 user@remote.example.com`，再打开 `http://127.0.0.1:18080/`。

## 可选 HTTPS

使用原生客户端时无需 HTTPS。若要在另一台设备的浏览器使用网页主控或被控，在 Docker 宿主机上用 Caddy 等反向代理为域名终止 TLS。以下 Caddyfile 示例将网页资产和 WebSocket 转发到宿主机回环。域名需解析到代理宿主机，且 Caddy 能签发浏览器信任的证书。后台仍通过回环或 SSH 转发访问。

```caddyfile
remote.example.com {
    @qingzhouWeb path /web /web/* /host/* /viewer /viewer.html /viewer/* /providers/nodes/* /providers/crossdesk/* /donation.png /ws /relay-ws
    handle @qingzhouWeb {
        reverse_proxy 127.0.0.1:8080
    }
    handle {
        respond 404
    }
}
```

使用 `https://remote.example.com/viewer` 或 `https://remote.example.com/web`。浏览器信令服务器地址填写 `remote.example.com:443`，原生客户端仍使用 `21116/tcp` 与 `21117/tcp`。
