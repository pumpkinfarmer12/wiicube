#!/usr/bin/env python3
"""Draws the app's icons and start-up pictures: a grass block on a light checker. The block's texture is
drawn here, pixel by pixel from a fixed seed; no game files. usage: art.py folder"""
import math
import os
import struct
import sys
import zlib

K = math.cos(math.pi / 6)

GREENS = [(88, 138, 60), (100, 152, 66), (76, 122, 52), (112, 164, 74), (66, 108, 46)]
BROWNS = [(134, 96, 66), (118, 82, 56), (150, 110, 78), (100, 69, 46), (126, 90, 62)]
STONES = [(124, 122, 118), (102, 100, 97)]


class Random:
    """A small fixed generator, so the art is the same on every machine."""

    def __init__(self, seed):
        self.s = seed

    def next(self):
        self.s = (self.s * 1103515245 + 12345) & 0x7FFFFFFF
        return self.s / 0x7FFFFFFF

    def pick(self, items, weights):
        r, total = self.next() * sum(weights), 0
        for item, w in zip(items, weights):
            total += w
            if r < total:
                return item
        return items[-1]


def textures():
    r = Random(26)
    top = [[r.pick(GREENS, [5, 3, 3, 1, 1]) for _ in range(16)] for _ in range(16)]
    side = []
    drip = [2 + int(r.next() * 2.2) + (2 if r.next() < 0.18 else 0) for _ in range(16)]
    for y in range(16):
        row = []
        for x in range(16):
            if y < drip[x]:
                row.append(tuple(int(c * 0.86) for c in r.pick(GREENS, [4, 2, 3, 1, 2])))
            elif r.next() < 0.035:
                row.append(r.pick(STONES, [1, 1]))
            else:
                row.append(r.pick(BROWNS, [4, 3, 2, 2, 3]))
        side.append(row)
    return top, side


TOP, SIDE = textures()


class Block:
    """The block in true isometric: edge `s` pixels, its middle at (cx, cy)."""

    def __init__(self, cx, cy, s):
        self.cx, self.cy, self.s = cx, cy, s
        p = self.point
        self.outline = [p(0, 1, 0), p(1, 1, 0), p(1, 0, 0), p(1, 0, 1), p(0, 0, 1), p(0, 1, 1)]

    def point(self, x, y, z):
        return (self.cx + (x - z) * K * self.s, self.cy + ((x + z) * 0.5 - y) * self.s)

    def edge(self, px, py):
        """Distance outside the block's outline, in pixels (negative inside)."""
        d = -1e9
        for (x1, y1), (x2, y2) in zip(self.outline, self.outline[1:] + self.outline[:1]):
            nx, ny = y2 - y1, x1 - x2
            n = math.hypot(nx, ny)
            d = max(d, ((px - x1) * nx + (py - y1) * ny) / n)
        return d

    def colour(self, px, py):
        dx, dy = (px - self.cx) / (K * self.s), (py - self.cy) / self.s
        a, b = dx, 2 * (dy + 1)  # x - z and x + z on the top face
        x, z = (a + b) / 2, (b - a) / 2
        if 0 <= x < 1 and 0 <= z < 1:
            return TOP[int(z * 16)][int(x * 16)]
        if dx < 0:  # the left face, z = 1
            x = 1 + dx
            y = (x + 1) / 2 - dy
            if 0 <= x < 1 and 0 <= y < 1:
                return shade(SIDE[int((1 - y) * 16)][int(x * 16)], 0.86 - 0.06 * (1 - y))
        else:  # the right face, x = 1
            z = 1 - dx
            y = (1 + z) / 2 - dy
            if 0 <= z < 1 and 0 <= y < 1:
                return shade(SIDE[int((1 - y) * 16)][int((1 - z) * 16)], 0.66 - 0.05 * (1 - y))
        return None


def shade(c, k):
    return tuple(max(0, min(255, int(v * k))) for v in c)


def mix(a, b, t):
    return tuple(int(x + (y - x) * t) for x, y in zip(a, b))


def backdrop(w, h, cell, block):
    """Light grey diamonds, a soft light behind the block and its shadow below to the right."""
    lx, ly, lr = block.cx, block.cy, block.s * 2.2
    off, blur = block.s * 0.10, block.s * 0.16

    def at(x, y):
        a, b = math.floor((x + y) / cell), math.floor((x - y) / cell)
        c = (236, 236, 236) if (a + b) % 2 else (224, 224, 224)
        d = math.hypot(x - lx, y - ly) / lr
        if d < 1:
            c = mix(c, (250, 250, 250), 0.55 * (1 - d) ** 2)
        e = block.edge(x - off, y - off * 1.3)
        if e < blur:
            c = shade(c, 1 - 0.22 * min(1, (blur - e) / (2 * blur)))
        return c

    return at


