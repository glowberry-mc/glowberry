#!/usr/bin/env python3
"""Draws docs/banner.svg, the README banner: a cut copper block weathering
from fresh to oxidised beside a pixel wordmark. Everything is drawn here from
our own palette and glyphs; no game textures are used.

Run `python3 docs/banner.py` from the repository root after changing it. The
output is deterministic, so an unchanged script gives an unchanged file.
"""

import math
import random
from collections import defaultdict
from pathlib import Path

# Four weathering stages, each with four shades from highlight to shadow.
STAGES = [
    ["#f4a07a", "#e27b52", "#c45f3a", "#9e4729"],  # fresh
    ["#d9a184", "#b9836a", "#9b7458", "#7d6047"],  # exposed
    ["#8fbf9c", "#6ea487", "#578d73", "#43725f"],  # weathered
    ["#78d3b6", "#55b498", "#3f977f", "#2c7263"],  # oxidised
]

# 5 by 7 glyphs for the wordmark.
GLYPHS = {
    "G": [".111.", "1...1", "1....", "1.111", "1...1", "1...1", ".111."],
    "l": [".11..", "..1..", "..1..", "..1..", "..1..", "..1..", ".111."],
    "o": [".....", ".....", ".111.", "1...1", "1...1", "1...1", ".111."],
    "w": [".....", ".....", "1...1", "1...1", "1.1.1", "1.1.1", ".1.1."],
    "b": ["1....", "1....", "1111.", "1...1", "1...1", "1...1", "1111."],
    "e": [".....", ".....", ".111.", "1...1", "11111", "1....", ".111."],
    "r": [".....", ".....", "1.11.", "11..1", "1....", "1....", "1...."],
    "y": [".....", ".....", "1...1", "1...1", ".1111", "....1", ".111."],
}


def noise(seed, x, y):
    return random.Random(seed * 1_000_003 + x * 7919 + y * 104729).random()


def smooth(seed, x, y, scale):
    """Bilinear value noise, so oxidation forms patches rather than speckle."""
    gx, gy = x / scale, y / scale
    x0, y0 = math.floor(gx), math.floor(gy)
    fx, fy = gx - x0, gy - y0
    fx, fy = fx * fx * (3 - 2 * fx), fy * fy * (3 - 2 * fy)
    top = noise(seed, x0, y0) * (1 - fx) + noise(seed, x0 + 1, y0) * fx
    bottom = noise(seed, x0, y0 + 1) * (1 - fx) + noise(seed, x0 + 1, y0 + 1) * fx
    return top * (1 - fy) + bottom * fy


def stage_at(level, seed, x, y):
    """Picks a stage for a texel; the fraction of `level` sets how much of the
    next stage has crept in."""
    base = min(int(level), 3)
    if base == 3:
        return 3
    patch = smooth(seed, x, y, 3.0) * 0.7 + noise(seed + 9, x, y) * 0.3
    return base + 1 if patch < level - base else base


def cut_shade(x, y):
    """Shade for a cut block texel: four 8 by 8 tiles with bevelled edges."""
    lx, ly = x % 8, y % 8
    if lx == 7 or ly == 7:
        return 3
    if lx == 0 or ly == 0:
        return 0
    return 1 if (x * 3 + y * 5) % 7 else 2


class Canvas:
    """Collects unit squares by colour so each colour becomes one path."""

    def __init__(self):
        self.groups = []

    def group(self, transform="", shadow=0):
        squares = defaultdict(list)
        self.groups.append((transform, squares, shadow))
        return squares

    def svg(self, width, height):
        parts = [
            f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" '
            f'width="{width}" height="{height}" shape-rendering="crispEdges">',
            f'<rect width="{width}" height="{height}" fill="#000"/>',
        ]
        for transform, squares, shadow in self.groups:
            parts.append(f'<g transform="{transform}">' if transform else "<g>")
            for fill, cells in sorted(squares.items()):
                d = "".join(f"M{x:g} {y:g}h{s:g}v{s:g}h-{s:g}z" for x, y, s in cells)
                parts.append(f'<path fill="{fill}" d="{d}"/>')
            if shadow:
                # Darkens a whole block face, as if lit from above and left.
                parts.append(f'<rect width="16" height="16" fill-opacity="{shadow}"/>')
            parts.append("</g>")
        parts.append("</svg>\n")
        return "\n".join(parts)


def block_face(canvas, level, seed, origin, axes, scale, shadow):
    ox, oy = origin
    (ax, ay), (bx, by) = axes
    squares = canvas.group(
        f"translate({ox} {oy}) matrix({ax * scale:g} {ay * scale:g} {bx * scale:g} {by * scale:g} 0 0)",
        shadow,
    )
    for y in range(16):
        for x in range(16):
            squares[STAGES[stage_at(level(x, y), seed, x, y)][cut_shade(x, y)]].append((x, y, 1))


def block(canvas, level, seed, apex, scale):
    """An isometric block whose top corner sits at `apex`."""
    cx, cy = apex
    block_face(canvas, level, seed, (cx, cy), ((1, 0.5), (-1, 0.5)), scale, 0)
    block_face(canvas, level, seed + 1, (cx - 16 * scale, cy + 8 * scale), ((1, 0.5), (0, 1)), scale, 0.28)
    block_face(canvas, level, seed + 2, (cx, cy + 16 * scale), ((1, -0.5), (0, 1)), scale, 0.5)


def wordmark(canvas, text, origin, cell, level, seed, sub=3):
    """Pixel lettering; each glyph pixel is `sub` by `sub` texels, lit from above."""
    ox, oy = origin
    squares = canvas.group()
    texel = cell / sub
    columns = len(text) * 6 - 1
    for index, char in enumerate(text):
        glyph = GLYPHS[char]
        for gy, row in enumerate(glyph):
            for gx, bit in enumerate(row):
                if bit != "1":
                    continue
                column = index * 6 + gx
                above = gy > 0 and glyph[gy - 1][gx] == "1"
                below = gy < 6 and glyph[gy + 1][gx] == "1"
                for sy in range(sub):
                    for sx in range(sub):
                        tx, ty = column * sub + sx, gy * sub + sy
                        if sy == 0 and not above:
                            shade = 0
                        elif sy == sub - 1 and not below:
                            shade = 3
                        else:
                            shade = 2 if noise(seed + 5, tx, ty) < 0.2 else 1
                        stage = stage_at(level(column / columns), seed, tx, ty)
                        squares[STAGES[stage][shade]].append((ox + tx * texel, oy + ty * texel, texel))


canvas = Canvas()
block(canvas, lambda x, y: 0.4 + (x + y) / 30 * 2.4, 7, (230, 40), 9)
wordmark(canvas, "Glowberry", (430, 130), 14, lambda t: 0.15 + t * 0.6, 11)
out = Path(__file__).with_name("banner.svg")
out.write_text(canvas.svg(1280, 360))
print(f"wrote {out} ({out.stat().st_size} bytes)")
