"""Draws Luma's icon: a sleek four-point sparkle star (gold to orange, with
a soft glow and a bright centre) and two small sparkles, on a dark rounded
square. Writes assets/luma.ico (16-256 px) and assets/luma.png (256 px).
Pure Python (no Pillow): run with `python assets/make_icon.py`."""
import math, struct, zlib, os

BG = (0x12, 0x12, 0x14)
GOLD = (0xff, 0xd8, 0x7a)
ORANGE = (0xff, 0x5a, 0x3c)


def sparkle(x, y, cx, cy, r, p=0.52):
    """How far inside a concave four-point star (|dx|^p + |dy|^p <= r^p) a
    point is: > 0 inside."""
    dx, dy = abs(x - cx), abs(y - cy)
    s = (dx ** p + dy ** p) ** (1 / p)
    return r - s


def mix(a, b, t):
    return tuple(a[i] + (b[i] - a[i]) * t for i in range(3))


def shade(size, fx, fy):
    """Colour and alpha of one sample (fx, fy in 0..1)."""
    x, y = fx * size, fy * size
    # Rounded square.
    rad = size * 0.23
    qx = min(max(x, rad), size - rad)
    qy = min(max(y, rad), size - rad)
    if math.hypot(x - qx, y - qy) > rad:
        return (0, 0, 0), 0.0
    col = BG
    # Soft orange glow behind the big star.
    cx, cy = size * 0.47, size * 0.53
    g = math.hypot(x - cx, y - cy) / (size * 0.46)
    col = mix(col, ORANGE, max(0.0, 1 - g) ** 2 * 0.28)
    # Stars: (centre x, centre y, radius) as fractions of the size.
    for (sx, sy, sr) in ((0.47, 0.53, 0.36), (0.775, 0.235, 0.105), (0.215, 0.215, 0.055)):
        d = sparkle(x, y, sx * size, sy * size, sr * size)
        if d > 0:
            # Diagonal gradient across the icon: gold top-left to orange bottom-right.
            t = min(1.0, max(0.0, (fx + fy) * 0.75 - 0.25))
            c = mix(GOLD, ORANGE, t)
            # A bright, nearly white centre.
            core = max(0.0, 1 - math.hypot(x - sx * size, y - sy * size) / (sr * size * 0.42))
            c = mix(c, (255, 250, 238), core ** 1.6 * 0.85)
            col = c
    return col, 1.0


def draw(size):
    ss = 4 if size <= 64 else 3
    px = bytearray(size * size * 4)
    for y in range(size):
        for x in range(size):
            r = g = b = a = 0.0
            for j in range(ss):
                for i in range(ss):
                    (cr, cg, cb), ca = shade(size, (x + (i + 0.5) / ss) / size, (y + (j + 0.5) / ss) / size)
                    r += cr * ca; g += cg * ca; b += cb * ca; a += ca
            n = ss * ss
            if a > 0:
                r, g, b = r / a, g / a, b / a
            k = (y * size + x) * 4
            px[k:k + 4] = bytes((int(r + 0.5), int(g + 0.5), int(b + 0.5), int(a / n * 255 + 0.5)))
    return px


def png(size, px):
    raw = b''.join(b'\x00' + bytes(px[y * size * 4:(y + 1) * size * 4]) for y in range(size))
    def chunk(t, d):
        return struct.pack('>I', len(d)) + t + d + struct.pack('>I', zlib.crc32(t + d) & 0xffffffff)
    return b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', size, size, 8, 6, 0, 0, 0)) + chunk(b'IDAT', zlib.compress(raw, 9)) + chunk(b'IEND', b'')


here = os.path.dirname(os.path.abspath(__file__))
sizes = [16, 24, 32, 48, 64, 128, 256]
images = [png(s, draw(s)) for s in sizes]
open(os.path.join(here, 'luma.png'), 'wb').write(images[-1])
header = struct.pack('<HHH', 0, 1, len(sizes))
offset = 6 + 16 * len(sizes)
entries = b''
data = b''
for s, img in zip(sizes, images):
    entries += struct.pack('<BBBBHHII', s % 256, s % 256, 0, 0, 1, 32, len(img), offset + len(data))
    data += img
open(os.path.join(here, 'luma.ico'), 'wb').write(header + entries + data)
print('wrote luma.ico and luma.png')
