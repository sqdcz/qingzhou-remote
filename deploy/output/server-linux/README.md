# 服务端部署包（Linux）

| 文件 | 说明 |
|---|---|
| `qzoj-server` | 服务端主程序，Linux x86_64，单文件无依赖（1.9 MB） |
| `install-server.sh` | 一键安装脚本 |

## 三步装完

```bash
# 1. 把整个目录传到服务器
scp -r server-linux root@你的服务器IP:/root/

# 2. 登录并执行
ssh root@你的服务器IP
cd /root/server-linux
chmod +x install-server.sh qzoj-server
sudo ./install-server.sh

# 3. 记下输出的「登录令牌」，然后在云控制台安全组放行 TCP 21116 / 21117 / 8080
```

脚本会自动生成随机密钥、注册 systemd 服务、开防火墙、做启动自检。

装完后在客户端「设置 → 连接 → 服务器地址」填服务器 IP 即可。

详细说明见 `服务端怎么部署.md`。

## 手动装（不想跑脚本）

```bash
sudo useradd -r -s /usr/sbin/nologin qingzhou
sudo mkdir -p /opt/qingzhou/data
sudo cp qzoj-server /opt/qingzhou/
sudo chown -R qingzhou:qingzhou /opt/qingzhou

# 起一个前台进程试试
sudo -u qingzhou env \
  QZOJ_PUBLIC=你的公网IP \
  QZOJ_SECRET=$(head -c 32 /dev/urandom | sha256sum | cut -c1-48) \
  QZOJ_ADMIN_TOKEN=$(head -c 32 /dev/urandom | sha256sum | cut -c1-48) \
  QZOJ_DB=/opt/qingzhou/data/qzoj.db \
  /opt/qingzhou/qzoj-server all
```

## 自己部署自己用：开无限流量 + 详细日志

服务端默认按「体验额度 + 付费流量」计量。**自己部署给自己用**时这些限制没必要，
可以在管理后台一键关掉：

1. 浏览器打开 `http://服务器IP:8080`，用安装时给的令牌登录
2. 顶部「流量策略」卡片 → 打开「全站无限流量」
3. 需要查问题就把日志级别调成 `debug`（运行时生效，不用重启）

对应环境变量（只在**首次**建库时作为默认值，之后以后台为准）：

```bash
QZOJ_UNLIMITED=1 QZOJ_LOG_LEVEL=debug ./qzoj-server
```

也可以在设备列表点「详情」，单独看某台设备用了多少、什么时候上线，
或者给它单独改剩余额度 / 单独免计费。

> `QZOJ_UNLIMITED` 只影响"第一次创建数据库"的默认值。这么设计是为了不让环境变量
> 每次重启都把后台改成的东西覆盖回去——后台才是唯一可信来源。
