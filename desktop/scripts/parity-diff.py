#!/usr/bin/env python3
"""Builds side-by-side comparison sheets (Web | GPUI | abs diff) and prints MAE per screen."""

import sys
from pathlib import Path

try:
    from PIL import Image, ImageChops, ImageStat
except ImportError:
    print("Pillow not installed; skipping composite diff generation.", file=sys.stderr)
    sys.exit(0)


def compare(web_dir: Path, gpui_dir: Path, out_dir: Path) -> None:
    out_dir.mkdir(parents=True, exist_ok=True)
    for web_png in sorted(web_dir.glob("*.png")):
        gpui_png = gpui_dir / web_png.name
        if not gpui_png.exists():
            continue
        a = Image.open(web_png).convert("RGB")
        b = Image.open(gpui_png).convert("RGB")
        if b.size != a.size:
            b = b.resize(a.size, Image.Resampling.LANCZOS)
        diff = ImageChops.difference(a, b)
        mae = sum(ImageStat.Stat(diff).mean) / 3.0
        # Amplify diff 4x for easy visual inspection.
        amp = diff.point(lambda p: min(255, p * 4))
        w, h = a.size
        sheet = Image.new("RGB", (w * 3 + 8, h), (17, 17, 27))
        sheet.paste(a, (0, 0))
        sheet.paste(b, (w + 4, 0))
        sheet.paste(amp, (w * 2 + 8, 0))
        sheet.save(out_dir / f"{web_png.stem}-compare.png")
        print(f"{web_png.stem:28s} MAE={mae:5.2f}/255")


if __name__ == "__main__":
    if len(sys.argv) != 4:
        print(f"usage: {sys.argv[0]} <web_dir> <gpui_dir> <out_dir>", file=sys.stderr)
        sys.exit(2)
    compare(Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3]))
