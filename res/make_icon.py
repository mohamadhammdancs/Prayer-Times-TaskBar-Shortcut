"""Draws the PrayerBar icon (res/prayerbar.ico) with Pillow: a white crescent on a green tile.

Every size is drawn at 4x and downscaled. Run: python res/make_icon.py
"""
from pathlib import Path

from PIL import Image, ImageDraw

SIZES = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]
SS = 4  # supersampling factor


def draw(size: int) -> Image.Image:
    S = size * SS
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    margin = round(S * 0.04)
    ImageDraw.Draw(img).rounded_rectangle(
        [margin, margin, S - margin - 1, S - margin - 1], radius=round(S * 0.22), fill=(16, 120, 84, 255)
    )

    # Crescent: a white disc with an offset disc cut out of it.
    mask = Image.new("L", (S, S), 0)
    md = ImageDraw.Draw(mask)
    r = S * 0.30
    cx, cy = S * 0.46, S * 0.50
    md.ellipse([cx - r, cy - r, cx + r, cy + r], fill=255)
    r2 = r * 0.82
    cx2, cy2 = cx + S * 0.15, cy - S * 0.05
    md.ellipse([cx2 - r2, cy2 - r2, cx2 + r2, cy2 + r2], fill=0)
    img.paste((255, 255, 255, 255), (0, 0), mask)
    return img.resize((size, size), Image.LANCZOS)


def main() -> None:
    out = Path(__file__).with_name("prayerbar.ico")
    images = [draw(s) for s in SIZES]
    images[-1].save(out, format="ICO", sizes=[(s, s) for s in SIZES], append_images=images[:-1])
    images[-1].save(out.with_suffix(".png"))
    print(f"wrote {out} ({out.stat().st_size} bytes)")


if __name__ == "__main__":
    main()
