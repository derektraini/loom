#!/usr/bin/env python3
"""Draw Loom's Direction G (Multi-Filament Knot) app icon — two symmetric bundles of three parallel
silk filaments in Warm Linen and Cobalt-Soft interlacing at four over-under crossings on a Warm
Charcoal / Cobalt-Indigo macOS squircle — as a 1024 px PNG with the standard library only, so the
bundle needs no image tools beyond macOS's own `sips` and `iconutil`.

`--dev` draws Loom Dev's icon for scripts/dev.sh instead: the same emblem on an orange tile above
a DEV badge. `--small` draws the 16 and 32 px master with coalesced bold ribbon loops and deeper
crossing cutouts so the four over-under crossings stay unmistakable at small sizes."""
import math, struct, sys, zlib

N = 1024
INV_SQRT2 = math.sqrt(0.5)
HALF_PI = math.pi * 0.5


def lerp(a, b, t):
    return a + (b - a) * t


def clamp(x, a, b):
    return a if x < a else (b if x > b else x)


def smoothstep(edge0, edge1, x):
    t = clamp((x - edge0) / (edge1 - edge0), 0.0, 1.0)
    return t * t * (3.0 - 2.0 * t)


def rounded(x, y, x0, y0, x1, y1, r):
    """Signed distance (negative inside) to a rounded rectangle."""
    cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
    hx, hy = (x1 - x0) / 2 - r, (y1 - y0) / 2 - r
    dx, dy = abs(x - cx) - hx, abs(y - cy) - hy
    ox, oy = max(dx, 0.0), max(dy, 0.0)
    return (ox * ox + oy * oy) ** 0.5 + min(max(dx, dy), 0.0) - r


def cover(d):
    return min(1.0, max(0.0, 0.5 - d))


def rounded2(x, y, x0, y0, x1, y1, rl, rr):
    return rounded(x, y, x0, y0, x1, y1, rr if x > (x0 + x1) / 2 else rl)


def polygon(x, y, pts):
    d, s, j = float("inf"), 1.0, len(pts) - 1
    for i, (xi, yi) in enumerate(pts):
        xj, yj = pts[j]
        ex, ey, wx, wy = xj - xi, yj - yi, x - xi, y - yi
        t = max(0.0, min(1.0, (wx * ex + wy * ey) / (ex * ex + ey * ey)))
        d = min(d, (wx - ex * t) ** 2 + (wy - ey * t) ** 2)
        c1, c2, c3 = y >= yi, y < yj, ex * wy > ey * wx
        if (c1 and c2 and c3) or not (c1 or c2 or c3):
            s = -s
        j = i
    return s * d ** 0.5


def inset(pts, r):
    n = len(pts)
    turn = 1 if sum(pts[i][0] * pts[(i + 1) % n][1] - pts[(i + 1) % n][0] * pts[i][1] for i in range(n)) > 0 else -1

    def edge(a, b):
        ex, ey = b[0] - a[0], b[1] - a[1]
        nx, ny = -ey * turn / math.hypot(ex, ey), ex * turn / math.hypot(ex, ey)
        return nx, ny, nx * a[0] + ny * a[1] + r

    out = []
    for i in range(n):
        (ax, ay, ac), (bx, by, bc) = edge(pts[i - 1], pts[i]), edge(pts[i], pts[(i + 1) % n])
        det = ax * by - ay * bx
        out.append(((ac * by - bc * ay) / det, (ax * bc - bx * ac) / det))
    return out


def ellipse_signed_dist(u, v, a, b):
    """Exact signed Euclidean distance from (u, v) to the ellipse (u/a)^2 + (v/b)^2 = 1
    (negative inside, positive outside) via 3 Newton steps in the first quadrant."""
    x = abs(u)
    y = abs(v)
    t = math.atan2(a * y, b * x)
    ab2 = b * b - a * a
    for _ in range(3):
        st = math.sin(t)
        ct = math.cos(t)
        g = ab2 * st * ct + a * x * st - b * y * ct
        gp = ab2 * (ct * ct - st * st) + a * x * ct + b * y * st
        if gp > 1e-6:
            t -= g / gp
            if t < 0.0:
                t = 0.0
            elif t > HALF_PI:
                t = HALF_PI
    ex = a * math.cos(t)
    ey = b * math.sin(t)
    d = math.hypot(x - ex, y - ey)
    return -d if (x * x) / (a * a) + (y * y) / (b * b) < 1.0 else d


def write_png(path, rows):
    def chunk(kind, data):
        c = struct.pack(">I", len(data)) + kind + data
        return c + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    png = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", N, N, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(bytes(rows), 9))
        + chunk(b"IEND", b"")
    )
    with open(path, "wb") as f:
        f.write(png)


