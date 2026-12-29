"""Draws the icon and the picture of the installer from the shapes of the logo.

The icon is its i, with the lightning bolt, on the same tile as Pidi's.
"""

import re
from pathlib import Path

from PIL import Image, ImageDraw

INK, PAPER, ORANGE = "#16181D", "#F6F7FA", "#FF4F2E"
FINE = 8
ART = Path(__file__).parent.parent / "arte"


def shapes() -> list[tuple[list[tuple[float, float]], str]]:
    """The outlines of the logo, with their colour over a dark background."""
    logo = (ART / "fiu-estatico.svg").read_text()
    found = []
    for path in re.findall(r' d="([^"]+)"', logo):
        color = ORANGE if path.startswith("M121") else PAPER
        points: list[tuple[float, float]] = []
        for command, text in re.findall(r"([MHVLC])([^MHVLCZ]*)", path):
            n = [float(number) for number in re.findall(r"-?[\d.]+", text)]
            if command in "ML":
                points += zip(n[::2], n[1::2])
            elif command == "H":
                points.append((n[0], points[-1][1]))
            elif command == "V":
                points.append((points[-1][0], n[0]))
            else:
                for i in range(0, len(n), 6):
                    p = [points[-1], *zip(n[i : i + 6 : 2], n[i + 1 : i + 6 : 2])]
                    for step in range(1, 17):
                        t = step / 16
                        w = [(1 - t) ** 3, 3 * t * (1 - t) ** 2, 3 * t * t * (1 - t), t**3]
                        points.append(tuple(sum(a * q[k] for a, q in zip(w, p)) for k in (0, 1)))
        found.append((points, color))
    return found


def tile(side: int) -> Image.Image:
    big = side * FINE
    image = Image.new("RGBA", (big, big))
    draw = ImageDraw.Draw(image)
    margin = big / 64 if side > 32 else 0
    draw.rounded_rectangle((margin, margin, big - 1 - margin, big - 1 - margin), big * 0.24, INK)
    # Small ones need to fill more of the tile.
    scale = big * (0.8 if side <= 32 else 0.72) / 132
    left, top = big / 2 - 124 * scale, big / 2 - 58 * scale
    for points, color in shapes():
        if 100 <= points[0][0] <= 121:
            draw.polygon([(left + x * scale, top + y * scale) for x, y in points], color)
    return image.resize((side, side), Image.LANCZOS)


def installer() -> Image.Image:
    width, height = 328, 628
    image = Image.new("RGB", (width * FINE, height * FINE), INK)
    draw = ImageDraw.Draw(image)
    scale = 200 / 259 * FINE
    left, top = (width * FINE - 259 * scale) / 2, (height * FINE - 124 * scale) / 2
    for points, color in shapes():
        draw.polygon([(left + x * scale, top + y * scale) for x, y in points], color)
    return image.resize((width, height), Image.LANCZOS)


images = [tile(side) for side in (256, 128, 64, 48, 40, 32, 24, 20, 16)]
images[0].save(ART / "fiu.ico", append_images=images[1:], sizes=[i.size for i in images])
images[0].save(ART / "fiu-icono.png")
installer().save(ART / "instalador.bmp")
