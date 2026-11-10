#!/usr/bin/env python3
"""Generate the 16x16 CJK bitmap font embedded in the Vita frontend.

The emulator's own font ROM (8.BIN) only contains the glyph shapes the
original LCD driver expects, and its index layout is undocumented.  The Vita
menu therefore ships its own tiny bitmap font so game filenames such as
"白中传奇.gam" can be shown verbatim instead of "Game 03 .gam".

Coverage: GB2312 level-1 (3755 hanzi) plus every character used by the Vita
frontend sources (so all UI wording is guaranteed drawable) plus every
character that appears in the bundled game directory.  Output:

  crates/bbkemu-vita/assets/cjk16.bin    N * 32 bytes, row-major 16x16, MSB first
  crates/bbkemu-vita/src/cjk_data.rs     sorted (codepoint, glyph index) table

Usage:  scripts/gen-cjk-font.py [--font PATH] [--games DIR]
"""
from __future__ import annotations

import argparse
import pathlib
import sys

from PIL import Image, ImageDraw, ImageFont

GLYPH_W = 16
GLYPH_H = 16
GLYPH_BYTES = (GLYPH_W // 8) * GLYPH_H
THRESHOLD = 96

DEFAULT_FONT = "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf"

# Button/punctuation glyphs used by the UI chrome (not part of GB2312
# level-1, which only covers zones 16..=55).
EXTRA = "\u25b3\u25cb\u25a1\u00d7\u2191\u2193\u2190\u2192\u2026\u00b7\u3001\u3002\uff1a\uff0c"

REPO = pathlib.Path(__file__).resolve().parent.parent
SRC_DIR = REPO / "crates/bbkemu-vita/src"
OUT_BIN = REPO / "crates/bbkemu-vita/assets/cjk16.bin"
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


# DroidSansFallbackFull is a CJK-only fallback face: geometric shapes, arrows
# and ASCII punctuation are missing and come out as the .notdef box.  Those few
# glyphs are therefore drawn geometrically (4x supersampled, then thresholded)
# so the Vita button names in the UI are real circles/triangles/crosses.
SYNTH = "\u25b3\u25cb\u25a1\u00d7\u2191\u2193\u2190\u2192\u2026\u00b7"


def draw_synth(ch: str) -> bytes:
    """16x16 bitmap for a geometric symbol, drawn at 4x and downsampled."""
    ss = 4  # supersample factor
    size = GLYPH_W * ss
    img = Image.new("L", (size, size), 0)
    d = ImageDraw.Draw(img)

    def c(v: float) -> int:  # 16px coordinate -> supersampled coordinate
        return int(round(v * ss))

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

    img = img.resize((GLYPH_W, GLYPH_H), Image.LANCZOS)
    out = bytearray(GLYPH_BYTES)
    for y in range(GLYPH_H):
        row = 0
        bits = 0
        for x in range(GLYPH_W):
            if img.getpixel((x, y)) > THRESHOLD:
                row |= 0x80 >> (x % 8)
            if x % 8 == 7:
                out[y * 2 + bits] = row
                bits += 1
                row = 0
    return bytes(out)


def pick_crop(font: ImageFont.FreeTypeFont, chars: list[str]) -> int:
    """Vertical crop offset so every glyph fits the 16 pixel cell."""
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
    if bottom_max - crop > GLYPH_H:
        crop = bottom_max - GLYPH_H
    return crop


def render(font: ImageFont.FreeTypeFont, ch: str, crop: int) -> bytes:
    img = Image.new("L", (GLYPH_W + 8, GLYPH_H + 12), 0)
    ImageDraw.Draw(img).text((0, 0), ch, font=font, fill=255)
    out = bytearray(GLYPH_BYTES)
    for y in range(GLYPH_H):
        sy = y + crop
        if sy >= img.height:
            break
        row = 0
        bits = 0
        for x in range(GLYPH_W):
            if img.getpixel((x, sy)) > THRESHOLD:
                row |= 0x80 >> (x % 8)
            if x % 8 == 7:
                out[y * 2 + bits] = row
                bits += 1
                row = 0
    return bytes(out)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--font", default=DEFAULT_FONT)
    ap.add_argument("--games", default=str(REPO.parent.parent / "BBK_ROM_GAMES/games"))
    args = ap.parse_args()

    font_path = pathlib.Path(args.font)
    if not font_path.is_file():
        print(f"font not found: {font_path}", file=sys.stderr)
        return 1

    base = gb2312_level1()
    seen_base = set(base)
    extras = [c for c in EXTRA if c not in seen_base]
    wanted = chars_from_sources(SRC_DIR) + chars_from_games(pathlib.Path(args.games))
    chars = base + extras + [c for c in wanted if c not in seen_base and c not in extras]
    # de-duplicate, keep the first occurrence order, then sort by codepoint
    seen: set[str] = set()
    unique = [c for c in chars if not (c in seen or seen.add(c))]
    unique.sort(key=ord)

    font = ImageFont.truetype(str(font_path), 16)
    crop = pick_crop(font, unique)
    print(f"glyphs: {len(unique)}  crop_y: {crop}")

    blobs: list[bytes] = []
    index: list[tuple[int, int]] = []
    for i, ch in enumerate(unique):
        blob = draw_synth(ch) if ch in SYNTH else render(font, ch, crop)
        if not any(blob):
            continue  # no visible ink: leave it out so callers fall back
        index.append((ord(ch), len(blobs)))
        blobs.append(blob)

    OUT_BIN.parent.mkdir(parents=True, exist_ok=True)
    OUT_BIN.write_bytes(b"".join(blobs))

    lines = [
        "// @generated by scripts/gen-cjk-font.py -- do not edit by hand.",
        "//! Codepoint lookup table for the embedded 16x16 CJK bitmap font.",
        "//!",
        "//! Glyphs live in `assets/cjk16.bin` (32 bytes each, row-major 16x16,",
        "//! MSB first); this table maps a character to its glyph slot.",
        "",
        "/// (codepoint, glyph index), sorted by codepoint for binary search.",
        f"pub static INDEX: [(u32, u16); {len(index)}] = [",
    ]
    for cp, slot in index:
        lines.append(f"    (0x{cp:04X}, {slot}),")
    lines.append("];")
    lines.append("")
    lines.append(f"pub const GLYPH_BYTES: usize = {GLYPH_BYTES};")
    lines.append(f"pub const GLYPH_W: usize = {GLYPH_W};")
    lines.append(f"pub const GLYPH_H: usize = {GLYPH_H};")
    lines.append("")
    OUT_RS.write_text("\n".join(lines))

    total = len(blobs) * GLYPH_BYTES
    print(f"wrote {OUT_BIN} ({total} bytes) and {OUT_RS} ({len(index)} entries)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
