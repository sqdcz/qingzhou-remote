#!/usr/bin/env python3
"""生成轻舟远程的应用图标（纯标准库 + zlib，不依赖 Pillow）。

图形逻辑与 client/ui/brand.css 里的 logo 一致：一条船体 + 一道波纹，
反白描边画在品牌蓝的圆角方块上。

产出（写入 client/shell/icons/）：
    32x32.png / 128x128.png / 128x128@2x.png (=256)
    icon.png (512) / icon.ico (16/32/48/64/128/256) / icon.icns (16~512)

缩略尺寸直接靠超采样缩小，小尺寸会自动变实，不需要单独画。
"""

import os
import struct
import zlib

OUT = os.path.join(os.path.dirname(__file__), "..", "client", "shell", "icons")

BLUE_TOP = (61, 123, 245)      # #3d7bf5
BLUE_BOTTOM = (33, 89, 216)    # #2159d8
WHITE = (255, 255, 255)
SS = 4                          # 超采样倍数（小图靠放大内部渲染尺寸获得）


# ---------------------------------------------------------------- 几何
def hull_path():
    """船体：上沿是略微上翘的甲板，下沿是弯度更大的船底，右侧收成船首尖。

    起点在甲板右端，顺时针走：甲板 -> 船首尖 -> 船底 -> 回到甲板左端。
    """
    return [
        ("M", 20.4, 9.2),
        ("C", 16.0, 10.2, 11.0, 10.8, 6.4, 11.0),   # 甲板（向左）
        ("C", 7.2, 13.2, 10.2, 14.4, 13.8, 14.4),   # 船底（向左到最低点）
        ("C", 17.2, 14.4, 20.0, 12.6, 20.4, 9.2),   # 船首尖（向上收）
        ("Z",),
    ]


def wave_path():
    """波纹：两段对称的正弦，视觉上托住船体。"""
    return [
        ("M", 5.0, 19.8),
        ("C", 7.8, 19.8, 8.0, 18.4, 10.8, 18.4),
        ("C", 13.6, 18.4, 13.8, 19.8, 16.6, 19.8),
        ("C", 17.7, 19.8, 18.5, 19.5, 19.1, 19.1),
    ]


def flatten(ops):
    """把路径展平成折线点列（贝塞尔按 24 段采样，视觉上足够）。"""
    pts, cur, start = [], (0.0, 0.0), (0.0, 0.0)
    for op in ops:
        c = op[0]
        if c == "M":
            cur = (op[1], op[2])
            start = cur
            pts.append(cur)
        elif c == "L":
            cur = (op[1], op[2])
            pts.append(cur)
        elif c == "C":
            p0 = cur
            p1, p2, p3 = (op[1], op[2]), (op[3], op[4]), (op[5], op[6])
            for i in range(1, 25):
                t = i / 24.0
                u = 1 - t
                x = u * u * u * p0[0] + 3 * u * u * t * p1[0] + 3 * u * t * t * p2[0] + t * t * t * p3[0]
                y = u * u * u * p0[1] + 3 * u * u * t * p1[1] + 3 * u * t * t * p2[1] + t * t * t * p3[1]
                pts.append((x, y))
            cur = p3
    return pts


def seg_dist(px, py, ax, ay, bx, by):
    dx, dy = bx - ax, by - ay
    L = dx * dx + dy * dy
    if L <= 1e-12:
        return ((px - ax) ** 2 + (py - ay) ** 2) ** 0.5
    t = max(0.0, min(1.0, ((px - ax) * dx + (py - ay) * dy) / L))
    return ((px - ax - t * dx) ** 2 + (py - ay - t * dy) ** 2) ** 0.5


def in_poly(px, py, pts):
    inside = False
    j = len(pts) - 1
    for i in range(len(pts)):
        xi, yi = pts[i]
        xj, yj = pts[j]
        if (yi > py) != (yj > py):
            if px < (xj - xi) * (py - yi) / (yj - yi) + xi:
                inside = not inside
        j = i
    return inside


def dist_to_polyline(px, py, pts):
    d = 1e9
    for i in range(len(pts) - 1):
        d = min(d, seg_dist(px, py, pts[i][0], pts[i][1], pts[i + 1][0], pts[i + 1][1]))
    return d


