# Draws the LocalMinutes icons. Run: python3 make_icons.py <out dir>, then: npx tauri icon <out dir>/app-icon.png
import struct, sys, zlib

def png(path, w, h, px):
    raw = b"".join(b"\x00" + bytes(px[y * w * 4:(y + 1) * w * 4]) for y in range(h))
    def chunk(t, d):
        c = t + d
        return struct.pack(">I", len(d)) + c + struct.pack(">I", zlib.crc32(c) & 0xffffffff)
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))

def in_rrect(x, y, x0, y0, x1, y1, r):
    if x < x0 or x > x1 or y < y0 or y > y1:
        return False
    cx = min(max(x, x0 + r), x1 - r); cy = min(max(y, y0 + r), y1 - r)
    return (x - cx) ** 2 + (y - cy) ** 2 <= r * r

# Five waveform bars (relative heights), as fractions of the canvas.
BARS = [0.30, 0.58, 0.86, 0.58, 0.30]

def bars(u, v, span=0.62, width=0.085):
    n = len(BARS); gap = (span - n * width) / (n - 1); left = 0.5 - span / 2
    for i, hgt in enumerate(BARS):
        x0 = left + i * (width + gap)
        if in_rrect(u, v, x0, 0.5 - hgt / 2, x0 + width, 0.5 + hgt / 2, width / 2):
            return True
    return False

def render(size, fn, ss=4):
    px = bytearray(size * size * 4)
    for y in range(size):
        for x in range(size):
            acc = [0, 0, 0, 0]
            for sy in range(ss):
                for sx in range(ss):
                    r, g, b, a = fn((x + (sx + .5) / ss) / size, (y + (sy + .5) / ss) / size)
                    acc[0] += r * a; acc[1] += g * a; acc[2] += b * a; acc[3] += a
            n = ss * ss; a = acc[3] / n
            i = (y * size + x) * 4
            if a > 0:
                px[i:i + 4] = bytes([round(acc[0] / acc[3]), round(acc[1] / acc[3]), round(acc[2] / acc[3]), round(a)])
    return px

def app_icon(u, v):
    # macOS-style margin: the artwork is 80% of the canvas.
    m = 0.1
    if not in_rrect(u, v, m, m, 1 - m, 1 - m, 0.18):
        return (0, 0, 0, 0)
    uu = (u - m) / (1 - 2 * m); vv = (v - m) / (1 - 2 * m)
    if bars(uu, vv):
        return (255, 255, 255, 255)
    t = vv  # vertical gradient indigo
    return (round(79 - 30 * t), round(70 - 25 * t), round(229 - 50 * t), 255)

def tray_icon(u, v):
    return (0, 0, 0, 255) if bars(u, v, span=0.80, width=0.11) else (0, 0, 0, 0)

out = sys.argv[1]
png(f"{out}/app-icon.png", 1024, 1024, render(1024, app_icon, ss=2))
png(f"{out}/tray-template.png", 44, 44, render(44, tray_icon, ss=8))
print("ok")