def blend(c, rgb, a):
    a = clamp(a, 0.0, 1.0)
    return (c[0] + (rgb[0] - c[0]) * a, c[1] + (rgb[1] - c[1]) * a, c[2] + (rgb[2] - c[2]) * a)


def screen_blend(c, rgb, a):
    a = clamp(a, 0.0, 1.0)
    return (
        c[0] + (255.0 - c[0]) * (rgb[0] / 255.0) * a,
        c[1] + (255.0 - c[1]) * (rgb[1] / 255.0) * a,
        c[2] + (255.0 - c[2]) * (rgb[2] / 255.0) * a,
    )


def dev_badge_shapes():
    """The dark-indigo DEV pill badge and its letters at the bottom of Loom Dev's tile."""
    badge = (272, 660, 752, 860)
    h, w, r = 120, 28, 7
    y0, y1, x = 700, 820, 351

    def d(px, py, x=x):
        return max(
            rounded2(px, py, x, y0, x + 96, y1, r, 48),
            -rounded2(px, py, x + w, y0 + w, x + 96 - w, y1 - w, 0, 48 - w),
        )

    letters = [((x, y0, x + 96, y1), d)]
    x += 96 + 23
    bars = [
        (x, y0, x + w, y1),
        (x, y0, x + 75, y0 + w),
        (x, (y0 + y1 - w) / 2, x + 67.5, (y0 + y1 + w) / 2),
        (x, y1 - w, x + 75, y1),
    ]
    letters.append(((x, y0, x + 75, y1), lambda px, py, bars=bars: min(rounded(px, py, *b, r) for b in bars)))
    x += 75 + 17
    foot = w * 0.55
    t = w * math.hypot(55.5 - foot, h) / h
    notch = y0 + h * (55.5 - t) / (55.5 - foot)
    v = inset(
        [
            (x, y0),
            (x + t, y0),
            (x + 55.5, notch),
            (x + 111 - t, y0),
            (x + 111, y0),
            (x + 55.5 + foot, y1),
            (x + 55.5 - foot, y1),
        ],
        r,
    )
    letters.append(((x, y0, x + 111, y1), lambda px, py, v=v: polygon(px, py, v) - r))
    return badge, letters


def paint_bundle(c, sd, sd_other, palette, params, is_over, shadow_rgb, shadow_alpha, small):
    """Paint one elliptical silk bundle (3 parallel filaments at full size, or 1 bold ribbon on
    --small) onto pixel color `c` given signed distance `sd` to this bundle and `sd_other` to the
    other bundle."""
    outer_rgb, mid_rgb, hi_rgb = palette
    ad = abs(sd)
    if is_over:
        sh_w = params["sh_w"]
        if ad < sh_w * 1.45:
            # Physical occlusion shadow cast onto the under-bundle at the four crossings only,
            # fading smoothly to zero well before the 45-degree symmetry diagonals (zero seam).
            under_mask = 1.0 - smoothstep(params["bundle_r"] * 0.85, params["bundle_r"] * 1.75, abs(sd_other))
            if under_mask > 0.002:
                sh = (1.0 - smoothstep(sh_w * 0.48, sh_w * 1.38, ad)) * shadow_alpha * under_mask
                if sh > 0.002:
                    c = blend(c, shadow_rgb, sh)

    if small:
        w_body = params["w_body"]
        body = cover(ad - w_body)
        if body > 0.0:
            sheen = math.exp(-(ad / (w_body * 0.52)) ** 2) * 0.45
            ribbon = blend(mid_rgb, hi_rgb, sheen)
            c = blend(c, ribbon, body)
        return c

    # Full-resolution: subtle luminous silk halo + 3 parallel filaments (outer, inner, center + hi).
    halo_r = params["halo_r"]
    if ad < halo_r:
        halo = math.exp(-(ad / (halo_r * 0.48)) ** 2) * 0.14
        if halo > 0.003:
            c = screen_blend(c, outer_rgb, halo)

    sep = params["sep"]
    w_side = params["w_side"]
    w_mid = params["w_mid"]
    w_hi = params["w_hi"]

    # Outer and inner parallel silk filaments.
    d_out = abs(sd - sep)
    if d_out < w_side + 1.5:
        ao = cover(d_out - w_side) * 0.90
        if ao > 0.0:
            c = blend(c, outer_rgb, ao)
    d_in = abs(sd + sep)
    if d_in < w_side + 1.5:
        ai = cover(d_in - w_side) * 0.90
        if ai > 0.0:
            c = blend(c, outer_rgb, ai)

    # Center primary silk filament + crisp specular highlight ridge.
    if ad < w_mid + 1.5:
        am = cover(ad - w_mid)
        if am > 0.0:
            c = blend(c, mid_rgb, am)
        ah = cover(ad - w_hi) * 0.85
        if ah > 0.0:
            c = blend(c, hi_rgb, ah)
    return c


