"""Vẽ icon tre-term bằng code (SVG, render bằng rsvg-convert), cùng bộ với icon Claude Sessions và agent-client:
ô xanh lá bo góc, sáng nhẹ từ trên xuống; trên đó là tấm card sáng ở góc trên phải vẽ cửa sổ terminal (ba chấm,
các dòng lệnh, con trỏ) và badge bóng ở góc dưới trái có dấu nhắc ">_" trắng, mỗi thứ có bóng đổ mềm. Ô 824 px
trong khung 1024, có bóng bên dưới (lưới icon macOS).

    python3 tools/app-icon.py [THƯ_MỤC]      # cần rsvg-convert (librsvg); mặc định packaging/icons

Ghi packaging/icons/hicolor/<cỡ>/apps/tre-term.png cho các cỡ PKGBUILD cài, và tre-term-1024.png (bản lớn).
"""
import math
import os
import subprocess
import sys
import tempfile

# màu ô, badge và nét trên card: xanh lá
TOP, BOTTOM, DEEP, INK = "#72E6A0", "#17B25A", "#0A6A34", "#1BAF5A"

W = 1024
TILE_RX = 236
CX0, CY0, CW, CH, CRX = 388, 150, 500, 580, 58  # tấm card
BX, BY, BS, BRX = 112, 468, 440, 104  # badge
GX, GY = BX + BS / 2, BY + BS / 2  # tâm của dấu trên badge
GRID, GRID_AT = 824, 100  # cỡ ô và lề của nó trong khung 1024


def line(x1, y1, x2, y2, color, op=1.0, w=24):
    return (f'<line x1="{x1:.1f}" y1="{y1:.1f}" x2="{x2:.1f}" y2="{y2:.1f}" stroke="{color}" stroke-opacity="{op}" '
            f'stroke-width="{w}" stroke-linecap="round"/>')


def rrect(x, y, w, h, rx, fill, op=1.0):
    return f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{rx}" fill="{fill}" fill-opacity="{op}"/>'


def circle(x, y, r, fill, op=1.0):
    return f'<circle cx="{x}" cy="{y}" r="{r}" fill="{fill}" fill-opacity="{op}"/>'


def chevron(x, y, s, color, op=1.0, w=14):
    return (f'<polyline points="{x},{y - s} {x + s},{y} {x},{y + s}" fill="none" stroke="{color}" stroke-opacity="{op}" '
            f'stroke-width="{w}" stroke-linecap="round" stroke-linejoin="round"/>')


def card(ink):
    """Cửa sổ terminal: ba chấm, các dòng lệnh (dấu nhắc rồi kết quả), dòng cuối có con trỏ."""
    s = [circle(452, 212, 15, ink), circle(496, 212, 15, ink, 0.55), circle(540, 212, 15, ink, 0.3)]
    s += [chevron(446, 292, 17, ink), line(492, 292, 760, 292, ink)]
    s += [line(450, 358, 826, 358, ink, 0.72), line(450, 424, 706, 424, ink, 0.72)]
    s += [line(612, 522, 826, 522, ink, 0.72)]
    s += [chevron(606, 588, 17, ink), rrect(650, 566, 34, 46, 7, ink)]
    s += [line(612, 654, 760, 654, ink, 0.72)]
    return "".join(s)


def glyph():
    """Dấu nhắc >_."""
    return (f'<polyline points="{GX - 104},{GY - 92} {GX - 10},{GY} {GX - 104},{GY + 92}" fill="none" stroke="#fff" '
            f'stroke-width="50" stroke-linecap="round" stroke-linejoin="round"/>'
            + line(GX + 28, GY + 92, GX + 120, GY + 92, "#fff", 1, 50))


