# 查看 Osmium 账号设备

在系统浏览器打开 [Osmium Web](https://web.osmiumremote.org/)，登录后在该站查看账号下的设备。此方式无需安装客户端。系统浏览器的登录会话保留在浏览器中。轻舟的设备列表目前无法同步该账号的设备。

需要使用已有的内嵌控制功能时，从轻舟的连接设置进入 Osmium，选择官方或自建部署，点击「进入所选部署」，再在这个独立会话中登录。

## 协议依据

OsmiumWeb 发起 OAuth 登录时将状态与轮询凭据封装在该浏览器的 Cookie 中。网页回调需要匹配原 Cookie，匹配失败返回 HTTP 403。完成登录后，站点创建账号会话。设备目录和设备电源操作都使用该站点会话。[网页授权与回调](https://github.com/OsmiumRemote/OsmiumWeb/blob/012eba49eb20cc359061e0bc0a536cb2004b0818/src/worker.js#L914-L1067) · [设备接口](https://github.com/OsmiumRemote/OsmiumWeb/blob/012eba49eb20cc359061e0bc0a536cb2004b0818/src/worker.js#L1437-L1499)

Osmium 的 Windows 客户端使用系统浏览器登录，随后自行轮询并建立原生账号会话。核对的上游版本未提供可由轻舟注册并申请「只读所属设备」权限的用户委派流程。轻舟不会读取系统浏览器的 Cookie 或接收该原生账号凭据。[原生登录页](https://github.com/OsmiumRemote/Osmium/blob/b75b5c9e52eb06177bb07ad9db83fdda5488dc00/src/Osmium.App/Views/AccountPage.OAuth.cs#L157-L290) · [原生账号服务](https://github.com/OsmiumRemote/Osmium/blob/b75b5c9e52eb06177bb07ad9db83fdda5488dc00/src/Osmium.Core/Services/AccountService.cs#L464-L547)
