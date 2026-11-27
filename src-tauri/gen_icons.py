#!/usr/bin/env python3
"""Generates src-tauri/icons: 32x32.png, 128x128.png (RGBA 32-bit) and a real
Windows ICO binary (PNG-wrapped, Vista+ format). Dark-glass radial symbol."""

import struct
import zlib
from pathlib import Path

OUT = Path(__file__).resolve().parent / "icons"
OUT.mkdir(parents=True, exist_ok=True)

# dark-glass palette
BG_TOP = (16, 18, 26)
BG_BOT = (28, 32, 46)
RING = (64, 220, 190)  # emerald-teal
RING_HOT = (255, 179, 71)  # amber
CORE = (120, 235, 210)


def lerp(a, b, t):
    return tuple(int(a[i] + (b[i] - a[i]) * t) for i in range(3))


def pixel(px, py, size):
    """RGBA for one pixel of the radial symbol."""
    cx = cy = (size - 1) / 2
    dx = (px - cx) / (size / 2)
    dy = (py - cy) / (size / 2)
    r = (dx * dx + dy * dy) ** 0.5
    ang = (__import__("math").atan2(dy, dx) + 6.28318530718) % 6.28318530718

    # vertical dark-glass gradient background
    bg = lerp(BG_TOP, BG_BOT, py / max(1, size - 1))

    if r > 1.0:
        return bg + (0,)  # transparent outside circle

    # spoke pattern: 10 thin radial rays
    spoke = ang * 10.0 / 6.28318530718
    spoke_d = abs(spoke - round(spoke))
    on_spoke = spoke_d < 0.045 and 0.28 < r < 0.92

    # outer ring
    ring_d = abs(r - 0.86)
    on_ring = ring_d < 0.05
    # inner ring
    ring2_d = abs(r - 0.55)
    on_ring2 = ring2_d < 0.035
    # core dot
    on_core = r < 0.16

    alpha = int(255 * (1.0 - max(0.0, (r - 0.94) / 0.06))) if r > 0.94 else 255

    if on_core:
        col = CORE
    elif on_ring:
        col = RING_HOT if ang < 1.2 else RING
    elif on_ring2 or on_spoke:
        col = RING
    else:
        col = lerp(bg, RING, 0.10)  # faint glass tint
    return col + (alpha,)


def png_bytes(size):
    raw = bytearray()
    for y in range(size):
        raw.append(0)  # filter: none
        for x in range(size):
            raw.extend(pixel(x, y, size))

    def chunk(typ, data):
        c = struct.pack(">I", len(data)) + typ + data
        return c + struct.pack(">I", zlib.crc32(typ + data) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )


def ico_bytes():
    """Real ICO container holding the 32x32 PNG (PNG-wrapped icon entry)."""
    img32 = png_bytes(32)
    header = struct.pack("<HHH", 0, 1, 1)  # ICONDIR, 1 image
    entry = struct.pack(
        "<BBBBHHII", 32, 32, 0, 0, 1, 32, len(img32), 22
    )  # 6-byte dir + 16-byte entry
    return header + entry + img32


(OUT / "32x32.png").write_bytes(png_bytes(32))
(OUT / "128x128.png").write_bytes(png_bytes(128))
(OUT / "icon.ico").write_bytes(ico_bytes())
print("icons written:", [p.name for p in OUT.iterdir()])
