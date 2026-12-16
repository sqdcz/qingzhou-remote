import asyncio
import os
import sys
import tempfile
import unittest
from pathlib import Path

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client

from server import Workspace, authenticated


class WorkspaceTests(unittest.TestCase):
    def test_bounds(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder) / "share"
            root.mkdir()
            outside = Path(folder) / "private.txt"
            outside.write_text("private", encoding="utf-8")
            (root / "readme.txt").write_text("共享", encoding="utf-8")
            workspace = Workspace(root)
            self.assertEqual(workspace.read("readme.txt"), "共享")
            self.assertEqual(workspace.info("readme.txt")["kind"], "file")
            for path in ("../private.txt", str(outside), "readme.txt:stream", "..\\private.txt"):
                with self.assertRaises(ValueError):
                    workspace.read(path)
            os.link(outside, root / "linked.txt")
            self.assertRaises(ValueError, workspace.read, "linked.txt")
            self.assertEqual(workspace.list(".", 1)["entries"],
                             [{"name": "readme.txt", "kind": "file", "bytes": 6}])
            (root / "large.txt").write_bytes(b"x" * 131073)
            self.assertRaises(ValueError, workspace.read, "large.txt")

    def test_stdio_protocol(self):
        async def check(root):
            params = StdioServerParameters(command=sys.executable,
                args=[str(Path(__file__).with_name("server.py")), "--root", str(root)], env=os.environ.copy())
            async with stdio_client(params) as (reader, writer):
                async with ClientSession(reader, writer) as session:
                    await session.initialize()
                    self.assertEqual({t.name for t in (await session.list_tools()).tools},
                                     {"list_directory", "file_info", "read_text_file"})
                    good = await session.call_tool("read_text_file", {"path": "readme.txt"})
                    self.assertFalse(good.isError)
                    self.assertEqual(good.content[0].text, "hello")
                    bad = await session.call_tool("read_text_file", {"path": "../private.txt"})
                    self.assertTrue(bad.isError)
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / "readme.txt").write_text("hello", encoding="utf-8")
            asyncio.run(check(root))

    def test_http_process_roundtrip(self):
        import socket
        import subprocess
        import httpx
        from mcp.client.streamable_http import streamable_http_client

        async def check(url, token):
            async with httpx.AsyncClient() as http:
                self.assertEqual((await http.get(url)).status_code, 401)
            async with httpx.AsyncClient(headers={"Authorization": "Bearer " + token}) as http:
                async with streamable_http_client(url, http_client=http) as (reader, writer, _):
                    async with ClientSession(reader, writer) as session:
                        await session.initialize()
                        response = await session.call_tool("file_info", {"path": "readme.txt"})
                        self.assertFalse(response.isError)

        with tempfile.TemporaryDirectory() as folder:
            (Path(folder) / "readme.txt").write_text("hello", encoding="utf-8")
            with socket.socket() as listener:
                listener.bind(("127.0.0.1", 0))
                port = listener.getsockname()[1]
            token = "a" * 48
            process = subprocess.Popen([sys.executable, str(Path(__file__).with_name("server.py")),
                "--root", folder, "--port", str(port), "--transport", "http"],
                env={**os.environ, "QZ_MCP_TOKEN": token})
            try:
                for _ in range(100):
                    if process.poll() is not None:
                        self.fail("HTTP process exited before starting")
                    try:
                        with socket.create_connection(("127.0.0.1", port), timeout=0.1):
                            break
                    except OSError:
                        import time
                        time.sleep(0.05)
                else:
                    self.fail("HTTP server did not start")
                asyncio.run(check(f"http://127.0.0.1:{port}/mcp", token))
            finally:
                process.terminate()
                process.wait(timeout=5)

    def test_http_authentication(self):
        async def check():
            reached = []
            async def endpoint(scope, receive, send):
                reached.append(True)
            for headers in ([], [(b"authorization", b"Bearer wrong")],
                            [(b"authorization", b"Bearer secret")] * 2):
                messages = []
                async def respond(message):
                    messages.append(message)
                await authenticated(endpoint, "secret")({"type": "http", "headers": headers}, None, respond)
                self.assertEqual(messages[0]["status"], 401)
                self.assertFalse(reached)
            await authenticated(endpoint, "secret")({"type": "http",
                "headers": [(b"authorization", b"Bearer secret")]}, None, None)
            self.assertEqual(reached, [True])
        asyncio.run(check())


if __name__ == "__main__":
    unittest.main()
