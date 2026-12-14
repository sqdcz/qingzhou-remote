# 轻舟 MCP 共享目录

这个服务让 MCP 客户端读另一台电脑明确选择共享的目录。它使用官方 MCP Python SDK。支持列目录、查文件大小、读取最多 128 KiB 的 UTF-8 文本，以及资源 `qingzhou://workspace`。

## 在共享电脑上启动

需要 Python 3.11 或更新版本。安装依赖后，用当前用户运行，选择一个专门用来共享、且只有受信用户可修改的目录。

```powershell
python -m pip install -r integrations/mcp/requirements.txt
$env:QZ_MCP_TOKEN = (([guid]::NewGuid().ToString("N")) + ([guid]::NewGuid().ToString("N")))
python integrations/mcp/server.py --root "D:\AI-Shared" --transport http --port 8765
```

安全地把该令牌交给需要访问的 MCP 客户端。在主控轻舟连接这台电脑，由对方批准端口转发，然后添加本机 `8765` → 被控端 `127.0.0.1:8765`。建议保留相同端口，以匹配 MCP 服务的 Host 校验。

在 AI 客户端添加 Streamable HTTP MCP 服务 `http://127.0.0.1:8765/mcp`，配置请求头 `Authorization: Bearer <令牌>`。不同客户端的配置字段可能不同。停用时结束服务或关闭轻舟通道。

服务只监听被控端本机回环。它需要本地共享目录权限、轻舟转发授权和 MCP 令牌，不需要云端管理令牌。目录查询和文件读取是只读的，目录链接、Windows 重解析点及多重硬链接文件均排除。为使文件边界稳定，请保持共享目录只由受信用户写入。

## 本机 stdio 和测试

如果 AI 客户端与文件位于同一电脑，也可以直接启动 `python integrations/mcp/server.py --root <共享目录>`，使用 stdio。

```powershell
python -B -m unittest discover -s integrations/mcp -v
```

[官方 MCP Python SDK](https://github.com/modelcontextprotocol/python-sdk)
