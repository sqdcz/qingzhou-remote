#!/usr/bin/env python3
"""托盘实现的静态护栏。

Windows 原生运行时回归见 tray::tests::shell_callbacks_restore_a_hidden_window。
但「托盘为什么点了没反应」这个 bug 的根因是**结构性的**，
可以从源码和依赖两个层面钉死，退化就报错：

1. 不能再用 tray-icon / muda —— 它们的 TrackPopupMenu 是模态的、
   且 TrayIcon 不是 Send、拿不到 HWND，这三点决定了「点不动 + 退不掉」；
2. 托盘图标必须建在**独立线程**上，不能挂在 egui 主线程；
3. TrackPopupMenu 必须带 TPM_RETURNCMD，否则同步返回不了；
4. 退出必须真的去摘图标（Shell_NotifyIcon NIM_DELETE），
   不能只 sleep 一下就 process::exit；
5. exe 必须真的带 .rsrc（图标嵌进去了）。

用法：python3 scripts/tray-guard.py [待验证的客户端 exe 路径]
"""
import os
import re
import struct
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TRAY = os.path.join(ROOT, "client/native/src/tray.rs")
CARGO = os.path.join(ROOT, "client/native/Cargo.toml")
EXE = sys.argv[1] if len(sys.argv) == 2 else os.path.join(ROOT, "client/native/target/x86_64-pc-windows-gnu/release/qingzhou-native.exe")

RESULTS = []


def check(name, ok, detail=""):
    RESULTS.append((name, ok, detail))
    print(f"  [{'PASS' if ok else 'FAIL'}] {name}" + (f" — {detail}" if detail else ""))


def read(p):
    try:
        return open(p, encoding="utf-8").read()
    except OSError:
        return ""


def sec_names(path):
    """读 PE 节表，返回节名列表（用来判断有没有 .rsrc）。"""
    d = open(path, "rb").read()
    e = struct.unpack_from("<I", d, 0x3C)[0]
    n = struct.unpack_from("<H", d, e + 6)[0]
    opt = struct.unpack_from("<H", d, e + 20)[0]
    base = e + 24 + opt
    return [d[base + i * 40: base + i * 40 + 8].rstrip(b"\0").decode(errors="replace")
            for i in range(n)]


def main():
    src = read(TRAY)
    cargo = read(CARGO)
    if not src:
        print(f"找不到 {TRAY}", file=sys.stderr)
        return 2

    # 1) 依赖层面：不能再引入 tray-icon / muda
    dep = re.sub(r"#[^\n]*", "", cargo)  # 去掉注释，只看真实依赖
    check("Cargo.toml 不再依赖 tray-icon",
          not re.search(r'^\s*tray-icon\s*=', dep, re.M))
    check("Cargo.toml 不再依赖 muda",
          not re.search(r'^\s*muda\s*=', dep, re.M))

    # 2) 线程层面：托盘建在独立线程，不在主线程
    check("托盘线程独立启动", 'qz-tray' in src and ".spawn(" in src)

    # 3) 菜单必须同步返回，不能是模态等待
    check("TrackPopupMenu 带 TPM_RETURNCMD",
          "TPM_RETURNCMD" in src and "TrackPopupMenu" in src)
    check("菜单项走 ID 判别的 match，不依赖全局回调",
          "ID_SHOW" in src and "ID_QUIT" in src)

    # 4) 退出必须真摘图标
    check("退出真的调 Shell_NotifyIcon(NIM_DELETE)",
          "NIM_DELETE" in src)
    check("shutdown 走 PostMessage 而不是 sleep 了事",
          "WM_CLOSE" in src and "PostMessageW" in src)
    # 老实现是「sleep 一下就返回」，这里明确禁止
    check("shutdown 不靠固定 sleep 假装清理",
          not re.search(r"pub fn shutdown\(\)\s*\{\s*std::thread::sleep", src))

    # 5) 长时间运行的健壮性：explorer 重启 / 任务栏刷新后托盘不能失效
    #    这一组是实测「用久了打不开、点不了」的根因对应的护栏。
    check("图标句柄缓存复用（不反复 LoadImage 泄漏 GDI）",
          "TRAY_HICON" in src and "TRAY_HICON = load_app_icon()" in src)
    check("重建图标带 h_icon（否则 explorer 重启后变空白图标）",
          re.search(r"fn make_nid[\s\S]*?nid\.h_icon\s*=\s*unsafe\s*\{\s*TRAY_HICON\s*\}", src) is not None)
    check("TaskbarCreated 走完整重装（删→加→SETVERSION）",
          re.search(r"taskbar_created[\s\S]{0,200}?reinstall_icon\(", src) is not None
          and "NIM_SETVERSION" in src)
    check("有 60s 心跳兜底（TaskbarCreated 没来也能恢复图标）",
          "SetTimer" in src and "WM_TIMER" in src
          and re.search(r"WM_TIMER[\s\S]{0,120}?ensure_icon\(", src) is not None)
    check("心跳探测用 NIM_MODIFY，失败才重装",
          "NIM_MODIFY" in src
          and re.search(r"fn ensure_icon[\s\S]{0,300}?NIM_MODIFY[\s\S]{0,200}?reinstall_icon\(", src) is not None)
    check("退出时停心跳定时器（不空转）",
          src.count("KillTimer(hwnd, TRAY_TIMER_ID)") >= 2)
    # 隐藏窗口停了重绘时，托盘动作必须主动唤醒 egui，否则 update 里的 try_recv 跑不到
    check("托盘动作主动 request_repaint（隐藏窗口可唤醒）",
          "CTX" in src and "attach_context" in src
          and "tx.try_send(())" in src and "while wake_rx.recv().is_ok()" in src
          and "ctx.request_repaint()" in src
          and re.search(r"fn send\([\s\S]{0,300}?wake\(\)", src) is not None)
    check("重复启动唤醒也走 wake（不靠被动重绘）",
          re.search(r"WM_QZ_ACTIVATE[\s\S]{0,400}?wake\(\)", src) is not None)

    # 6) exe 必须带资源节（图标）
    if os.path.exists(EXE):
        secs = sec_names(EXE)
        check("exe 带 .rsrc 节（图标已嵌入）", ".rsrc" in secs, f"节：{secs}")
    else:
        check("exe 带 .rsrc 节（图标已嵌入）", False, "exe 还没编，先跑交叉编译")

    print()
    bad = [r for r in RESULTS if not r[1]]
    for n, ok, d in RESULTS:
        if not ok:
            print(f"  未通过：{n} {d}")
    print(f"总结果：{'PASS' if not bad else 'FAIL'}  ({len(RESULTS)-len(bad)}/{len(RESULTS)})")
    return 0 if not bad else 1


if __name__ == "__main__":
    sys.exit(main())
