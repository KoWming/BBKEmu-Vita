#!/usr/bin/env python3
"""Generate the anti-aliased bitmap fonts embedded in the Vita frontend.

The emulator's own font ROM (8.BIN) only contains the glyph shapes the
original LCD driver expects, and its index layout is undocumented.  The Vita
menu therefore ships its own bitmap font so game filenames such as
"白中传奇.gam" can be shown verbatim instead of "Game 03 .gam".

Both fonts are stored as 4-bit coverage (16 shades), which is what lets the
menu look anti-aliased: the frontend samples the coverage bilinearly when it
upscales, so 2x title text gets real in-between tones instead of fat pixels.

Coverage of the CJK font: GB2312 level-1 (3755 hanzi) plus every character
used by the Vita frontend sources (so all UI wording is guaranteed drawable)
plus every character that appears in the bundled game directory.  The Latin
font covers printable ASCII in half-width cells.

Output:

  crates/bbkemu-vita/assets/cjk16.bin      N * 128 bytes, 16x16, 4 bits/px
  crates/bbkemu-vita/assets/latin816.bin   95 * 64 bytes, 8x16, 4 bits/px
  crates/bbkemu-vita/src/cjk_data.rs       sorted (codepoint, glyph index) table

Usage:  scripts/gen-cjk-font.py [--font PATH] [--latin PATH] [--games DIR]
"""
from __future__ import annotations

import argparse
import pathlib
import sys

from PIL import Image, ImageDraw, ImageFont

BPP = 4  # coverage bits per pixel (16 shades)

# Body text: 16 px line grid (hanzi 16x16, half-width Latin 8x16).
GLYPH_W = 16
GLYPH_H = 16
GLYPH_BYTES = GLYPH_W * GLYPH_H * BPP // 8  # 128
CJK_SIZE = 16

LATIN_W = 8
LATIN_H = 16
LATIN_BASELINE = 13
LATIN_SIZE = 14

# Title text: the same grid at 2x. Baking a real 32 px raster matters: an
# upscaled 16 px glyph keeps its anti-aliasing ramp but doubles its width, so
# a 2x bilinear title reads as out of focus. Only characters that can actually
# appear at title size are baked (game names plus UI wording).
TITLE_W = 32
TITLE_H = 32
TITLE_BYTES = TITLE_W * TITLE_H * BPP // 8  # 512
TITLE_CJK_SIZE = 32
TITLE_LATIN_W = 16
TITLE_LATIN_H = 32
TITLE_LATIN_BYTES = TITLE_LATIN_W * TITLE_LATIN_H * BPP // 8  # 512
TITLE_LATIN_BASELINE = 26
TITLE_LATIN_SIZE = 26

LATIN_FIRST = 0x20
LATIN_LAST = 0x7E

DEFAULT_FONT = "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf"
DEFAULT_LATIN = "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"

# Button/punctuation glyphs used by the UI chrome (not part of GB2312
# level-1, which only covers zones 16..=55).
EXTRA = "\u25b3\u25cb\u25a1\u00d7\u2191\u2193\u2190\u2192\u2026\u00b7\u3001\u3002\uff1a\uff0c"

REPO = pathlib.Path(__file__).resolve().parent.parent
SRC_DIR = REPO / "crates/bbkemu-vita/src"
OUT_BIN = REPO / "crates/bbkemu-vita/assets/cjk16.bin"
OUT_LATIN = REPO / "crates/bbkemu-vita/assets/latin816.bin"
OUT_TITLE_BIN = REPO / "crates/bbkemu-vita/assets/cjk32.bin"
OUT_TITLE_LATIN = REPO / "crates/bbkemu-vita/assets/latin1632.bin"
OUT_RS = REPO / "crates/bbkemu-vita/src/cjk_data.rs"


def gb2312_level1() -> list[str]:
    """Zones 16..=55 of GB2312; undecodable slots are skipped."""
    chars: list[str] = []
    for zone in range(16, 56):
        for pos in range(1, 95):
            try:
                ch = bytes([zone + 0xA0, pos + 0xA0]).decode("gb2312")
            except UnicodeDecodeError:
                continue
            chars.append(ch)
    return chars


