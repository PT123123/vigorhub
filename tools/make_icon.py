#!/usr/bin/env python3
"""生成「VigorHub」应用图标，纯标准库实现（zlib + struct，不需要 Pillow）。

图案：深色圆角方块 + 一条明亮的心电波形（青绿 → 蓝渐变 + 柔光），与深色 UI 呼应。

产物：
  assets/app.ico        多尺寸 ICO（<=128 用 32bpp DIB，256 用 PNG），供 build.rs 内嵌 exe
  assets/icon-256.png   256px 预览图（README / 发布页用）
  assets/tray.rgba      32x32 原始 RGBA，供托盘 include_bytes! 直接使用

用法：python tools/make_icon.py
"""

import math
import pathlib
import struct
import zlib

ROOT = pathlib.Path(__file__).resolve().parents[1]
ASSETS = ROOT / "assets"
SIZES = [16, 24, 32, 48, 64, 128, 256]

# ---- 配色 ----
BG_TOP = (0x1E, 0x2B, 0x45)      # 左上，深蓝
BG_BOTTOM = (0x0B, 0x11, 0x1C)  # 右下，近黑
EDGE = (0x54, 0x6B, 0x94)       # 圆角边框高光
PULSE_A = (0x3E, 0xE0, 0xB0)    # 波形左端：青绿
PULSE_B = (0x63, 0x9B, 0xFF)    # 波形右端：蓝

# ---- 心电图折线（归一化 0..1 坐标）----
POLY = [
    (0.08, 0.52), (0.27, 0.52), (0.34, 0.42), (0.41, 0.52),
    (0.47, 0.52), (0.53, 0.25), (0.60, 0.77), (0.66, 0.52),
    (0.92, 0.52),
]


def clamp(v, lo=0.0, hi=1.0):
    return lo if v < lo else hi if v > hi else v


def lerp(a, b, t):
    return tuple(round(x + (y - x) * t) for x, y in zip(a, b))


def mix(base, over, alpha):
    alpha = clamp(alpha)
    return tuple(round(x + (y - x) * alpha) for x, y in zip(base, over))


def sd_round_box(x, y, radius=0.22, inset=0.02):
    """单位正方形内、带 inset 边距的圆角矩形有向距离（负数在内部）。"""
    half = 0.5 - inset
    qx = abs(x - 0.5) - (half - radius)
    qy = abs(y - 0.5) - (half - radius)
    return math.hypot(max(qx, 0.0), max(qy, 0.0)) + min(max(qx, qy), 0.0) - radius


def dist_segment(px, py, ax, ay, bx, by):
    vx, vy = bx - ax, by - ay
    wx, wy = px - ax, py - ay
    denom = vx * vx + vy * vy
    t = clamp((wx * vx + wy * vy) / denom) if denom else 0.0
    return math.hypot(px - (ax + t * vx), py - (ay + t * vy))


def pulse_distance(x, y):
    best = 10.0
    for (ax, ay), (bx, by) in zip(POLY, POLY[1:]):
        d = dist_segment(x, y, ax, ay, bx, by)
        if d < best:
            best = d
    return best


def render(size):
    """返回 size*size 的 RGBA 字节（straight alpha）。"""
    # 小尺寸线条加粗，避免 16px 下细到看不见
    line_w = 0.090 if size <= 24 else 0.072 if size <= 48 else 0.058
    half = line_w / 2.0
    px = 1.0 / size
    buf = bytearray()
    for iy in range(size):
        y = (iy + 0.5) * px
        for ix in range(size):
            x = (ix + 0.5) * px

            d_box = sd_round_box(x, y)
            cover = clamp(0.5 - d_box / px)  # 边缘 1px 抗锯齿

            # 背景：左上 → 右下渐变
            bg = lerp(BG_TOP, BG_BOTTOM, clamp((x + y) / 2.0))
            # 圆角内沿的一圈细高光
            edge = clamp((0.020 - abs(d_box + 0.010)) / px * 0.8)
            rgb = mix(bg, EDGE, edge * 0.75)

            d = pulse_distance(x, y)
            pulse = lerp(PULSE_A, PULSE_B, clamp(x))
            # 柔光 + 实线（距离场做 1px 平滑）
            glow = clamp((half + 0.055 - d) / px) * 0.20
            line = clamp((half - d) / px + 0.5)
            rgb = mix(rgb, pulse, glow * (1.0 - line))
            rgb = mix(rgb, pulse, line)

            buf += bytes((rgb[0], rgb[1], rgb[2], round(cover * 255)))
    return bytes(buf)


def png_bytes(size, rgba):
    raw = b"".join(
        b"\x00" + rgba[y * size * 4:(y + 1) * size * 4] for y in range(size)
    )

    def chunk(tag, data):
        return (
            struct.pack(">I", len(data))
            + tag
            + data
            + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
        )

    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)  # RGBA8
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


def dib_bytes(size, rgba):
    """32bpp DIB 图标条目：BITMAPINFOHEADER + bottom-up BGRA + 全 0 AND mask。"""
    header = struct.pack(
        "<IiiHHIIiiII",
        40, size, size * 2, 1, 32, 0, 0, 0, 0, 0, 0,
    )
    xor = bytearray()
    for y in range(size - 1, -1, -1):
        row = rgba[y * size * 4:(y + 1) * size * 4]
        for x in range(size):
            r, g, b, a = row[x * 4:x * 4 + 4]
            xor += bytes((b, g, r, a))
    stride = ((size + 31) // 32) * 4
    return bytes(header) + bytes(xor) + bytes(stride * size)


def build_ico(entries):
    """entries: [(size, bytes)] —— 按尺寸升序，首个条目是默认图标。"""
    out = struct.pack("<HHH", 0, 1, len(entries))
    offset = 6 + 16 * len(entries)
    directory = bytearray()
    payload = bytearray()
    for size, data in entries:
        wh = 0 if size >= 256 else size  # ICO 里 0 表示 256
        directory += struct.pack(
            "<BBBBHHII", wh, wh, 0, 0, 1, 32, len(data), offset + len(payload)
        )
        payload += data
    return bytes(out + directory + payload)


def main():
    ASSETS.mkdir(parents=True, exist_ok=True)
    images = {s: render(s) for s in SIZES}

    entries = []
    for s in SIZES:
        # 微软规范：小尺寸用 DIB，256 允许 PNG；混合写法兼容性最好
        entries.append((s, png_bytes(s, images[s]) if s >= 256 else dib_bytes(s, images[s])))

    (ASSETS / "app.ico").write_bytes(build_ico(entries))
    (ASSETS / "icon-256.png").write_bytes(png_bytes(256, images[256]))
    (ASSETS / "tray.rgba").write_bytes(images[32])

    print("generated:")
    for name in ("app.ico", "icon-256.png", "tray.rgba"):
        p = ASSETS / name
        print("  %-16s %7d bytes" % (name, p.stat().st_size))
    print("ico sizes:", ", ".join(str(s) for s, _ in entries))


if __name__ == "__main__":
    main()
