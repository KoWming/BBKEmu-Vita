#!/usr/bin/env python3
"""Generate the PSVita LiveArea artwork from the upstream BBKEmu logos.

The only inputs are the project logos shipped at res/logo.png and
res/logo-banner.png; nothing is downloaded. Output goes to
crates/bbkemu-vita/vita/assets/ and is committed, so a normal build does not
need Pillow.

Required by the Vita system software:
  sce_sys/icon0.png                     128x128  bubble icon
  sce_sys/pic0.png                      960x544  information screen
  sce_sys/livearea/contents/bg.png      840x500  LiveArea background
  sce_sys/livearea/contents/startup.png 280x158  gate startup image

Every file must be a non-interlaced 8-bit *indexed* PNG (colour type 3). The
installer refuses a package whose LiveArea art is truecolour (colour type 6,
what PIL writes for RGB/RGBA) with error 0x8010113D, which is what made the
v0.33-v0.50 builds un-installable on hardware even though they looked fine in
Vita3K. icon0/pic0/bg are composited onto an opaque colour first (no alpha),
pic0 keeps a full 256-entry palette, and startup keeps its transparency as a
tRNS chunk on the palette.

Usage: python3 scripts/gen-vita-assets.py [--check]
"""

from __future__ import annotations

import sys
from pathlib import Path
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from PIL import Image

REPO = Path(__file__).resolve().parent.parent
LOGO = REPO / "res" / "logo.png"
BANNER = REPO / "res" / "logo-banner.png"
OUT = REPO / "crates" / "bbkemu-vita" / "vita" / "assets"

# Sampled from the upstream logo: deep navy plate, cyan and orange accents.
TOP = (9, 20, 42)
BOTTOM = (23, 44, 79)
GLOW = (44, 96, 168)


def vertical_gradient(size: tuple[int, int]) -> Image.Image:
    from PIL import Image

    w, h = size
    img = Image.new("RGB", (1, h))
    px = img.load()
    for y in range(h):
        t = y / max(1, h - 1)
        px[0, y] = tuple(round(a + (b - a) * t) for a, b in zip(TOP, BOTTOM))
    return img.resize((w, h), Image.BILINEAR)