def chars_from_sources(src: pathlib.Path) -> list[str]:
    """Every non-ASCII character used by a Rust source file in the frontend.

    The UI text lives in `text.rs` (and a few literals elsewhere); scanning the
    sources guarantees each of those characters has a glyph, even if the
    wording later moves into GB2312 level-2 or uses a rare symbol.
    """
    if not src.is_dir():
        return []
    found: set[str] = set()
    for path in src.rglob("*.rs"):
        found.update(c for c in path.read_text(encoding="utf-8") if ord(c) > 0x7F)
    return sorted(found)


def chars_from_games(games: pathlib.Path) -> list[str]:
    if not games.is_dir():
        return []
    found: set[str] = set()
    for path in games.iterdir():
        found.update(path.name)
    return sorted(c for c in found if ord(c) > 0x7F)


def pack4(img: Image.Image, w: int, h: int) -> bytes:
    """Pack an L-mode image into 4-bit coverage, two pixels per byte."""
    out = bytearray(w * h // 2)
    i = 0
    for y in range(h):
        for x in range(w):
            v = img.getpixel((x, y))
            # 0..255 -> 0..15 with rounding, then the high nibble first.
            nib = (v * 15 + 127) // 255
            if x % 2 == 0:
                out[i] = nib << 4
            else:
                out[i] |= nib
                i += 1
    return bytes(out)


# DroidSansFallbackFull is a CJK-only fallback face: geometric shapes, arrows
# and ASCII punctuation are missing and come out as the .notdef box.  Those few
# glyphs are therefore drawn geometrically (4x supersampled) so the Vita button
# names in the UI are real circles/triangles/crosses instead of empty boxes.
SYNTH = "\u25b3\u25cb\u25a1\u00d7\u2191\u2193\u2190\u2192\u2026\u00b7"


def draw_synth(ch: str, cell: int = GLYPH_W) -> bytes:
    """Coverage bitmap for a geometric symbol, drawn at 4x and scaled to `cell`."""
    ss = 4  # supersample factor
    size = cell * ss
    img = Image.new("L", (size, size), 0)
    d = ImageDraw.Draw(img)
    unit = cell / 16.0

    def c(v: float) -> int:  # 16px design coordinate -> supersampled coordinate
        return int(round(v * unit * ss))

    if ch == "\u25cb":  # ○
        d.ellipse((c(3), c(3), c(13), c(13)), outline=255, width=c(1.4))
    elif ch == "\u25b3":  # △
        d.line((c(8), c(2.5), c(13), c(13)), fill=255, width=c(1.4))
        d.line((c(13), c(13), c(3), c(13)), fill=255, width=c(1.4))
        d.line((c(3), c(13), c(8), c(2.5)), fill=255, width=c(1.4))
    elif ch == "\u25a1":  # □
        d.rectangle((c(3), c(3), c(13), c(13)), outline=255, width=c(1.4))
    elif ch == "\u00d7":  # ×
        d.line((c(3), c(3), c(13), c(13)), fill=255, width=c(1.6))
        d.line((c(13), c(3), c(3), c(13)), fill=255, width=c(1.6))
    elif ch in "\u2191\u2193":  # ↑ ↓
        up = ch == "\u2191"
        y0, y1 = (c(2.5), c(13)) if up else (c(13), c(2.5))
        d.line((c(8), y0, c(8), y1), fill=255, width=c(1.4))
        tip = y0
        base = y0 + (c(3.5) if up else -c(3.5))
        d.line((c(4), base, c(8), tip), fill=255, width=c(1.4))
        d.line((c(12), base, c(8), tip), fill=255, width=c(1.4))
    elif ch in "\u2190\u2192":  # ← →
        right = ch == "\u2192"
        x0, x1 = (c(2.5), c(13)) if right else (c(13), c(2.5))
        d.line((x0, c(8), x1, c(8)), fill=255, width=c(1.4))
        tip = x0
        base = x0 + (c(3.5) if right else -c(3.5))
        d.line((base, c(4), tip, c(8)), fill=255, width=c(1.4))
        d.line((base, c(12), tip, c(8)), fill=255, width=c(1.4))
    elif ch == "\u2026":  # …
        for x in (2.5, 8, 13.5):
            d.ellipse((c(x - 1), c(10.5), c(x + 1), c(12.5)), fill=255)
    elif ch == "\u00b7":  # ·
        d.ellipse((c(6.5), c(7), c(9.5), c(10)), fill=255)
    else:
        raise ValueError(ch)

    img = img.resize((cell, cell), Image.LANCZOS)
    return pack4(img, cell, cell)


def pick_crop(font: ImageFont.FreeTypeFont, chars: list[str], cell_h: int = GLYPH_H) -> int:
    """Vertical crop offset so every glyph fits the `cell_h` pixel cell."""
    top_min, bottom_max = 99, -1
    for ch in chars:
        if ch in SYNTH:
            continue  # geometric glyphs are drawn inside the cell already
        bbox = font.getbbox(ch)
        if bbox is None:
            continue
        top_min = min(top_min, bbox[1])
        bottom_max = max(bottom_max, bbox[3])
    if bottom_max < 0:
        return 0
    crop = max(0, top_min - 1)
    if bottom_max - crop > cell_h:
        crop = bottom_max - cell_h
    return crop


def render(
    font: ImageFont.FreeTypeFont, ch: str, crop: int, cell: int = GLYPH_W
) -> bytes:
    img = Image.new("L", (cell + 8, cell + 12), 0)
    ImageDraw.Draw(img).text((0, 0), ch, font=font, fill=255)
    if crop:
        img = img.crop((0, crop, cell, crop + cell))
    return pack4(img.crop((0, 0, cell, cell)), cell, cell)


def render_latin(
    font: ImageFont.FreeTypeFont,
    w: int = LATIN_W,
    h: int = LATIN_H,
    baseline: int = LATIN_BASELINE,
) -> bytes:
    """Printable ASCII row: half-width cells sharing one baseline."""
    blobs = bytearray()
    for code in range(LATIN_FIRST, LATIN_LAST + 1):
        ch = chr(code)
        img = Image.new("L", (w, h), 0)
        d = ImageDraw.Draw(img)
        if ch != " ":
            left, _, right, _ = font.getbbox(ch, anchor="ls")
            # Centre the ink inside the cell; monospace advance is a little
            # over the cell width at this size, so a glyph may spill 1 px.
            x = (w - (right - left)) // 2 - left
            d.text((x, baseline), ch, font=font, fill=255, anchor="ls")
        blobs += pack4(img, w, h)
    return bytes(blobs)


def build_atlas(
    font: ImageFont.FreeTypeFont, chars: list[str], cell: int
) -> tuple[bytes, list[tuple[int, int]]]:
    """Render `chars` into one atlas; returns (bitmap bytes, index table)."""
    crop = pick_crop(font, chars, cell)
    blobs: list[bytes] = []
    index: list[tuple[int, int]] = []
    for ch in chars:
        blob = draw_synth(ch, cell) if ch in SYNTH else render(font, ch, crop, cell)
        if not any(blob):
            continue  # no visible ink: leave it out so callers fall back
        index.append((ord(ch), len(blobs)))
        blobs.append(blob)
    return b"".join(blobs), index


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--font", default=DEFAULT_FONT)
    ap.add_argument("--latin", default=DEFAULT_LATIN)
    ap.add_argument(
        "--games",
        default="",
        help="optional directory of .gam files whose filenames add extra CJK glyphs",
    )
    ap.add_argument(
        "--no-title-atlas",
        action="store_true",
        help="skip the 32 px title atlas (menus then upscale the 16 px one)",
    )
    args = ap.parse_args()

    font_path = pathlib.Path(args.font)
    if not font_path.is_file():
        print(f"font not found: {font_path}", file=sys.stderr)
        return 1
    latin_path = pathlib.Path(args.latin)
    if not latin_path.is_file():
        print(f"latin font not found: {latin_path}", file=sys.stderr)
        return 1

    base = gb2312_level1()
    seen_base = set(base)
    extras = [c for c in EXTRA if c not in seen_base]
    game_chars = chars_from_games(pathlib.Path(args.games)) if args.games else []
    wanted = chars_from_sources(SRC_DIR) + game_chars
    chars = base + extras + [c for c in wanted if c not in seen_base and c not in extras]
    # de-duplicate, keep the first occurrence order, then sort by codepoint
    seen: set[str] = set()
    unique = [c for c in chars if not (c in seen or seen.add(c))]
    unique.sort(key=ord)

    OUT_BIN.parent.mkdir(parents=True, exist_ok=True)
    body_font = ImageFont.truetype(str(font_path), CJK_SIZE)
    body, index = build_atlas(body_font, unique, GLYPH_W)
    OUT_BIN.write_bytes(body)
    print(f"wrote {OUT_BIN} ({len(body)} bytes, {len(index)} glyphs)")

    latin_font = ImageFont.truetype(str(latin_path), LATIN_SIZE)
    latin = render_latin(latin_font)
    OUT_LATIN.write_bytes(latin)
    print(f"wrote {OUT_LATIN} ({len(latin)} bytes)")

    # Title atlas: only characters that can be drawn at 2x need a 32 px raster.
    title_index: list[tuple[int, int]] = []
    if args.no_title_atlas:
        OUT_TITLE_BIN.write_bytes(b"")
        OUT_TITLE_LATIN.write_bytes(b"")
    else:
        title_chars = sorted(set(chars_from_sources(SRC_DIR)) | set(game_chars))
        title_chars = [c for c in title_chars if ord(c) > 0x7F]
        title_font = ImageFont.truetype(str(font_path), TITLE_CJK_SIZE)
        title_blob, title_index = build_atlas(title_font, title_chars, TITLE_W)
        OUT_TITLE_BIN.write_bytes(title_blob)
        print(
            f"wrote {OUT_TITLE_BIN} ({len(title_blob)} bytes, {len(title_index)} glyphs)"
        )
        big_latin = render_latin(
            ImageFont.truetype(str(latin_path), TITLE_LATIN_SIZE),
            TITLE_LATIN_W,
            TITLE_LATIN_H,
            TITLE_LATIN_BASELINE,
        )
        OUT_TITLE_LATIN.write_bytes(big_latin)
        print(f"wrote {OUT_TITLE_LATIN} ({len(big_latin)} bytes)")

    lines = [
        "// @generated by scripts/gen-cjk-font.py -- do not edit by hand.",
        "//! Codepoint lookup tables for the embedded CJK bitmap fonts.",
        "//!",
        "//! Body glyphs live in `assets/cjk16.bin` (128 bytes each, row-major",
        "//! 16x16, 4-bit coverage); the 2x title glyphs used by the details card",
        "//! live in `assets/cjk32.bin` (512 bytes each, 32x32). Both tables are",
        "//! sorted by codepoint for binary search.",
        "",
        f"pub const GLYPH_BYTES: usize = {GLYPH_BYTES};",
        f"pub const GLYPH_W: usize = {GLYPH_W};",
        f"pub const GLYPH_H: usize = {GLYPH_H};",
        f"pub const TITLE_BYTES: usize = {TITLE_BYTES};",
        f"pub const TITLE_W: usize = {TITLE_W};",
        f"pub const TITLE_H: usize = {TITLE_H};",
        "",
        "/// (codepoint, glyph index) for the 16 px atlas.",
        f"pub static INDEX: [(u32, u16); {len(index)}] = [",
    ]
    for cp, slot in index:
        lines.append(f"    (0x{cp:04X}, {slot}),")
    lines.append("];")
    lines.append("")
    lines.append("/// (codepoint, glyph index) for the 32 px title atlas.")
    lines.append(f"pub static TITLE_INDEX: [(u32, u16); {len(title_index)}] = [")
    for cp, slot in title_index:
        lines.append(f"    (0x{cp:04X}, {slot}),")
    lines.append("];")
    lines.append("")
    OUT_RS.write_text("\n".join(lines))
    print(f"wrote {OUT_RS} ({len(index)} + {len(title_index)} entries)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
