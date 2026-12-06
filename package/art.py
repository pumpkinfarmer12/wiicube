#!/usr/bin/env python3
"""Draws the app's icon and start-up pictures: a low sun over a line of blocks. Original art, no
game textures. usage: art.py folder"""
import struct
import sys
import zlib

SKY_TOP, SKY_LOW, SUN = (24, 30, 42), (92, 108, 132), (244, 178, 92)
GROUND = [(38, 42, 48), (44, 48, 55), (33, 37, 43)]
LETTERS = {
    "W": ["10001", "10001", "10101", "10101", "01010"],
    "I": ["1", "1", "1", "1", "1"],
    "C": ["1111", "1000", "1000", "1000", "1111"],
    "U": ["1001", "1001", "1001", "1001", "1111"],
    "B": ["1110", "1001", "1110", "1001", "1110"],
    "E": ["1111", "1000", "1110", "1000", "1111"],
}
NAME = "WIICUBE"


def png(path, w, h, at):
    rows = b"".join(b"\0" + b"".join(bytes(at(x, y)) for x in range(w)) for y in range(h))
    chunk = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    open(path, "wb").write(
        b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b""))


def scene(w, h, block, word):
    horizon = int(h * 0.64) // block * block
    sun, r = (w // 2 // block * block, horizon), block * 3.4
    letters = set()
    if word:
        s = max(block // 4, 1)
        width = sum(len(LETTERS[c][0]) + 1 for c in NAME) - 1
        x0, y0 = (w - width * s) // 2, horizon + (h - horizon - 5 * s) // 2 + block // 2
        for c in NAME:
            for j, row in enumerate(LETTERS[c]):
                letters |= {(x0 // 1 + i * s + a, y0 + j * s + b) for i, v in enumerate(row) if v == "1" for a in range(s) for b in range(s)}
            x0 += (len(LETTERS[c][0]) + 1) * s

    def at(x, y):
        if (x, y) in letters:
            return (232, 234, 238)
        bx, by = x // block, y // block
        top = horizon - block * (1 if (bx * 7 + 3) % 11 in (0, 1, 5) else 0)
        if y >= top:
            c = GROUND[(bx * 5 + by * 3 + bx * by) % 3]
            return tuple(v + 14 for v in c) if y - top < max(block // 8, 1) else c
        # The sun is made of blocks half the size.
        q = block // 2
        cx, cy = x // q * q + q / 2 - sun[0], y // q * q + q / 2 - sun[1]
        if cx * cx + cy * cy < r * r:
            return SUN
        t = (y // q * q) / horizon
        return tuple(int(a + (b - a) * t) for a, b in zip(SKY_TOP, SKY_LOW))

    return at


out = sys.argv[1]
png(f"{out}/icon.png", 128, 128, scene(128, 128, 16, False))
png(f"{out}/tv.png", 1280, 720, scene(1280, 720, 80, True))
png(f"{out}/gamepad.png", 854, 480, scene(854, 480, 54, True))
