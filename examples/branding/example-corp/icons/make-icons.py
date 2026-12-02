#!/usr/bin/env python3
"""Draw the Example Corp icons: an "EC" monogram on a rounded square.

Standard library only, and deterministic: the same script writes the same
bytes, so the committed icons can be checked against it
(tests/test_rebrand.py). Run it from anywhere:

    python3 icons/make-icons.py            # rewrite the icons beside this script
    python3 icons/make-icons.py --out DIR  # write them somewhere else

It writes:

    icon-16.png ... icon-256.png   the app icon at each size (RGBA PNG)
    icon.ico                       Windows icon: 16, 32, 48 as 32-bit DIBs, 256 as PNG
    wizard-image.bmp               Inno Setup's large wizard picture (164 x 314, 24-bit)
    wizard-small.bmp               Inno Setup's small wizard picture (55 x 55, 24-bit)

Example Corp is a fictional company; replace these files with your own
artwork (same names and sizes) when you rebrand for a real one.
"""

import argparse
import struct
import zlib
from pathlib import Path

PNG_SIZES = (16, 32, 48, 64, 128, 256)
ICO_DIB_SIZES = (16, 32, 48)
ICO_PNG_SIZES = (256,)

# The brand's colours (RGB).
BACKGROUND = (0x1F, 0x5F, 0x8B)
FOREGROUND = (0xFF, 0xFF, 0xFF)
WIZARD_TOP = (0x1F, 0x5F, 0x8B)
WIZARD_BOTTOM = (0x0E, 0x2F, 0x47)
WHITE = (0xFF, 0xFF, 0xFF)

# The letters "E" and "C" as rectangles in a unit square (x0, y0, x1, y1).
LETTERS = (
    # E: stem and three arms
    (0.20, 0.28, 0.28, 0.72),
    (0.20, 0.28, 0.46, 0.36),
    (0.20, 0.46, 0.42, 0.54),
    (0.20, 0.64, 0.46, 0.72),
    # C: stem and two arms
    (0.54, 0.28, 0.62, 0.72),
    (0.54, 0.28, 0.80, 0.36),
    (0.54, 0.64, 0.80, 0.72),
)
CORNER = 0.20  # the rounded square's corner radius, as a share of its side
SAMPLES = 4  # samples per pixel along each axis


def in_rounded_square(x, y):
    """Whether the unit-square point (x, y) is inside the rounded square."""
    if not (0.0 <= x <= 1.0 and 0.0 <= y <= 1.0):
        return False
    cx = min(max(x, CORNER), 1.0 - CORNER)
    cy = min(max(y, CORNER), 1.0 - CORNER)
    return (x - cx) ** 2 + (y - cy) ** 2 <= CORNER**2


def in_letters(x, y):
    return any(x0 <= x < x1 and y0 <= y < y1 for x0, y0, x1, y1 in LETTERS)


def draw_icon(size):
    """The icon at `size` x `size` as rows of (r, g, b, a) tuples, top row first."""
    rows = []
    step = 1.0 / (size * SAMPLES)
    total = SAMPLES * SAMPLES
    for py in range(size):
        row = []
        for px in range(size):
            square = letters = 0
            for sy in range(SAMPLES):
                y = (py * SAMPLES + sy + 0.5) * step
                for sx in range(SAMPLES):
                    x = (px * SAMPLES + sx + 0.5) * step
                    if in_rounded_square(x, y):
                        square += 1
                        if in_letters(x, y):
                            letters += 1
            alpha = round(255 * square / total)
            if square:
                share = letters / square
                rgb = tuple(
                    round(b + (f - b) * share) for b, f in zip(BACKGROUND, FOREGROUND)
                )
            else:
                rgb = (0, 0, 0)
            row.append(rgb + (alpha,))
        rows.append(row)
    return rows


def png(rows):
    """An RGBA PNG of `rows`."""
    height, width = len(rows), len(rows[0])
    raw = b"".join(b"\x00" + bytes(c for px in row for c in px) for row in rows)

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    header = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


