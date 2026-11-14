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
All must be non-interlaced 8-bit PNGs.

Usage: python3 scripts/gen-vita-assets.py [--check]
"""

from __future__ import annotations

import sys
from pathlib import Path

from PIL import Image, ImageFilter

REPO = Path(__file__).resolve().parent.parent
LOGO = REPO / "res" / "logo.png"
BANNER = REPO / "res" / "logo-banner.png"
OUT = REPO / "crates" / "bbkemu-vita" / "vita" / "assets"

# Sampled from the upstream logo: deep navy plate, cyan and orange accents.
TOP = (9, 20, 42)
BOTTOM = (23, 44, 79)
GLOW = (44, 96, 168)


def vertical_gradient(size: tuple[int, int]) -> Image.Image:
    w, h = size
    img = Image.new("RGB", (1, h))
    px = img.load()
    for y in range(h):
        t = y / max(1, h - 1)
        px[0, y] = tuple(round(a + (b - a) * t) for a, b in zip(TOP, BOTTOM))
    return img.resize((w, h), Image.BILINEAR)


def backdrop(size: tuple[int, int], centre_y: float, strength: float) -> Image.Image:
    """Navy gradient with a soft elliptical glow behind the logo."""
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
    from PIL import ImageDraw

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


def build() -> dict[str, Image.Image]:
    logo = content(Image.open(LOGO).convert("RGBA"))
    banner = content(Image.open(BANNER).convert("RGBA"))

    # Bubble icon: the full upstream mark, transparent margin kept square.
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
        "sce_sys/icon0.png": icon,
        "sce_sys/pic0.png": pic0,
        "sce_sys/livearea/contents/bg.png": bg,
        "sce_sys/livearea/contents/startup.png": startup,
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
        img.save(path, "PNG", optimize=True)
    (OUT / "sce_sys/livearea/contents/template.xml").write_text(TEMPLATE, encoding="utf-8")


def check() -> int:
    expected = {
        "sce_sys/icon0.png": (128, 128),
        "sce_sys/pic0.png": (960, 544),
        "sce_sys/livearea/contents/bg.png": (840, 500),
        "sce_sys/livearea/contents/startup.png": (280, 158),
    }
    failures = []
    for rel, size in expected.items():
        path = OUT / rel
        if not path.is_file():
            failures.append(f"{rel}: missing")
            continue
        img = Image.open(path)
        if img.size != size:
            failures.append(f"{rel}: {img.size} != {size}")
        if img.mode not in ("RGB", "RGBA"):
            failures.append(f"{rel}: mode {img.mode}")
        if img.info.get("interlace"):
            failures.append(f"{rel}: interlaced")
    tmpl = OUT / "sce_sys/livearea/contents/template.xml"
    if not tmpl.is_file():
        failures.append("template.xml: missing")
    elif "bg.png" not in tmpl.read_text(encoding="utf-8"):
        failures.append("template.xml: does not reference bg.png")
    for item in failures:
        print(f"FAIL {item}")
    if failures:
        return 1
    print(f"OK {len(expected)} images + template.xml")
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