def render(path, dev=False, small=False):
    tile_x0, tile_y0, tile_x1, tile_y1, tile_r = 100.0, 100.0, 924.0, 924.0, 186.0
    tile_span = tile_x1 - tile_x0
    if dev:
        emblem_span = tile_span * 0.72
        cx, cy = 512.0, 388.0
    else:
        emblem_span = tile_span
        cx, cy = 512.0, 512.0

    # Geometry follows Direction G (Multi-Filament Knot) scaled to emblem_span (216-unit reference).
    unit = emblem_span / 216.0
    if small:
        rx = 72.0 * unit
        ry = 39.5 * unit
        params = {
            "w_body": 11.2 * unit,
            "bundle_r": 12.0 * unit,
            "sh_w": 18.5 * unit,
        }
        cull_pad = params["sh_w"] * 1.55
    else:
        rx = 70.0 * unit
        ry = 37.0 * unit
        params = {
            "sep": 6.5 * unit,
            "w_side": 1.85 * unit,
            "w_mid": 2.65 * unit,
            "w_hi": 0.92 * unit,
            "halo_r": 16.0 * unit,
            "bundle_r": 10.5 * unit,
            "sh_w": 13.5 * unit,
        }
        cull_pad = max(params["sh_w"] * 1.55, params["halo_r"] + 2.0)

    # Coarse bounding ellipse for fast culling outside the knot band.
    rx_out, ry_out = rx + cull_pad, ry + cull_pad
    rx_in, ry_in = max(1.0, rx - cull_pad), max(1.0, ry - cull_pad)
    inv_rx_out2, inv_ry_out2 = 1.0 / (rx_out * rx_out), 1.0 / (ry_out * ry_out)
    inv_rx_in2, inv_ry_in2 = 1.0 / (rx_in * rx_in), 1.0 / (ry_in * ry_in)

    # DESIGN.md Warm Linen & Cobalt-Indigo tokens (or warm cream/amber on orange for --dev).
    if dev:
        glow_rgb = (255, 215, 155)
        rim_rgb = (255, 245, 230)
        shadow_rgb = (98, 34, 4)
        shadow_alpha = 0.72 if small else 0.56
        # Bundle 1 (+45°): Warm White; Bundle 2 (-45°): Soft Amber-Cream
        pal1 = ((255, 234, 206), (255, 252, 246), (255, 255, 255))
        pal2 = ((255, 206, 148), (255, 232, 198), (255, 250, 240))
    else:
        glow_rgb = (132, 158, 255)  # indigo-soft #849eff
        rim_rgb = (236, 234, 230)   # ink-dark #eceae6 (Warm Linen)
        shadow_rgb = (9, 11, 34)
        shadow_alpha = 0.88 if small else 0.74
        # Bundle 1 (+45°): Warm Linen (#faf8f4 / #c8d5fa / #ffffff)
        pal1 = ((200, 213, 250), (250, 248, 244), (255, 255, 255))
        # Bundle 2 (-45°): Cobalt-Soft (#849eff lifted to #92acff / #5f7df2 / #eef3ff)
        pal2 = ((95, 125, 242), (146, 172, 255), (238, 243, 255))

    rad_cx, rad_cy = 512.0, tile_y0 + tile_span * 0.45
    rad_r = tile_span * 0.58
    badge, letters = dev_badge_shapes() if dev else (None, None)

    rows = bytearray()
    for y in range(N):
        rows.append(0)
        py = y + 0.5
        t = clamp((py - tile_y0) / tile_span, 0.0, 1.0)
        if dev:
            bg = (lerp(236, 200, t), lerp(124, 62, t), lerp(14, 0, t))
        else:
            # Warm Charcoal / Cobalt-Indigo tile ground (#282735 -> #1b1a23 -> #111016).
            if t < 0.52:
                u = t / 0.52
                bg = (lerp(40, 27, u), lerp(39, 26, u), lerp(53, 35, u))
            else:
                u = (t - 0.52) / 0.48
                bg = (lerp(27, 17, u), lerp(26, 16, u), lerp(35, 22, u))

        dy = py - cy
        ady = abs(dy)
        top_rim = (1.0 - t / 0.28) * 0.22 if t < 0.28 else 0.0
        bot_sh = ((t - 0.72) / 0.28) * 0.18 if t > 0.72 else 0.0

        for x in range(N):
            px = x + 0.5
            d_tile = rounded(px, py, tile_x0, tile_y0, tile_x1, tile_y1, tile_r)
            a = cover(d_tile)
            if a <= 0.0:
                rows += b"\x00\x00\x00\x00"
                continue

            # Tile ground + Cobalt-Indigo central ambient glow.
            c = bg
            rd = math.hypot(px - rad_cx, py - rad_cy) / rad_r
            if rd < 1.0:
                g = (1.0 - rd) * (1.0 - rd)
                c = screen_blend(c, glow_rgb, g * (0.20 if dev else 0.24))

            # Subtle macOS squircle inner rim highlight and hairline border.
            if d_tile > -12.0:
                # 4 px outer hairline + 7 px soft top/bottom specular rim.
                if d_tile > -4.5:
                    ha = cover(-d_tile - 3.5) if d_tile < -3.5 else 1.0
                    c = blend(c, rim_rgb, (1.0 - ha) * 0.10 if d_tile < -3.5 else 0.10)
                if d_tile > -9.0:
                    rim_band = 1.0 - smoothstep(2.0, 9.0, -d_tile)
                    if top_rim > 0.0:
                        c = blend(c, rim_rgb, top_rim * rim_band)
                    elif bot_sh > 0.0:
                        c = blend(c, (0.0, 0.0, 0.0), bot_sh * rim_band)

            # Rotate (dx, dy) into Bundle 1 (+45°) and Bundle 2 (-45°) local ellipse frames.
            dx = px - cx
            adx = abs(dx)
            u1 = (dx + dy) * INV_SQRT2
            v1 = (-dx + dy) * INV_SQRT2
            u2 = (dx - dy) * INV_SQRT2
            v2 = (dx + dy) * INV_SQRT2

            # Fast coarse-ellipse cull for each bundle.
            near1 = (u1 * u1 * inv_rx_out2 + v1 * v1 * inv_ry_out2 <= 1.0) and (
                u1 * u1 * inv_rx_in2 + v1 * v1 * inv_ry_in2 >= 1.0
            )
            near2 = (u2 * u2 * inv_rx_out2 + v2 * v2 * inv_ry_out2 <= 1.0) and (
                u2 * u2 * inv_rx_in2 + v2 * v2 * inv_ry_in2 >= 1.0
            )

            if near1 or near2:
                sd1 = ellipse_signed_dist(u1, v1, rx, ry) if near1 else 1e6
                sd2 = ellipse_signed_dist(u2, v2, rx, ry) if near2 else 1e6
                # Four symmetric over-under crossings:
                # Top & Bottom quadrants (|dy| > |dx|): Bundle 1 (Warm Linen) OVER Bundle 2 (Cobalt-Soft).
                # Left & Right quadrants (|dx| >= |dy|): Bundle 2 (Cobalt-Soft) OVER Bundle 1 (Warm Linen).
                if ady > adx:
                    if near2:
                        c = paint_bundle(c, sd2, sd1, pal2, params, False, shadow_rgb, shadow_alpha, small)
                    if near1:
                        c = paint_bundle(c, sd1, sd2, pal1, params, True, shadow_rgb, shadow_alpha, small)
                else:
                    if near1:
                        c = paint_bundle(c, sd1, sd2, pal1, params, False, shadow_rgb, shadow_alpha, small)
                    if near2:
                        c = paint_bundle(c, sd2, sd1, pal2, params, True, shadow_rgb, shadow_alpha, small)

            # Loom Dev pill badge on top of the lower portion of the tile.
            if dev:
                ba = cover(rounded(px, py, *badge, 100.0))
                if ba > 0.0:
                    c = blend(c, (18, 19, 61), ba)
                    la = max(
                        (
                            cover(f(px, py))
                            for (lx0, ly0, lx1, ly1), f in letters
                            if lx0 - 1 < px < lx1 + 1 and ly0 - 1 < py < ly1 + 1
                        ),
                        default=0.0,
                    )
                    if la > 0.0:
                        c = blend(c, (250, 249, 255), la)

            rows += bytes(
                (
                    int(clamp(c[0], 0, 255)),
                    int(clamp(c[1], 0, 255)),
                    int(clamp(c[2], 0, 255)),
                    int(a * 255),
                )
            )
    write_png(path, rows)


if __name__ == "__main__":
    args = sys.argv[1:]
    small = "--small" in args
    dev = "--dev" in args
    rest = [a for a in args if a not in ("--small", "--dev")]
    default = "icon-dev.png" if dev else "icon.png"
    render(rest[0] if rest else default, dev=dev, small=small)
