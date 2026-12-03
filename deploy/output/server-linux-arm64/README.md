# 轻舟远程 · 服务端（Linux ARM64）

适用于：树莓派 4/5、阿里云倚天、华为鲲鹏、AWS Graviton、各类 ARM64 云主机 / NAS。

## 一分钟部署

```bash
unzip 轻舟远程-服务端-Linux-ARM64.zip
cd server-linux-arm64
sudo ./install-server.sh
```

脚本会依次做：**架构校验** → 建 `qingzhou` 系统用户 → 装二进制到 `/opt/qingzhou`
→ 生成随机中继密钥与后台令牌 → 写 systemd 服务 → 启动 → 自检，最后打印：
管理后台地址、登录令牌、客户端该填的服务器地址。

## 为什么先校验架构

ARM 机器上装成 x86 的包，systemd 只会报一句 `Exec format error`，
`journalctl` 里也看不出是架构问题——很容易被误判成「程序有 bug」。
脚本会先比对 `uname -m` 和二进制头部，不匹配就直接说明该换哪个包：

```
错误：这个二进制和本机架构对不上
  本机架构：aarch64（需要 ARM aarch64）
  二进制：  ELF 64-bit LSB pie executable, x86-64, ...
  请用 x86_64 版本的安装包：轻舟远程-服务端-Linux.zip
```

## 两个包的区别

| | `轻舟远程-服务端-Linux.zip` | `轻舟远程-服务端-Linux-ARM64.zip` |
|---|---|---|
| 架构 | x86_64 (amd64) | aarch64 (arm64) |
| 适用 | 普通云主机、PC 服务器 | 树莓派、鲲鹏、倚天、Graviton |
| 二进制 | ELF x86-64 | ELF ARM aarch64 |
| 其它 | 完全相同的脚本、配置项、端口 | 同左 |

用 `uname -m` 确认：`x86_64` 用前者，`aarch64` 用后者。

## 端口与依赖

需要开放三个 **TCP** 端口（不用 UDP）：`21116` 信令 / `21117` 中继 / `8080` 管理后台。

二进制动态链接 glibc，不依赖 OpenSSL、不依赖任何运行时环境。
支持 glibc ≥ 2.28 的发行版（Debian 10+、Ubuntu 20.04+、CentOS 8+）。

## 常见问题

**端口被占用**：`sudo ss -lntp | grep -E '21116|21117|8080'`，改 `/opt/qingzhou/server.env` 里的端口后 `systemctl restart qingzhou-server`。

**客户端连不上**：客户端「设置 → 连接 → 服务器地址」只填 IP 即可，会自动补 `:21116`。

**看日志**：`journalctl -u qingzhou-server -f`，或 `/opt/qingzhou/data/server.log`。

**卸载**：`sudo systemctl disable --now qingzhou-server && sudo rm -rf /opt/qingzhou /etc/systemd/system/qingzhou-server.service && sudo userdel qingzhou`。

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
