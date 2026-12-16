# 服务端部署包（Windows）

| 文件 | 说明 |
|---|---|
| `qzoj-server.exe` | 服务端主程序，Windows x64 控制台程序（1.7 MB） |
| `install-server.ps1` | 一键安装脚本 |

## 装法

1. **右键 PowerShell → 以管理员身份运行**
2. `cd` 到这个目录
3. 执行：

```powershell
Set-ExecutionPolicy -Scope Process Bypass -Force
.\install-server.ps1
```

脚本将文件装到 `C:\qingzhou`。默认方式通过旧版 SCM 包装程序注册服务，`Start-Service` 可能超时。默认保留防火墙设置。

若信令端口报告 `10013`，可先用 `Get-NetTCPConnection -State Listen -LocalPort 21116` 检查占用，再用 `netsh interface ipv4 show excludedportrange protocol=tcp` 检查保留范围。换到经检查可用的端口后，运行 `.\install-server.ps1 -NoService -SignalPort 32116`，再运行 `C:\qingzhou\run.cmd`。客户端信令地址填写 `服务器IP:32116`。

## 先手动试一下（不装服务）

```powershell
$env:QZOJ_PUBLIC="127.0.0.1"
$env:QZOJ_SECRET="local-test-secret"
$env:QZOJ_ADMIN_TOKEN="admin"
$env:QZOJ_DB="$PWD\data\qzoj.db"
.\qzoj-server.exe all
```

看到这三行就说明起来了：

```
信令服务监听 0.0.0.0:21116
中继服务监听 0.0.0.0:21117
管理后台 http://0.0.0.0:8080
```

浏览器开 `http://127.0.0.1:8080`，令牌填 `admin`。

## 卸载

```powershell
Stop-Service qingzhou-server
sc.exe delete qingzhou-server
Remove-Item C:\qingzhou -Recurse
```

详细说明见 `服务端怎么部署.md`。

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
