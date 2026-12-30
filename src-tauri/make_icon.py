"""生成 InlayLyric 瓷墨双行应用图标（多尺寸 PNG + 多帧 ICO，4x4 超采样抗锯齿）。"""

import math
import os
import struct
import sys
import zlib


def clamp(v, lo=0.0, hi=1.0):
    return lo if v < lo else (hi if v > hi else v)


def sdf_round_rect(px, py, x0, y0, x1, y1, r):
    cx = (x0 + x1) * 0.5
    cy = (y0 + y1) * 0.5
    hx = (x1 - x0) * 0.5 - r
    hy = (y1 - y0) * 0.5 - r
    qx = abs(px - cx) - hx
    qy = abs(py - cy) - hy
    return math.hypot(max(qx, 0.0), max(qy, 0.0)) + min(max(qx, qy), 0.0) - r


def blend(dst, src):
    sr, sg, sb, sa = src
    dr, dg, db, da = dst
    out_a = sa + da * (1.0 - sa)
    if out_a <= 1e-6:
        return (0.0, 0.0, 0.0, 0.0)
    out_r = (sr * sa + dr * da * (1.0 - sa)) / out_a
    out_g = (sg * sa + dg * da * (1.0 - sa)) / out_a
    out_b = (sb * sa + db * da * (1.0 - sa)) / out_a
    return (out_r, out_g, out_b, out_a)


def sample(nx, ny, small):
    # 坐标空间归一化到 0..64
    x = nx * 64.0
    y = ny * 64.0

    # 1. 深烟熏黑玻璃圆角方底（#353841 -> #191B20）
    d_bg = sdf_round_rect(x, y, 2.0, 2.0, 62.0, 62.0, 15.0)
    if d_bg > 0.0:
        return (0.0, 0.0, 0.0, 0.0)

    t = clamp((y - 2.0) / 60.0)
    r = (53.0 + (25.0 - 53.0) * t) / 255.0
    g = (56.0 + (27.0 - 56.0) * t) / 255.0
    b = (65.0 + (32.0 - 65.0) * t) / 255.0
    col = (r, g, b, 1.0)

    # 2. 细腻外圈内高光描边（小尺寸略加粗保持轮廓清晰）
    rim_w = 2.4 if small else 1.5
    if d_bg >= -rim_w:
        rim_a = 0.22 if small else 0.15
        col = blend(col, (1.0, 1.0, 1.0, rim_a))

    # 3. 温润白瓷双行歌词胶囊 + 右下节拍点（#FAF9F6）
    ivory = (250.0 / 255.0, 249.0 / 255.0, 246.0 / 255.0)

    if small:
        # 16/24px 托盘小尺寸略微加粗，保证低像素下依然锐利
        d_top = sdf_round_rect(x, y, 12.5, 18.5, 51.5, 30.0, 5.75)
        d_bot = sdf_round_rect(x, y, 12.5, 34.5, 37.5, 45.0, 5.25)
        d_dot = math.hypot(x - 46.2, y - 39.75) - 5.2
    else:
        d_top = sdf_round_rect(x, y, 13.0, 20.0, 51.0, 30.0, 5.0)
        d_bot = sdf_round_rect(x, y, 13.0, 35.0, 38.0, 44.0, 4.5)
        d_dot = math.hypot(x - 46.5, y - 39.5) - 4.5

    if d_top <= 0.0:
        col = blend(col, (ivory[0], ivory[1], ivory[2], 1.0))
    if d_bot <= 0.0:
        col = blend(col, (ivory[0], ivory[1], ivory[2], 0.38 if small else 0.34))
    if d_dot <= 0.0:
        col = blend(col, (ivory[0], ivory[1], ivory[2], 0.80 if small else 0.72))

    return col


def png_bytes(size):
    small = size <= 24
    ss = 4
    inv_ss2 = 1.0 / (ss * ss)
    rows = bytearray()
    for y in range(size):
        rows.append(0)
        for x in range(size):
            ar = ag = ab = aa = 0.0
            for sy in range(ss):
                ny = (y + (sy + 0.5) / ss) / size
                for sx in range(ss):
                    nx = (x + (sx + 0.5) / ss) / size
                    cr, cg, cb, ca = sample(nx, ny, small)
                    ar += cr * ca
                    ag += cg * ca
                    ab += cb * ca
                    aa += ca
            aa *= inv_ss2
            if aa <= 1e-6:
                rows.extend(b"\x00\x00\x00\x00")
            else:
                rr = int(clamp((ar * inv_ss2) / aa) * 255.0 + 0.5)
                gg = int(clamp((ag * inv_ss2) / aa) * 255.0 + 0.5)
                bb = int(clamp((ab * inv_ss2) / aa) * 255.0 + 0.5)
                a8 = int(clamp(aa) * 255.0 + 0.5)
                rows.extend(bytes((rr, gg, bb, a8)))

    def chunk(tag, data):
        return (
            struct.pack(">I", len(data))
            + tag
            + data
            + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
        )

    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(bytes(rows), 9))
        + chunk(b"IEND", b"")
    )


def build_ico(sizes):
    frames = [(s, png_bytes(s)) for s in sizes]
    header = struct.pack("<HHH", 0, 1, len(frames))
    offset = 6 + 16 * len(frames)
    entries = bytearray()
    blobs = bytearray()
    for s, data in frames:
        dim = 0 if s >= 256 else s
        entries.extend(struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset))
        blobs.extend(data)
        offset += len(data)
    return header + bytes(entries) + bytes(blobs)


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(__file__), "icons")
    os.makedirs(out, exist_ok=True)
    for size, name in [(32, "32x32.png"), (128, "128x128.png"), (256, "128x128@2x.png")]:
        with open(os.path.join(out, name), "wb") as f:
            f.write(png_bytes(size))
    with open(os.path.join(out, "icon.ico"), "wb") as f:
        f.write(build_ico([16, 24, 32, 48, 64, 256]))
    print("icons written", out)


if __name__ == "__main__":
    main()