def backdrop(size: tuple[int, int], centre_y: float, strength: float) -> Image.Image:
    """Navy gradient with a soft elliptical glow behind the logo."""
    from PIL import Image, ImageFilter

    w, h = size
    base = vertical_gradient(size).convert("RGBA")

    radius = int(max(w, h) * 0.72)
    mask = Image.radial_gradient("L").resize((radius, radius), Image.BILINEAR)
    mask = mask.point(lambda v: int((255 - v) * strength))
    glow = Image.new("RGBA", (radius, radius), GLOW + (255,))
    glow.putalpha(mask)

    layer = Image.new("RGBA", size, (0, 0, 0, 0))
    layer.paste(glow, (w // 2 - radius // 2, int(centre_y) - radius // 2), glow)
    layer = layer.filter(ImageFilter.GaussianBlur(radius * 0.08))
    return Image.alpha_composite(base, layer)


def fit(img: Image.Image, box: tuple[int, int]) -> Image.Image:
    """Scale to fit inside box, preserving aspect ratio."""
    from PIL import Image

    scale = min(box[0] / img.width, box[1] / img.height)
    return img.resize((max(1, round(img.width * scale)), max(1, round(img.height * scale))), Image.LANCZOS)


def centred(canvas: Image.Image, img: Image.Image, y: int | None = None) -> Image.Image:
    x = (canvas.width - img.width) // 2
    if y is None:
        y = (canvas.height - img.height) // 2
    canvas.alpha_composite(img, (x, y))
    return canvas


def content(img: Image.Image) -> Image.Image:
    box = img.getchannel("A").getbbox()
    return img.crop(box) if box else img


def swoosh(size: tuple[int, int]) -> Image.Image:
    """Translucent arcs echoing the motion swoosh of the upstream logo.

    Purely decorative: no text and no logo, so it stays readable when the
    system draws its own panels on top.
    """
    from PIL import Image, ImageDraw, ImageFilter

    w, h = size
    layer = Image.new("RGBA", size, (0, 0, 0, 0))
    draw = ImageDraw.Draw(layer)
    arcs = [
        ((-320, 286, 1180, 806), 196, 344, (34, 211, 238), 14, 104),
        ((-360, 322, 1220, 866), 200, 340, (249, 115, 22), 11, 88),
        ((-300, 308, 1140, 836), 204, 336, (255, 255, 255), 4, 64),
    ]
    for box, start, end, colour, width, alpha in arcs:
        draw.arc(box, start, end, fill=colour + (alpha,), width=width)
    return layer.filter(ImageFilter.GaussianBlur(5))


def flatten(img: Image.Image, ground: tuple[int, int, int]) -> Image.Image:
    """Composite an RGBA image onto an opaque colour and drop alpha."""
    from PIL import Image

    if img.mode != "RGBA":
        return img.convert("RGB")
    base = Image.new("RGBA", img.size, ground + (255,))
    return Image.alpha_composite(base, img).convert("RGB")


def index_opaque(img: Image.Image, ground: tuple[int, int, int], colours: int = 256) -> Image.Image:
    """Opaque indexed PNG-8: what icon0/pic0/bg must be (colour type 3)."""
    from PIL import Image

    return flatten(img, ground).quantize(colors=colours, method=Image.MEDIANCUT,
                                         dither=Image.Dither.FLOYDSTEINBERG)


def index_alpha(img: Image.Image, colours: int = 256) -> Image.Image:
    """Indexed PNG-8 that keeps transparency as a tRNS chunk (startup only)."""
    from PIL import Image

    return img.convert("RGBA").quantize(colors=colours, method=Image.FASTOCTREE)


def pad_palette(img: Image.Image) -> Image.Image:
    """Force a full 256-entry PLTE, as the system expects for pic0."""
    pal = list(img.getpalette() or [])
    img.putpalette(pal + [0] * (768 - len(pal)))
    return img


def build() -> dict[str, Image.Image]:
    from PIL import Image

    logo = content(Image.open(LOGO).convert("RGBA"))
    banner = content(Image.open(BANNER).convert("RGBA"))

    # Bubble icon: the full upstream mark, transparent margin kept square.
    # The Vita draws the bubble over its own plate, so the transparent margin
    # is flattened onto the same navy the backdrop uses.
    icon = Image.new("RGBA", (128, 128), (0, 0, 0, 0))
    centred(icon, fit(logo, (120, 120)))

    # LiveArea background. No logo here on purpose: the system draws the gate
    # panel near the middle of the screen (measured on Vita3K: screen
    # 344..617 x 213..372, i.e. bg-local x 284..557, y 138..297 once bg sits at
    # (60,75)), and the gate already shows the mark on startup.png. Keeping the
    # background to gradient plus motion arcs avoids both the overlap and the
    # duplicated logo the earlier two-logo layout produced.
    bg = backdrop((840, 500), centre_y=95, strength=0.5)
    bg.alpha_composite(swoosh((840, 500)))

    # Gate startup image. Vita draws its own translucent "start" strip over the
    # lower part of this 280x158 panel, so the logo stays in the upper half.
    startup = Image.new("RGBA", (280, 158), (0, 0, 0, 0))
    centred(startup, fit(banner, (236, 78)), y=3)

    # Information screen: no system panel is drawn over it.
    pic0 = backdrop((960, 544), centre_y=252, strength=0.6)
    centred(pic0, fit(banner, (860, 330)), y=104)

    return {
        "sce_sys/icon0.png": index_opaque(icon, TOP),
        "sce_sys/pic0.png": pad_palette(index_opaque(pic0, BOTTOM)),
        "sce_sys/livearea/contents/bg.png": index_opaque(bg, BOTTOM),
        "sce_sys/livearea/contents/startup.png": index_alpha(startup),
    }


TEMPLATE = """<?xml version="1.0" encoding="utf-8"?>
<livearea style="a1" format-ver="01.00" content-rev="1">
\t<livearea-background>
\t\t<image>bg.png</image>
\t</livearea-background>
\t<gate>
\t\t<startup-image>startup.png</startup-image>
\t</gate>
</livearea>
"""


def save_all(images: dict[str, Image.Image]) -> None:
    for rel, img in images.items():
        path = OUT / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        # bits=8: never let Pillow shrink a small palette to 1/2/4-bit, the
        # system expects 8 bits per channel for every LiveArea image.
        img.save(path, "PNG", optimize=True, bits=8)
    (OUT / "sce_sys/livearea/contents/template.xml").write_text(TEMPLATE, encoding="utf-8")


def png_header(path: Path) -> tuple[int, int, int, int, bool, int]:
    """(width, height, bit depth, colour type, has tRNS, palette entries)."""
    data = path.read_bytes()
    pos, ihdr, trns, plte = 8, None, False, 0
    while pos + 8 <= len(data):
        length = int.from_bytes(data[pos : pos + 4], "big")
        tag = data[pos + 4 : pos + 8]
        body = data[pos + 8 : pos + 8 + length]
        if tag == b"IHDR":
            ihdr = (int.from_bytes(body[0:4], "big"), int.from_bytes(body[4:8], "big"), body[8], body[9])
        elif tag == b"tRNS":
            trns = True
        elif tag == b"PLTE":
            plte = length // 3
        elif tag == b"IEND":
            break
        pos += 12 + length
    assert ihdr is not None, f"{path}: no IHDR"
    return ihdr[0], ihdr[1], ihdr[2], ihdr[3], trns, plte


def check() -> int:
    # (rel, width, height, exact 256-colour palette, transparency allowed)
    expected = [
        ("sce_sys/icon0.png", 128, 128, False, False),
        ("sce_sys/pic0.png", 960, 544, True, False),
        ("sce_sys/livearea/contents/bg.png", 840, 500, False, False),
        ("sce_sys/livearea/contents/startup.png", 280, 158, False, True),
    ]
    failures = []
    for rel, w, h, full_palette, alpha_ok in expected:
        path = OUT / rel
        if not path.is_file():
            failures.append(f"{rel}: missing")
            continue
        pw, ph, depth, ctype, trns, entries = png_header(path)
        if (pw, ph) != (w, h):
            failures.append(f"{rel}: {pw}x{ph} != {w}x{h}")
        if ctype != 3:
            failures.append(f"{rel}: colour type {ctype}, expected 3 (indexed) - the Vita refuses to install otherwise (0x8010113D)")
        if depth != 8:
            failures.append(f"{rel}: bit depth {depth}, expected 8")
        if full_palette and entries != 256:
            failures.append(f"{rel}: palette has {entries} entries, expected 256")
        if trns and not alpha_ok:
            failures.append(f"{rel}: has tRNS transparency, not allowed here")
    tmpl = OUT / "sce_sys/livearea/contents/template.xml"
    if not tmpl.is_file():
        failures.append("template.xml: missing")
    elif "bg.png" not in tmpl.read_text(encoding="utf-8"):
        failures.append("template.xml: does not reference bg.png")
    for item in failures:
        print(f"FAIL {item}")
    if failures:
        return 1
    print(f"OK {len(expected)} indexed images (colour type 3) + template.xml")
    return 0


def main() -> int:
    if "--check" in sys.argv[1:]:
        return check()
    for src in (LOGO, BANNER):
        if not src.is_file():
            print(f"missing source logo: {src}", file=sys.stderr)
            return 2
    save_all(build())
    return check()


if __name__ == "__main__":
    raise SystemExit(main())