def picture(w, h, block, cell, letters=None, samples=2):
    back = backdrop(w, h, cell, block)
    x0, y0 = block.cx - K * block.s - 2, block.cy - block.s - 2
    x1, y1 = block.cx + K * block.s + 2, block.cy + block.s + 2

    def at(x, y):
        if letters and (x, y) in letters:
            return (58, 58, 60)
        if not (x0 <= x <= x1 and y0 <= y <= y1):
            return back(x, y)
        total, n = [0, 0, 0], samples * samples
        bg = None
        for i in range(samples):
            for j in range(samples):
                px, py = x + (i + 0.5) / samples, y + (j + 0.5) / samples
                c = block.colour(px, py)
                if c is None:
                    bg = bg or back(x, y)
                    c = bg
                total = [t + v for t, v in zip(total, c)]
        return tuple(t // n for t in total)

    return at


GLYPHS = {
    "W": ["10001", "10001", "10001", "10101", "10101", "10101", "01010"],
    "i": ["1", "0", "1", "1", "1", "1", "1"],
    "C": ["01110", "10001", "10000", "10000", "10000", "10001", "01110"],
    "u": ["00000", "00000", "10001", "10001", "10001", "10011", "01101"],
    "b": ["10000", "10000", "11110", "10001", "10001", "10001", "11110"],
    "e": ["00000", "00000", "01110", "10001", "11111", "10000", "01111"],
}


def word(text, cx, top, size):
    width = sum(len(GLYPHS[c][0]) + 1 for c in text) - 1
    x0, out = int(cx - width * size / 2), set()
    for c in text:
        for j, row in enumerate(GLYPHS[c]):
            for i, v in enumerate(row):
                if v == "1":
                    out |= {(x0 + i * size + a, top + j * size + b) for a in range(size) for b in range(size)}
        x0 += (len(GLYPHS[c][0]) + 1) * size
    return out


def png(path, w, h, at, alpha=None):
    """alpha(x, y) -> 0..255 makes an RGBA picture."""
    open(path, "wb").write(png_data(w, h, at, alpha))


def png_data(w, h, at, alpha=None):
    rows = []
    for y in range(h):
        row = bytearray(b"\0")
        for x in range(w):
            row += bytes(at(x, y))
            if alpha:
                row.append(alpha(x, y))
        rows.append(bytes(row))
    chunk = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    head = struct.pack(">IIBBBBB", w, h, 8, 6 if alpha else 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(b"".join(rows), 9)) + chunk(b"IEND", b"")


def rounded(size, inset):
    """A macOS icon's shape: Apple's rounded square (a superellipse) in its grid, softened at the edge."""
    half, mid = (size - 2 * inset) / 2, size / 2

    def alpha(x, y):
        k = 0.0
        for i in range(4):
            for j in range(4):
                px, py = abs(x + (i + 0.5) / 4 - mid) / half, abs(y + (j + 0.5) / 4 - mid) / half
                k += px ** 5 + py ** 5 <= 1
        return int(255 * k / 16)

    return alpha


out = sys.argv[1]
png(f"{out}/icon.png", 128, 128, picture(128, 128, Block(64, 65, 37), 26, samples=4))
png(f"{out}/tv.png", 1280, 720, picture(1280, 720, Block(640, 300, 150), 130, word("WiiCube", 640, 530, 8)))
png(f"{out}/gamepad.png", 854, 480, picture(854, 480, Block(427, 200, 100), 87, word("WiiCube", 427, 354, 5)))
# The Mac's icon: for macOS 26 and later as an Icon Composer icon, whose shape and shadow the system
# adds; for older ones already in the rounded shape.
os.makedirs(f"{out}/WiiCube.icon/Assets", exist_ok=True)
png(f"{out}/WiiCube.icon/Assets/art.png", 1024, 1024, picture(1024, 1024, Block(512, 520, 360), 200))
open(f"{out}/WiiCube.icon/icon.json", "w").write(
    '{"fill": "automatic", "groups": [{"layers": [{"glass": false, "image-name": "art.png", "name": "art"}], '
    '"shadow": {"kind": "neutral", "opacity": 0.5}, "translucency": {"enabled": false, "value": 0.5}}], '
    '"supported-platforms": {"squares": "shared"}}\n')
png(f"{out}/mac.png", 1024, 1024, picture(1024, 1024, Block(512, 518, 290), 164), rounded(1024, 100))
# Windows' icon (built into the installer's .exe): the same picture, its corners rounded a little,
# drawn at each size Windows shows, every one a PNG in the .ico.
sizes = [16, 24, 32, 48, 64, 256]
pngs = []
for n in sizes:
    k = n / 128
    pngs.append(png_data(n, n, picture(n, n, Block(64 * k, 65 * k, 37 * k), 26 * k, samples=4), rounded(n, n / 64)))
ico, at = struct.pack("<HHH", 0, 1, len(sizes)), 6 + 16 * len(sizes)
for n, data in zip(sizes, pngs):
    ico += struct.pack("<BBBBHHII", n % 256, n % 256, 0, 0, 1, 32, len(data), at)
    at += len(data)
open(f"{out}/icon.ico", "wb").write(ico + b"".join(pngs))
