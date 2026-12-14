"""Expose one explicitly shared directory over the official MCP SDK."""
import argparse
import hmac
import os
import stat
from pathlib import Path, PurePosixPath, PureWindowsPath

from mcp.server.fastmcp import FastMCP
from mcp.server.fastmcp.exceptions import ToolError
from mcp.server.transport_security import TransportSecuritySettings

MAX_BYTES = 128 * 1024
MAX_ENTRIES = 500


class Workspace:
    def __init__(self, root: Path):
        self.root = root.resolve(strict=True)
        if not self.root.is_dir():
            raise ValueError("Shared root must be a directory")

    @staticmethod
    def plain(info):
        return not (stat.S_ISLNK(info.st_mode) or getattr(info, "st_file_attributes", 0) & 0x400)

    def resolve(self, name: str):
        if "\\" in name or ":" in name or "\x00" in name or len(name) > 1024:
            raise ValueError("Use a relative path with forward slashes")
        path = PurePosixPath(name)
        if path.is_absolute() or ".." in path.parts or any(
            part.endswith((".", " ")) or PureWindowsPath(part).is_reserved() for part in path.parts
        ):
            raise ValueError("Path must stay within the shared root")
        target = self.root
        for part in path.parts:
            target = target / part
            if not self.plain(target.lstat()):
                raise ValueError("Links and reparse points are excluded")
        if not target.resolve(strict=True).is_relative_to(self.root):
            raise ValueError("Path must stay within the shared root")
        return target

    def info(self, name: str):
        entry = self.resolve(name)
        info = entry.lstat()
        if stat.S_ISREG(info.st_mode) and info.st_nlink == 1:
            return {"kind": "file", "bytes": info.st_size}
        if stat.S_ISDIR(info.st_mode):
            return {"kind": "directory"}
        raise ValueError("Unsupported entry type")

    def list(self, name: str, limit: int):
        if not 1 <= limit <= MAX_ENTRIES:
            raise ValueError(f"Limit must be between 1 and {MAX_ENTRIES}")
        folder = self.resolve(name)
        entries = []
        with os.scandir(folder) as children:
            for scanned, child in enumerate(children):
                if scanned >= MAX_ENTRIES * 4:
                    return {"entries": sorted(entries, key=lambda e: e["name"]), "truncated": True}
                try:
                    info = os.lstat(child.path)  # DirEntry.stat() omits link counts on Windows
                except FileNotFoundError:
                    continue
                if not self.plain(info):
                    continue
                if stat.S_ISDIR(info.st_mode):
                    row = {"name": child.name, "kind": "directory"}
                elif stat.S_ISREG(info.st_mode) and info.st_nlink == 1:
                    row = {"name": child.name, "kind": "file", "bytes": info.st_size}
                else:
                    continue
                if len(entries) == limit:
                    return {"entries": sorted(entries, key=lambda e: e["name"]), "truncated": True}
                entries.append(row)
        return {"entries": sorted(entries, key=lambda e: e["name"]), "truncated": False}

    def read(self, name: str):
        path = self.resolve(name)
        info = path.lstat()
        if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or info.st_size > MAX_BYTES:
            raise ValueError("Read requires a single-link text file of at most 128 KiB")
        with path.open("rb") as source:
            current = os.fstat(source.fileno())
            if not os.path.samestat(info, current) or current.st_nlink != 1:
                raise ValueError("File changed while opening")
            data = source.read(MAX_BYTES + 1)
        if len(data) > MAX_BYTES or b"\x00" in data:
            raise ValueError("Read requires a UTF-8 text file of at most 128 KiB")
        return data.decode("utf-8-sig")


def build_server(root: Path, port: int):
    workspace = Workspace(root)
    origins = [f"http://127.0.0.1:{port}", f"http://localhost:{port}"]
    security = TransportSecuritySettings(
        enable_dns_rebinding_protection=True,
        allowed_hosts=[f"127.0.0.1:{port}", f"localhost:{port}"],
        allowed_origins=origins,
    )
    mcp = FastMCP("Qingzhou shared workspace", host="127.0.0.1", port=port,
                  stateless_http=True, json_response=True, transport_security=security)

    def within_share(operation, *args):
        try:
            return operation(*args)
        except (OSError, ValueError):
            raise ToolError("The entry is unavailable or outside the shared file policy") from None

    @mcp.tool()
    def list_directory(path: str = ".", limit: int = 100) -> dict:
        """List entries in a directory under the shared root, using relative paths."""
        return within_share(workspace.list, path, limit)

    @mcp.tool()
    def file_info(path: str) -> dict:
        """Get type and size of a file or directory under the shared root."""
        return within_share(workspace.info, path)

    @mcp.tool()
    def read_text_file(path: str) -> str:
        """Read a UTF-8 text file of at most 128 KiB from the shared root."""
        return within_share(workspace.read, path)

    @mcp.resource("qingzhou://workspace")
    def workspace_info() -> str:
        """Describe the explicitly shared workspace without exposing its host path."""
        return "Read-only Qingzhou workspace. Use relative paths with list_directory, file_info and read_text_file."

    return mcp


def authenticated(app, token: str):
    expected = b"Bearer " + token.encode("ascii")

    async def guarded(scope, receive, send):
        if scope["type"] == "http":
            headers = [value for name, value in scope["headers"] if name == b"authorization"]
            if len(headers) != 1 or not hmac.compare_digest(headers[0], expected):
                await send({"type": "http.response.start", "status": 401,
                            "headers": [(b"www-authenticate", b"Bearer")]})
                await send({"type": "http.response.body", "body": b"Unauthorized"})
                return
        await app(scope, receive, send)

    return guarded


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", required=True, type=Path)
    parser.add_argument("--transport", choices=("stdio", "http"), default="stdio")
    parser.add_argument("--port", type=int, default=8765)
    args = parser.parse_args()
    if not 1 <= args.port <= 65535:
        parser.error("Port must be between 1 and 65535")
    mcp = build_server(args.root, args.port)
    if args.transport == "stdio":
        mcp.run(transport="stdio")
        return
    token = os.environ.get("QZ_MCP_TOKEN", "")
    if not 32 <= len(token) <= 256 or not token.isascii() or not token.isalnum():
        parser.error("Set QZ_MCP_TOKEN to a random alphanumeric secret of at least 32 characters")
    import uvicorn
    uvicorn.run(authenticated(mcp.streamable_http_app(), token), host="127.0.0.1", port=args.port)


if __name__ == "__main__":
    main()