# ---------------------------------------------------------------- 画布
def render(size):
    """返回 RGBA bytes（size×size）。坐标基准是 24×24 的设计稿。

    做法：先在 SS 倍分辨率上做二进制遮盖（在不在形内），
    再按 SS×SS 盒式滤波降采样，天然得到抗锯齿边缘。
    每一步都是逐行扫描 + 折线段 AABB 预筛，512px 也在秒级完成。
    """
    W = H = size
    # 小图标在 24 单位坐标系里特征只有 1~2 像素宽，必须加超采样才不糊
    S = 8 if size <= 64 else (6 if size <= 128 else 4)
    BW, BH = W * S, H * S
    hull = flatten(hull_path())
    wave = flatten(wave_path())
    pad = 1.4 / 24.0
    radius = 5.0 / 24.0

    hull_segs = [(hull[k], hull[k + 1]) for k in range(len(hull) - 1)]
    wave_segs = [(wave[k], wave[k + 1]) for k in range(len(wave) - 1)]
    lo_x = min(p[0] for p in hull + wave) - 2.6
    hi_x = max(p[0] for p in hull + wave) + 2.6
    lo_y = min(p[1] for p in hull + wave) - 2.6
    hi_y = max(p[1] for p in hull + wave) + 2.6

    def near(px, py, segs, reach):
        best = 1e9
        for (ax, ay), (bx, by) in segs:
            if px < min(ax, bx) - reach or px > max(ax, bx) + reach:
                continue
            if py < min(ay, by) - reach or py > max(ay, by) + reach:
                continue
            d = seg_dist(px, py, ax, ay, bx, by)
            if d < best:
                best = d
        return best

    def shape(px, py):
        """该点是否属于白色图形，返回遮盖强度 0/0.35/1"""
        if in_poly(px, py, hull):
            return 1.0
        d = near(px, py, hull_segs, 2.2)
        if d < 2.2:
            return 1.0
        d = near(px, py, wave_segs, 2.0)
        if d < 1.75:
            return 1.0
        return 0.0

    # 1) 高分辨率遮盖
    mask = bytearray(BW * BH)
    for sy in range(BH):
        py = (sy + 0.5) / BH * 24.0
        row = sy * BW
        if py < lo_y or py > hi_y:
            continue
        for sx in range(BW):
            px = (sx + 0.5) / BW * 24.0
            if px < lo_x or px > hi_x:
                continue
            if shape(px, py) > 0:
                mask[row + sx] = 1

    # 2) 盒式降采样 + 背景渐变着色
    buf = bytearray(W * H * 4)
    n = float(S * S)
    for oy in range(H):
        for ox in range(W):
            # 圆角方块：在 0..1 归一化坐标里判定
            ux = (ox + 0.5) / W
            uy = (oy + 0.5) / H
            cx = min(max(ux, pad + radius), 1 - pad - radius)
            cy = min(max(uy, pad + radius), 1 - pad - radius)
            dx, dy = ux - cx, uy - cy
            if dx * dx + dy * dy > radius * radius:
                continue
            if ux < pad or ux > 1 - pad or uy < pad or uy > 1 - pad:
                continue
            hit = 0
            for sy in range(S):
                base = (oy * S + sy) * BW + ox * S
                hit += sum(mask[base:base + S])
            cover = hit / n
            c = [BLUE_TOP[i] + (BLUE_BOTTOM[i] - BLUE_TOP[i]) * uy for i in range(3)]
            c = [c[i] + (WHITE[i] - c[i]) * cover for i in range(3)]
            k = (oy * W + ox) * 4
            buf[k] = int(c[0])
            buf[k + 1] = int(c[1])
            buf[k + 2] = int(c[2])
            buf[k + 3] = 255
    return bytes(buf), W, H


# ---------------------------------------------------------------- 编码
def png_bytes(rgba, w, h):
    raw = bytearray()
    for y in range(h):
        raw.append(0)
        raw += rgba[y * w * 4:(y + 1) * w * 4]

    def chunk(tag, data):
        c = struct.pack(">I", len(data)) + tag + data
        return c + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr)
            + chunk(b"IDAT", zlib.compress(bytes(raw), 9)) + chunk(b"IEND", b""))


def ico_bytes(images):
    """images: [(size, png_bytes)]，PNG 压缩的 ICO（Vista+ 支持）"""
    head = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    entries, body = b"", b""
    for size, data in images:
        s = 0 if size >= 256 else size
        entries += struct.pack("<BBBBHHII", s, s, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
        body += data
    return head + entries + body


def icns_bytes(images):
    """images: [(type_code, png_bytes)]"""
    body = b""
    for code, data in images:
        body += code + struct.pack(">I", len(data) + 8) + data
    return b"icns" + struct.pack(">I", len(body) + 8) + body


def main():
    os.makedirs(OUT, exist_ok=True)
    cache = {}

    def get(size):
        if size not in cache:
            cache[size] = png_bytes(*render(size))
        return cache[size]

    for name, size in [("32x32.png", 32), ("128x128.png", 128),
                       ("128x128@2x.png", 256), ("icon.png", 512)]:
        with open(os.path.join(OUT, name), "wb") as f:
            f.write(get(size))
        print("wrote", name, size)

    with open(os.path.join(OUT, "icon.ico"), "wb") as f:
        f.write(ico_bytes([(s, get(s)) for s in (16, 32, 48, 64, 128, 256)]))
    print("wrote icon.ico")

    mac = [(b"icp4", 16), (b"icp5", 32), (b"icp6", 64), (b"ic07", 128),
           (b"ic08", 256), (b"ic09", 512)]
    with open(os.path.join(OUT, "icon.icns"), "wb") as f:
        f.write(icns_bytes([(c, get(s)) for c, s in mac]))
    print("wrote icon.icns")


if __name__ == "__main__":
    main()
