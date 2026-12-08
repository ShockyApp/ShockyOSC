"""Generates the VRChat menu icons in the Shocky logo's style: amber on the graphite tile, with the part that differs in white.

Run from the repo root:  uv run --with resvg-py assets/make_icons.py
Writes an SVG and a 256 px PNG (VRChat's largest menu icon) for each one to assets/menu/.
"""
from math import cos, radians, sin
from pathlib import Path

import resvg_py

# From the Shocky server's logo/make_logo.py and server/static/ui.css
SIZE, RADIUS = 64, 14
TILE, EDGE = "#19191b", "rgba(237,237,237,0.16)"
AMBER, WHITE = "#f0a83c", "#ededed"
BOLT = [(37, 8), (18, 35), (30, 35), (27, 56), (46, 28), (34, 28)]
DIM = "#4a4a4d"


def bolt(x: float, scale: float = 0.84, colour: str = AMBER) -> str:
    """The logo's bolt, centred on x."""
    points = "L".join(f"{x + (px - 32) * scale:.2f} {32 + (py - 32) * scale:.2f}" for px, py in BOLT)
    return f'<path d="M{points}Z" fill="{colour}" stroke="{colour}" stroke-width="1.5" stroke-linejoin="round"/>'


def line(d: str, colour: str = WHITE) -> str:
    return (f'<path d="{d}" fill="none" stroke="{colour}" stroke-width="5" '
            'stroke-linecap="round" stroke-linejoin="round"/>')


def point(r: float, degrees: float) -> str:
    """On a circle around the centre, clockwise from 12 o'clock."""
    a = radians(degrees)
    return f"{32 + r * sin(a):.2f} {32 - r * cos(a):.2f}"


def gear(teeth: int = 8) -> str:
    step = 360 / teeth
    corners = [(18.5, -0.3), (24, -0.19), (24, 0.19), (18.5, 0.3)]  # radius, and where in the step
    d = "L".join(point(r, (i + at) * step) for i in range(teeth) for r, at in corners)
    return f'<path d="M{d}Z" fill="{AMBER}" stroke="{AMBER}" stroke-width="3" stroke-linejoin="round"/>'


# No rings in min and max: VRChat draws its own dial around them
ICONS = {
    "time": ("Time", line("M32 11A21 21 0 1 1 31.99 11Z", AMBER) + line("M32 20V32L40 37")),
    "min": ("Minimum", bolt(32, 1.02, DIM) + bolt(32, 0.42)),
    "max": ("Maximum", bolt(32, 1.02)),
    "left": ("Left shocker", bolt(44) + line("M11 20V44H24")),
    "right": ("Right shocker", bolt(19.5) + line("M41 44V20H47.5A7 7 0 0 1 47.5 34H41M47.5 34L54.5 44")),
    "settings": ("Settings", gear() + bolt(32, 0.56, TILE)),
}

if __name__ == "__main__":
    out = Path(__file__).resolve().parent / "menu"
    out.mkdir(exist_ok=True)
    for name, (title, art) in ICONS.items():
        svg = (
            f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {SIZE} {SIZE}"><title>{title}</title>'
            f'<rect x="0.5" y="0.5" width="{SIZE - 1}" height="{SIZE - 1}" rx="{RADIUS}" fill="{TILE}" stroke="{EDGE}"/>'
            f"{art}</svg>\n"
        )
        (out / f"{name}.svg").write_text(svg, encoding="utf-8")
        (out / f"{name}.png").write_bytes(bytes(resvg_py.svg_to_bytes(svg_string=svg, width=256, height=256)))
    print(f"wrote {len(ICONS)} icons to {out}")
