#!/usr/bin/env python3
"""Generate embedded RGBA PS Vita hardware button sprites for bbkemu-vita.

Reads sliced transparent PNGs from docs/ui-design-v3/buttons/ and writes
`crates/bbkemu-vita/src/sprites.rs` with two pre-filtered Lanczos sizes per
icon (standard 20-22px for bottom bars/pills, compact 15-17px for cards/hints)
packed as 256-color ABGR palettes + u8 index tables (~22 KiB total in .rodata).
"""
from __future__ import annotations

import argparse
import os
import pathlib
from PIL import Image

REPO = pathlib.Path(__file__).resolve().parent.parent
OUT_RS = REPO / "crates" / "bbkemu-vita" / "src" / "sprites.rs"

# (enum_variant, filename, std_height, compact_height)
SPECS = [
    ("Circle",      "circle.png",       20, 16),
    ("Cross",       "cross.png",        20, 16),
    ("Triangle",    "triangle.png",     20, 16),
    ("Square",      "square.png",       20, 17),
    ("LTrigger",    "l_trigger.png",    17, 14),
    ("RTrigger",    "r_trigger.png",    17, 14),
    ("Start",       "start.png",        18, 15),
    ("Select",      "select.png",       18, 15),
    ("DPad",        "dpad.png",         21, 17),
    ("TouchScreen", "touch_screen.png", 18, 15),
]


def pack_quantized(im: Image.Image) -> tuple[int, int, list[int], list[int]]:
    w, h = im.size
    # Quantize RGBA with fast octree to <=256 colors for compact .rodata
    q = im.quantize(colors=256, method=Image.Quantize.FASTOCTREE)
    rgba_im = q.convert("RGBA")
    # Build unique ABGR u32 palette directly from quantized RGBA pixels
    pal_map: dict[int, int] = {0: 0}
    pal: list[int] = [0]
    indices: list[int] = []
    for r, g, b, a in rgba_im.getdata():
        if a < 8:
            indices.append(0)
            continue
        abgr = (a << 24) | (b << 16) | (g << 8) | r
        idx = pal_map.get(abgr)
        if idx is None:
            idx = len(pal)
            pal_map[abgr] = idx
            pal.append(abgr)
        indices.append(idx)
    assert len(pal) <= 256, f"palette overflow: {len(pal)}"
    return w, h, pal, indices


def emit_sprite(const_prefix: str, src: Image.Image, target_h: int) -> tuple[str, str, int]:
    w = max(1, round(src.width * (target_h / src.height)))
    resized = src.resize((w, target_h), Image.Resampling.LANCZOS)
    w, h, pal, indices = pack_quantized(resized)
    pal_hex = ", ".join(f"0x{c:08X}" for c in pal)
    idx_str = ", ".join(str(i) for i in indices)
    defs = (
        f"const {const_prefix}_PAL: [u32; {len(pal)}] = [{pal_hex}];\n"
        f"const {const_prefix}_IDX: [u8; {len(indices)}] = [{idx_str}];\n"
    )
    expr = f"SpriteData {{ w: {w}, h: {h}, pal: &{const_prefix}_PAL, idx: &{const_prefix}_IDX }}"
    byte_cost = len(pal) * 4 + len(indices)
    return defs, expr, byte_cost


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument(
        "--buttons-dir",
        required=True,
        help="directory containing sliced transparent Vita button PNGs",
    )
    args = ap.parse_args()
    btn_dir = pathlib.Path(args.buttons_dir)

    defs_out: list[str] = []
    std_arms: list[str] = []
    cmp_arms: list[str] = []
    total_bytes = 0

    for variant, fname, std_h, cmp_h in SPECS:
        src = Image.open(btn_dir / fname).convert("RGBA")
        up = variant.upper()
        d1, e1, b1 = emit_sprite(f"{up}_STD", src, std_h)
        d2, e2, b2 = emit_sprite(f"{up}_CMP", src, cmp_h)
        defs_out.append(d1)
        defs_out.append(d2)
        std_arms.append(f"        BtnSprite::{variant} => {e1},")
        cmp_arms.append(f"        BtnSprite::{variant} => {e2},")
        total_bytes += b1 + b2

    variants = "\n".join(f"    {v}," for v, _, _, _ in SPECS)
    code = f"""//! Auto-generated PS Vita hardware button sprites (see `scripts/gen-vita-sprites.py`).
//! Total packed `.rodata` footprint: {total_bytes} bytes.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BtnSprite {{
{variants}
}}

#[derive(Clone, Copy)]
pub struct SpriteData {{
    pub w: i32,
    pub h: i32,
    pub pal: &'static [u32],
    pub idx: &'static [u8],
}}

pub fn sprite_data(sp: BtnSprite, compact: bool) -> SpriteData {{
    if compact {{
        match sp {{
{chr(10).join(cmp_arms)}
        }}
    }} else {{
        match sp {{
{chr(10).join(std_arms)}
        }}
    }}
}}

{"".join(defs_out)}"""
    OUT_RS.write_text(code, encoding="utf-8")
    os.chmod(OUT_RS, 0o644)
    print(f"Wrote {OUT_RS} ({total_bytes} bytes in .rodata)")


if __name__ == "__main__":
    main()
