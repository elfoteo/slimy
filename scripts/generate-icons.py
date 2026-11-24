#!/usr/bin/env python3
"""Generate Slimy's icons from the jelly sprite drawn in src/player.rs.

The master PNG is the idle jelly: the same implicit silhouette, six tinted
shades, eyes and glint as `Player::draw_impl`, scaled up with nearest-neighbour
pixels. Android's launcher and adaptive-icon layers are rendered from the same
sprite so every platform shows the same player.

No third-party modules are needed; PNGs are written with the standard library.
Run `python3 scripts/generate-icons.py` after changing the jelly art or palette.
"""
from __future__ import annotations

import math
import struct
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# Mirrors src/player.rs.
JELLY_W = 6.0
JELLY_H = 11.0
JELLY_GRAYS = (70, 165, 195, 225, 245, 255)
# MENU_HUE_START in src/lib.rs: the signature aqua shown on the title screen.
HUE_DEGREES = 174.0

# Low-res sprite extent in texels, derived from the silhouette above.
SPRITE_W = 12
SPRITE_H = 11
FIRST_X = -6
FIRST_Y = -11

TRANSPARENT = (0, 0, 0, 0)
BLACK = (0, 0, 0, 255)


def rust_round(value: float) -> int:
    """f32::round: half rounds away from zero."""
    return math.floor(value + 0.5)


def hue_rgb(degrees: float) -> tuple[int, int, int]:
    """Hue::from_degrees followed by the channel rounding in palette.rs."""
    h = (degrees % 360.0) / 60.0
    sector = min(math.floor(h), 5)
    f = h - math.floor(h)
    sectors = (
        (1.0, f, 0.0),
        (1.0 - f, 1.0, 0.0),
        (0.0, 1.0, f),
        (0.0, 1.0 - f, 1.0),
        (f, 0.0, 1.0),
        (1.0, 0.0, 1.0 - f),
    )
    return tuple(rust_round(channel * 255.0) for channel in sectors[sector])


def tint(gray: int, rgb: tuple[int, int, int]) -> tuple[int, int, int, int]:
    """Hue::tint: rounded multiply, matching palette::multiply."""
    return tuple((gray * channel + 127) // 255 for channel in rgb) + (255,)


def jelly_inside(x: float, y: float) -> bool:
    """The implicit tapered, scalloped silhouette from src/player.rs."""
    if y < 0.0 or y > JELLY_H:
        return False
    width = JELLY_W * (1.0 - 0.12 * (y / JELLY_H))
    if abs(x) > width:
        return False
    dome = math.sqrt(max(0.0, 1.0 - (x / JELLY_W) ** 2))
    top = (JELLY_H - 2.4) + 2.4 * dome + 0.9 * abs(math.cos(x * 1.05)) - 0.4
    return y <= top


def jelly_sprite() -> dict[tuple[int, int], int]:
    """One texel per (cell-x, cell-y), mapped to a palette shade index."""
    # Idle jelly resting on a floor: surface normal (0, -1), no squash or
    # shear, looking right and not blinking.
    shades: dict[tuple[int, int], int] = {}
    for wy in range(FIRST_Y, FIRST_Y + SPRITE_H):
        for wx in range(FIRST_X, FIRST_X + SPRITE_W):
            dx = wx + 0.5
            dy = wy + 0.5
            ly = -dy
            lx = dx
            if not jelly_inside(lx, ly):
                continue

            nx = dx / 8.0
            ny = (dy + 5.5) / 8.0
            value = 2.4 - (nx * 0.6 + ny * 0.7) * 1.6 + 0.35 * math.cos(lx * 1.05)
            shade = max(1, min(4, rust_round(value)))
            if ly < 1.2:
                shade = 1
            if -0.6 < nx < -0.35 and -0.75 < ny < -0.25:
                shade = 5

            ix = math.floor(lx) - 1  # eyes look one texel to the right
            iy = math.floor(ly)
            if ix in (-4, -3, 2, 3) and 4 <= iy <= 6:
                shade = 5 if ix in (-4, 2) and iy == 6 else 0
            shades[(wx, wy)] = shade

    # The game draws a dark outline around every texel at the silhouette edge.
    return {
        (wx, wy): 0 if any(
            (wx + ox, wy + oy) not in shades
            for ox, oy in ((-1, 0), (1, 0), (0, -1), (0, 1))
        ) else shade
        for (wx, wy), shade in shades.items()
    }


def render(size: int, unit: float, sprite: dict[tuple[int, int], int],
           colors: list[tuple[int, int, int, int]], bg: tuple[int, int, int, int]):
    """Draw the sprite into a square canvas, scaling each texel by `unit`."""
    left = (size - SPRITE_W * unit) * 0.5
    top = (size - SPRITE_H * unit) * 0.5
    canvas = [[bg] * size for _ in range(size)]
    for y in range(size):
        row = math.floor((y - top) / unit)
        if not 0 <= row < SPRITE_H:
            continue
        for x in range(size):
            col = math.floor((x - left) / unit)
            if 0 <= col < SPRITE_W:
                shade = sprite.get((FIRST_X + col, FIRST_Y + row))
                if shade is not None:
                    canvas[y][x] = colors[shade]
    return canvas


def png_chunk(tag: bytes, data: bytes) -> bytes:
    return (struct.pack(">I", len(data)) + tag + data
            + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF))


def write_png(path: Path, canvas: list[list[tuple[int, int, int, int]]]) -> None:
    size = len(canvas)
    header = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    rows = b"".join(
        b"\x00" + bytes(channel for pixel in row for channel in pixel)
        for row in canvas
    )
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + png_chunk(b"IHDR", header)
        + png_chunk(b"IDAT", zlib.compress(rows, 9))
        + png_chunk(b"IEND", b"")
    )


def main() -> None:
    colors = [tint(gray, hue_rgb(HUE_DEGREES)) for gray in JELLY_GRAYS]
    sprite = jelly_sprite()

    # Desktop window icon and browser favicon: 64px master, four screen pixels
    # per jelly texel, on an opaque black field.
    write_png(ROOT / "assets" / "icon.png", render(64, 4.0, sprite, colors, BLACK))

    # Android legacy launcher icons: one density step per mipmap bucket.
    for bucket, size in (("mdpi", 48), ("hdpi", 72), ("xhdpi", 96),
                         ("xxhdpi", 144), ("xxxhdpi", 192)):
        directory = ROOT / "android" / "res" / f"mipmap-{bucket}"
        write_png(directory / "ic_launcher.png",
                  render(size, size / 16.0, sprite, colors, BLACK))

        # Adaptive-icon layers use a 108dp canvas. Four dp per texel keeps the
        # whole jelly inside the 66dp circular safe zone.
        layer_size = size * 9 // 4
        unit = layer_size / 27.0
        write_png(directory / "ic_launcher_foreground.png",
                  render(layer_size, unit, sprite, colors, TRANSPARENT))
        write_png(directory / "ic_launcher_background.png",
                  [[BLACK] * layer_size for _ in range(layer_size)])

    print("Wrote assets/icon.png and android/res/mipmap-* icons")


if __name__ == "__main__":
    main()
