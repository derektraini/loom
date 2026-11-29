#!/usr/bin/env python3
"""Draw Loom's letter-mark icon (a woven L on an indigo tile) as a 1024 px PNG with the standard
library only, so the bundle needs no image tools beyond macOS's own `sips` and `iconutil`."""
import struct, sys, zlib

N = 1024

def lerp(a, b, t):
    return a + (b - a) * t

def rounded(x, y, x0, y0, x1, y1, r):
    """Signed distance (negative inside) to a rounded rectangle."""
    cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
    hx, hy = (x1 - x0) / 2 - r, (y1 - y0) / 2 - r
    dx, dy = abs(x - cx) - hx, abs(y - cy) - hy
    ox, oy = max(dx, 0), max(dy, 0)
    return (ox * ox + oy * oy) ** 0.5 + min(max(dx, dy), 0) - r

def cover(d):
    return min(1.0, max(0.0, 0.5 - d))

def main(path):
    rows = bytearray()
    bars = [(300, 250, 404, 774), (300, 670, 724, 774)]          # the L: stem and foot
    threads = [(460, 250, 512, 610), (566, 250, 618, 610), (672, 250, 724, 610)]  # warp threads
    weft = [(430, 330, 754, 370), (430, 440, 754, 480), (430, 550, 754, 590)]
    for y in range(N):
        rows.append(0)
        for x in range(N):
            tile = cover(rounded(x + 0.5, y + 0.5, 100, 100, 924, 924, 190))
            t = y / N
            r, g, b = lerp(98, 62, t), lerp(92, 54, t), lerp(214, 160, t)
            a = tile
            ink = max(cover(rounded(x + 0.5, y + 0.5, *bx, 26)) for bx in bars)
            warp = max(cover(rounded(x + 0.5, y + 0.5, *bx, 26)) for bx in threads) * 0.55
            wf = max(cover(rounded(x + 0.5, y + 0.5, *bx, 20)) for bx in weft) * 0.8
            m = max(ink, warp, wf)
            r, g, b = lerp(r, 250, m), lerp(g, 249, m), lerp(b, 255, m)
            rows += bytes((int(r), int(g), int(b), int(a * 255)))
    def chunk(kind, data):
        c = struct.pack(">I", len(data)) + kind + data
        return c + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", N, N, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(bytes(rows), 9)) + chunk(b"IEND", b"")
    open(path, "wb").write(png)

if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "icon.png")
