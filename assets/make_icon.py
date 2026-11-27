"""Draws Reel's placeholder icon (a teal rounded square with a white
"record" ring and play triangle) and writes assets/reel.ico + reel.png.
Pure Python (no Pillow): run with `python assets/make_icon.py`."""
import math, struct, zlib, os

def draw(size):
    px = bytearray(size * size * 4)
    r = size * 0.22
    for y in range(size):
        for x in range(size):
            fx, fy = x + 0.5, y + 0.5
            # rounded square coverage
            cx = min(max(fx, r), size - r); cy = min(max(fy, r), size - r)
            d = math.hypot(fx - cx, fy - cy)
            a = max(0.0, min(1.0, r - d + 0.5))
            col = (0x37, 0xc8, 0xab)
            # white ring
            c = size / 2
            dist = math.hypot(fx - c, fy - c)
            ring = max(0.0, min(1.0, size * 0.035 - abs(dist - size * 0.30) + 0.5))
            # play triangle
            tx = (fx - c) / size; ty = (fy - c) / size
            tri = 1.0 if (tx > -0.09 and tx < 0.13 and abs(ty) < (0.13 - tx) * 0.62 + 0.0 and abs(ty) < 0.13) else 0.0
            w = max(min(ring, 1.0), tri)
            rr = int(col[0] * (1 - w) + 255 * w); gg = int(col[1] * (1 - w) + 255 * w); bb = int(col[2] * (1 - w) + 255 * w)
            i = (y * size + x) * 4
            px[i:i+4] = bytes((rr, gg, bb, int(a * 255)))
    return px

def png(size, px):
    raw = b''.join(b'\x00' + bytes(px[y*size*4:(y+1)*size*4]) for y in range(size))
    def chunk(t, d): return struct.pack('>I', len(d)) + t + d + struct.pack('>I', zlib.crc32(t + d) & 0xffffffff)
    return b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', size, size, 8, 6, 0, 0, 0)) + chunk(b'IDAT', zlib.compress(raw, 9)) + chunk(b'IEND', b'')

here = os.path.dirname(os.path.abspath(__file__))
sizes = [16, 24, 32, 48, 64, 256]
images = [png(s, draw(s)) for s in sizes]
open(os.path.join(here, 'reel.png'), 'wb').write(images[-1])
header = struct.pack('<HHH', 0, 1, len(sizes))
offset = 6 + 16 * len(sizes)
entries = b''; data = b''
for s, img in zip(sizes, images):
    entries += struct.pack('<BBBBHHII', s % 256, s % 256, 0, 0, 1, 32, len(img), offset + len(data))
    data += img
open(os.path.join(here, 'reel.ico'), 'wb').write(header + entries + data)
print('wrote reel.ico and reel.png')
