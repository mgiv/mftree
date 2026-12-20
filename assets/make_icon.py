"""Generate the MFTree app icon (assets/mftree.ico and assets/icon-256.png).

The mark matches the in-app logo: a mint-to-blue rounded square holding three darker
treemap tiles. Run from the project root:  python assets/make_icon.py
"""
from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent
S = 2048          # supersampled master
MARGIN = 64       # 3.1% transparent margin around the rounded square
RADIUS = 560      # matches the header logo's 10/34 corner ratio

ACCENT = (0x5E, 0xEA, 0xD4)
BLUE = (0x60, 0xA5, 0xFA)
INK = (0x05, 0x2A, 0x27)


def lerp(a, b, t):
    return tuple(round(a[i] + (b[i] - a[i]) * t) for i in range(3))


def gradient_square():
    """Mint (top-left) to blue (bottom-right) square, 1080p source upscaled."""
    n = 512
    small = Image.new("RGB", (n, n))
    px = small.load()
    for y in range(n):
        for x in range(n):
            t = (x + y) / (2 * (n - 1))
            # Slight ease so the mint stays bright and the blue deepens towards the corner.
            t = t ** 1.08
            px[x, y] = lerp(ACCENT, BLUE, t)
    return small.resize((S, S), Image.Resampling.BICUBIC)


def render_master():
    base = gradient_square().convert("RGBA")

    # Rounded-square mask.
    mask = Image.new("L", (S, S), 0)
    md = ImageDraw.Draw(mask)
    md.rounded_rectangle((MARGIN, MARGIN, S - MARGIN, S - MARGIN), radius=RADIUS, fill=255)

    canvas = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    canvas.paste(base, (0, 0), mask)

    # Tile geometry copied from the in-app mark (34-unit logo scaled to the 2048 canvas).
    k = (S - 2 * MARGIN) / 34.0

    def box(ox, oy, w, h):
        return (MARGIN + ox * k, MARGIN + oy * k, MARGIN + (ox + w) * k, MARGIN + (oy + h) * k)

    tiles = [
        (box(7, 7, 11, 20), 0.88),
        (box(20, 7, 8, 9), 0.72),
        (box(20, 18, 8, 9), 0.56),
    ]
    overlay = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    od = ImageDraw.Draw(overlay)
    for rect, alpha in tiles:
        od.rounded_rectangle(rect, radius=2.7 * k, fill=INK + (round(255 * alpha),))

    # Inner rim: a faint light stroke that keeps the square crisp on light and dark themes.
    od.rounded_rectangle(
        (MARGIN + 10, MARGIN + 10, S - MARGIN - 10, S - MARGIN - 10),
        radius=RADIUS - 10,
        outline=(255, 255, 255, 42),
        width=10,
    )
    canvas = Image.alpha_composite(canvas, overlay)
    return canvas


def main():
    master = render_master()
    png256 = master.resize((256, 256), Image.Resampling.LANCZOS)
    png256.save(ROOT / "icon-256.png")

    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    frames = [master.resize((s, s), Image.Resampling.LANCZOS) for s in sizes]
    # Pillow writes a multi-resolution ICO from the largest frame when sizes are given,
    # so pass the 256 px frame and let it derive the rest; our own frames are sharper only
    # marginally, but using save(append_images=...) is not supported for ICO. Keep the
    # standard path with explicit sizes to guarantee every size is present.
    png256.save(ROOT / "mftree.ico", format="ICO", sizes=[(s, s) for s in sizes])
    print("wrote", ROOT / "mftree.ico", "and", ROOT / "icon-256.png")


if __name__ == "__main__":
    main()