def tile():
    big = f"translate({GX},{GY}) scale(1.16) translate({-GX},{-GY})"
    return f"""
<defs>
  <clipPath id="clip"><rect width="{W}" height="{W}" rx="{TILE_RX}"/></clipPath>
  <linearGradient id="tg" x1="0.2" y1="0" x2="0.5" y2="1"><stop offset="0" stop-color="{TOP}"/><stop offset="1" stop-color="{BOTTOM}"/></linearGradient>
  <radialGradient id="th" cx="0.22" cy="0.06" r="0.85"><stop offset="0" stop-color="#fff" stop-opacity="0.30"/><stop offset="0.6" stop-color="#fff" stop-opacity="0"/></radialGradient>
  <linearGradient id="tb" x1="0" y1="0" x2="0" y2="1"><stop offset="0.80" stop-color="{DEEP}" stop-opacity="0"/><stop offset="1" stop-color="{DEEP}" stop-opacity="0.30"/></linearGradient>
  <linearGradient id="rim" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#fff" stop-opacity="0.55"/><stop offset="0.22" stop-color="#fff" stop-opacity="0"/><stop offset="0.85" stop-color="#fff" stop-opacity="0"/><stop offset="1" stop-color="{DEEP}" stop-opacity="0.35"/></linearGradient>
  <linearGradient id="cg" x1="0" y1="0" x2="0.8" y2="1"><stop offset="0" stop-color="#fff" stop-opacity="0.96"/><stop offset="1" stop-color="#fff" stop-opacity="0.80"/></linearGradient>
  <radialGradient id="bh" cx="0.25" cy="0.05" r="0.9"><stop offset="0" stop-color="#fff" stop-opacity="0.28"/><stop offset="0.6" stop-color="#fff" stop-opacity="0"/></radialGradient>
  <filter id="blur24" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="24"/></filter>
  <filter id="blur14" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="14"/></filter>
  <filter id="blur6" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="6"/></filter>
</defs>
<g clip-path="url(#clip)">
  <rect width="{W}" height="{W}" fill="url(#tg)"/>
  <rect width="{W}" height="{W}" fill="url(#th)"/>
  <rect width="{W}" height="{W}" fill="url(#tb)"/>
  <rect x="{CX0}" y="{CY0 + 18}" width="{CW}" height="{CH}" rx="{CRX}" fill="{DEEP}" fill-opacity="0.22" filter="url(#blur14)"/>
  <rect x="{CX0}" y="{CY0}" width="{CW}" height="{CH}" rx="{CRX}" fill="url(#cg)"/>
  <rect x="{CX0 + 2}" y="{CY0 + 2}" width="{CW - 4}" height="{CH - 4}" rx="{CRX - 2}" fill="none" stroke="#fff" stroke-opacity="0.7" stroke-width="3"/>
  {card(INK)}
  <rect x="{BX}" y="{BY + 26}" width="{BS}" height="{BS}" rx="{BRX}" fill="{DEEP}" fill-opacity="0.50" filter="url(#blur24)"/>
  <rect x="{BX}" y="{BY}" width="{BS}" height="{BS}" rx="{BRX}" fill="url(#tg)"/>
  <rect x="{BX}" y="{BY}" width="{BS}" height="{BS}" rx="{BRX}" fill="url(#bh)"/>
  <rect x="{BX + 3}" y="{BY + 3}" width="{BS - 6}" height="{BS - 6}" rx="{BRX - 3}" fill="none" stroke="url(#rim)" stroke-width="6"/>
  <g transform="translate(0,9)" opacity="0.32" filter="url(#blur6)"><g transform="{big}">{glyph().replace('#fff', DEEP)}</g></g>
  <g transform="{big}">{glyph()}</g>
  <rect x="3" y="3" width="{W - 6}" height="{W - 6}" rx="{TILE_RX - 3}" fill="none" stroke="url(#rim)" stroke-width="6"/>
</g>"""


def svg():
    k = GRID / W
    r = TILE_RX * k
    return f"""<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{W}" viewBox="0 0 {W} {W}">
<defs>
  <filter id="sh1" x="-20%" y="-20%" width="140%" height="140%"><feGaussianBlur stdDeviation="28"/></filter>
  <filter id="sh2" x="-20%" y="-20%" width="140%" height="140%"><feGaussianBlur stdDeviation="10"/></filter>
</defs>
<rect x="{GRID_AT}" y="{GRID_AT + 20}" width="{GRID}" height="{GRID}" rx="{r}" fill="#000" fill-opacity="0.22" filter="url(#sh1)"/>
<rect x="{GRID_AT}" y="{GRID_AT + 8}" width="{GRID}" height="{GRID}" rx="{r}" fill="#000" fill-opacity="0.22" filter="url(#sh2)"/>
<g transform="translate({GRID_AT},{GRID_AT}) scale({k})">{tile()}</g>
</svg>
"""


SIZES = (16, 22, 24, 32, 48, 64, 128, 256, 512)


def main(out):
    with tempfile.TemporaryDirectory() as t:
        src = os.path.join(t, "icon.svg")
        with open(src, "w") as f:
            f.write(svg())
        files = [(os.path.join(out, "hicolor", f"{n}x{n}", "apps", "tre-term.png"), n) for n in SIZES]
        files.append((os.path.join(out, "tre-term-1024.png"), 1024))
        for path, n in files:
            os.makedirs(os.path.dirname(path), exist_ok=True)
            subprocess.run(["rsvg-convert", "-w", str(n), "-h", str(n), src, "-o", path], check=True)
    print(f"{out}: hicolor/*/apps/tre-term.png, tre-term-1024.png")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "packaging", "icons"))