def ico_dib(rows):
    """One icon image as a 32-bit DIB with its (empty) AND mask."""
    size = len(rows)
    header = struct.pack("<IiiHHIIiiII", 40, size, size * 2, 1, 32, 0, 0, 0, 0, 0, 0)
    pixels = b"".join(
        bytes((b, g, r, a)) for row in reversed(rows) for (r, g, b, a) in row
    )
    mask_row = ((size + 31) // 32) * 4
    return header + pixels + b"\x00" * (mask_row * size)


def ico(images):
    """A .ico of (size, image bytes, bits per pixel) entries."""
    out = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    data = b""
    for size, image, bpp in images:
        dim = 0 if size >= 256 else size
        out += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, bpp, len(image), offset)
        offset += len(image)
        data += image
    return out + data


def bmp24(rows):
    """A 24-bit BMP of rows of (r, g, b), top row first."""
    height, width = len(rows), len(rows[0])
    stride = (width * 3 + 3) // 4 * 4
    pixels = b""
    for row in reversed(rows):
        line = bytes(c for (r, g, b) in row for c in (b, g, r))
        pixels += line + b"\x00" * (stride - len(line))
    info = struct.pack("<IiiHHIIiiII", 40, width, height, 1, 24, 0, len(pixels), 2835, 2835, 0, 0)
    head = struct.pack("<2sIHHI", b"BM", 14 + len(info) + len(pixels), 0, 0, 14 + len(info))
    return head + info + pixels


def over(base, icon_rows, left, top):
    """Paint `icon_rows` (RGBA) onto `base` (RGB rows) at (left, top)."""
    for y, row in enumerate(icon_rows):
        for x, (r, g, b, a) in enumerate(row):
            br, bg, bb = base[top + y][left + x]
            base[top + y][left + x] = (
                round(br + (r - br) * a / 255),
                round(bg + (g - bg) * a / 255),
                round(bb + (b - bb) * a / 255),
            )


def wizard_image():
    width, height = 164, 314
    rows = []
    for y in range(height):
        t = y / (height - 1)
        colour = tuple(round(a + (b - a) * t) for a, b in zip(WIZARD_TOP, WIZARD_BOTTOM))
        rows.append([colour] * width)
    # The monogram's letters in white, without its square, near the top.
    mark = draw_icon(128)
    for y, row in enumerate(mark):
        for x, (r, g, b, a) in enumerate(row):
            if (r, g, b) != BACKGROUND and a:
                share = (r - BACKGROUND[0]) / (FOREGROUND[0] - BACKGROUND[0])
                base = rows[40 + y][18 + x]
                rows[40 + y][18 + x] = tuple(
                    round(c + (w - c) * share) for c, w in zip(base, WHITE)
                )
    return rows


def wizard_small():
    rows = [[WHITE] * 55 for _ in range(55)]
    over(rows, draw_icon(48), 3, 3)
    return rows


def files():
    """Every file this script writes, as (name, bytes)."""
    drawn = {size: draw_icon(size) for size in sorted(set(PNG_SIZES + ICO_DIB_SIZES))}
    out = [(f"icon-{size}.png", png(drawn[size])) for size in PNG_SIZES]
    images = [(size, ico_dib(drawn[size]), 32) for size in ICO_DIB_SIZES]
    images += [(size, png(drawn[size]), 32) for size in ICO_PNG_SIZES]
    out.append(("icon.ico", ico(images)))
    out.append(("wizard-image.bmp", bmp24(wizard_image())))
    out.append(("wizard-small.bmp", bmp24(wizard_small())))
    return out


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--out", type=Path, default=Path(__file__).resolve().parent)
    args = parser.parse_args(argv)
    args.out.mkdir(parents=True, exist_ok=True)
    for name, data in files():
        (args.out / name).write_bytes(data)
        print(f"wrote {args.out / name} ({len(data)} bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
