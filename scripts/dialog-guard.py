#!/usr/bin/env python3
"""连接确认框护栏：锁住两个反复复发的 bug。

1) 信任勾选状态必须跨帧存在 State 里。
   曾经写成 views::incoming::show 的局部变量 trust=false，每帧重置：
   点一下这帧显示对勾，下一帧就没了；点「接受」时（另一个帧）读到的
   永远是 false，信任设备从来没真正保存过 —— 用户报「框点不了」。

2) 「拒绝/接受」按钮不能压在信任行上。
   曾经 DIALOG 高 208，信任行底 top+166，按钮顶 top+160，重叠 6px，
   视觉上按钮压住信任文字 —— 用户报「UI 错位」。

用法：python3 scripts/dialog-guard.py
"""

import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
INCOMING = os.path.join(ROOT, "client/native/src/views/incoming.rs")
APP = os.path.join(ROOT, "client/native/src/app.rs")

results = []


def check(name, ok, detail=""):
    results.append((name, bool(ok)))
    print(f"  [{'PASS' if ok else 'FAIL'}] {name}" + (f" — {detail}" if detail else ""))


def main():
    with open(INCOMING, encoding="utf-8") as f:
        src = f.read()
    with open(APP, encoding="utf-8") as f:
        app = f.read()

    print("== 连接确认框护栏 ==")

    # --- bug 1：trust 状态跨帧 ---
    check("State 有 incoming_trust 字段",
          re.search(r"pub incoming_trust:\s*bool", app) is not None)
    check("State::new 初始化 incoming_trust",
          re.search(r"incoming_trust:\s*false", app) is not None)
    # show() 开头必须从 st 读，不能是裸的 let mut trust = false
    check("对话框从 State 读 trust（不是每帧 false）",
          re.search(r"let mut trust\s*=\s*st\.incoming_trust", src) is not None
          and re.search(r"let mut trust\s*=\s*false\s*;", src) is None)
    # 点击后必须写回 State
    check("点击信任框后写回 State",
          re.search(r"if tresp\.clicked\(\)\s*\{[\s\S]{0,200}?st\.incoming_trust\s*=\s*trust", src) is not None)
    # 新请求进来要重置，避免残留
    net = os.path.join(ROOT, "client/native/src/net_task.rs")
    with open(net, encoding="utf-8") as f:
        net_src = f.read()
    check("新请求重置 incoming_trust",
          re.search(r"st\.incoming_trust\s*=\s*false[\s\S]{0,80}?st\.incoming\s*=\s*Some", net_src) is not None)

    # --- bug 2：按钮不与信任行重叠 ---
    m = re.search(r"const DIALOG:\s*Vec2\s*=\s*Vec2::new\([\d.]+\s*,\s*([\d.]+)\)", src)
    h = float(m.group(1)) if m else 0.0
    check("对话框高度足够（>= 232）", h >= 232.0, f"当前 {h}")

    # 按钮 top = DIALOG.y - 48；信任行底 = 100+32+8+26 = 166。要求留 >= 8px 缝
    btn_top = h - 48.0
    trust_bottom = 100.0 + 32.0 + 8.0 + 26.0
    check("按钮顶端在信任行下方（不重叠）",
          btn_top >= trust_bottom + 8.0,
          f"按钮顶 {btn_top:.0f} vs 信任行底 {trust_bottom:.0f}")

    # --- 被控端「等待接入」状态可视化 ---
    net = os.path.join(ROOT, "client/native/src/net_task.rs")
    with open(net, encoding="utf-8") as f:
        net_src = f.read()
    home_src_path = os.path.join(ROOT, "client/native/src/views/home.rs")
    with open(home_src_path, encoding="utf-8") as f:
        home_src = f.read()

    check("State 有 host_wait 字段",
          re.search(r"pub host_wait:\s*Option<HostWait>", app) is not None)
    check("接受连接时写入等待状态",
          re.search(r"host_wait\s*=\s*Some\(crate::app::HostWait", net_src) is not None)
    check("接受连接时切回首页让卡片可见",
          re.search(r"st\.view\s*=\s*crate::app::View::Home", net_src) is not None)
    check("切中继时更新阶段文案",
          re.search(r"w\.stage\s*=[\s\S]{0,80}?中继", net_src) is not None)
    check("真连上后清除等待状态",
          re.search(r"st\.host_wait\s*=\s*None", net_src) is not None)
    check("超时/结束后清理等待状态",
          net_src.count("st.host_wait = None") >= 3,
          f"清理点 {net_src.count('st.host_wait = None')} 处")
    check("首页渲染被控端等待卡",
          "host_wait_card(ui, st)" in home_src and "fn host_wait_card" in home_src)
    check("等待时界面持续重绘（进度条能动）",
          re.search(r"st\.host_wait\.is_some\(\)[\s\S]{0,80}?request_repaint_after", net_src) is not None)

    ok = all(v for _, v in results)
    print(f"\n总结果：{sum(1 for _, v in results if v)}/{len(results)} "
          + ("全部通过" if ok else "有失败"))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
