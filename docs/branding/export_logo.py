"""Export the Ackee Engine logo: SVGs with outlined text, PNGs and a Windows .ico.

Everything is drawn from one description of the artwork, so the SVG and the PNG
can never drift apart. Text is converted to outlines with fontTools; the raster
side is a small scanline rasteriser (analytic coverage across a row, 4 sub-rows
down the page), so no image libraries are needed.
"""

import math
import os
import struct
import zlib
from array import array

from fontTools.pens.basePen import BasePen
from fontTools.ttLib import TTFont

HERE = os.path.dirname(os.path.abspath(__file__))
# The repository root, so paths below read like the paths in the repository.
OUT = os.environ.get("ACKEE_OUT", os.path.abspath(os.path.join(HERE, "..", "..")))
# Where AzeretMono-400.ttf and AzeretMono-700.ttf are; see README.md in this folder.
FONTS = os.environ.get("ACKEE_FONTS", HERE)

# ---------------------------------------------------------------- palette

RUST = "#CE422B"
CPP_LIGHT = "#00599C"
CPP_DARK = "#3C8BD4"
ARIL = "#F2D48A"
SEED = "#17130F"
WHITE = "#FFFFFF"

INK_ON_LIGHT = "#1B1A17"
SUB_ON_LIGHT = "#5E6158"
INK_ON_SEED = "#F4EFE6"
SUB_ON_SEED = "#A8A296"
INK_ON_ARIL = "#17130F"
SUB_ON_ARIL = "#5A4A22"

UPM = 1000.0
TRACKING = -0.04  # em, matches the letter-spacing the wordmark is set with


def hex_rgb(value):
    value = value.lstrip("#")
    return tuple(int(value[i : i + 2], 16) / 255.0 for i in (0, 2, 4))


# ---------------------------------------------------------------- shapes
# A shape carries both an SVG element and flattened contours for the rasteriser.


class Shape:
    def __init__(self, svg, contours, fill, opacity=1.0):
        self.svg = svg
        self.contours = contours
        self.rgb = hex_rgb(fill)
        self.opacity = opacity


def fmt(v):
    return f"{v:.3f}".rstrip("0").rstrip(".")


def polygon(points, fill, opacity=1.0):
    pts = " ".join(f"{fmt(x)},{fmt(y)}" for x, y in points)
    op = "" if opacity == 1.0 else f' opacity="{opacity}"'
    return Shape(f'<polygon points="{pts}" fill="{fill}"{op}/>', [list(points)], fill, opacity)


def circle(cx, cy, r, fill, opacity=1.0):
    steps = max(24, int(r * 2))
    contour = [
        (cx + r * math.cos(2 * math.pi * i / steps), cy + r * math.sin(2 * math.pi * i / steps))
        for i in range(steps)
    ]
    op = "" if opacity == 1.0 else f' opacity="{opacity}"'
    svg = f'<circle cx="{fmt(cx)}" cy="{fmt(cy)}" r="{fmt(r)}" fill="{fill}"{op}/>'
    return Shape(svg, [contour], fill, opacity)


def ellipse(cx, cy, rx, ry, angle_deg, fill, opacity=1.0):
    steps = max(24, int(rx * 4))
    a = math.radians(angle_deg)
    contour = []
    for i in range(steps):
        t = 2 * math.pi * i / steps
        x, y = rx * math.cos(t), ry * math.sin(t)
        contour.append((cx + x * math.cos(a) - y * math.sin(a), cy + x * math.sin(a) + y * math.cos(a)))
    op = "" if opacity == 1.0 else f' opacity="{opacity}"'
    svg = (
        f'<ellipse cx="{fmt(cx)}" cy="{fmt(cy)}" rx="{fmt(rx)}" ry="{fmt(ry)}" fill="{fill}"{op}'
        + (f' transform="rotate({fmt(angle_deg)} {fmt(cx)} {fmt(cy)})"' if angle_deg else "")
        + "/>"
    )
    return Shape(svg, [contour], fill, opacity)


def rounded_rect(x, y, w, h, r, fill):
    r = min(r, w / 2, h / 2)
    contour = []
    steps = 24
    corners = [
        (x + w - r, y + r, -90),
        (x + w - r, y + h - r, 0),
        (x + r, y + h - r, 90),
        (x + r, y + r, 180),
    ]
    for cx, cy, start in corners:
        for i in range(steps + 1):
            t = math.radians(start + 90 * i / steps)
            contour.append((cx + r * math.cos(t), cy + r * math.sin(t)))
    svg = (
        f'<rect x="{fmt(x)}" y="{fmt(y)}" width="{fmt(w)}" height="{fmt(h)}" '
        f'rx="{fmt(r)}" fill="{fill}"/>'
    )
    return Shape(svg, [contour], fill)


# ---------------------------------------------------------------- text


class OutlinePen(BasePen):
    """Collects a glyph as flattened contours and as an SVG path."""

    def __init__(self, glyph_set, scale, x, baseline):
        super().__init__(glyph_set)
        self.scale = scale
        self.dx = x
        self.dy = baseline
        self.contours = []
        self.current = []
        self.d = []

    def _pt(self, pt):
        return (self.dx + pt[0] * self.scale, self.dy - pt[1] * self.scale)

    def _moveTo(self, pt):
        self._close()
        p = self._pt(pt)
        self.current = [p]
        self.d.append(f"M{fmt(p[0])} {fmt(p[1])}")

    def _lineTo(self, pt):
        p = self._pt(pt)
        self.current.append(p)
        self.d.append(f"L{fmt(p[0])} {fmt(p[1])}")

    def _curveToOne(self, p1, p2, p3):
        a, b, c = self._pt(p1), self._pt(p2), self._pt(p3)
        start = self.current[-1]
        steps = 16
        for i in range(1, steps + 1):
            t = i / steps
            u = 1 - t
            self.current.append(
                (
                    u**3 * start[0] + 3 * u * u * t * a[0] + 3 * u * t * t * b[0] + t**3 * c[0],
                    u**3 * start[1] + 3 * u * u * t * a[1] + 3 * u * t * t * b[1] + t**3 * c[1],
                )
            )
        self.d.append(
            f"C{fmt(a[0])} {fmt(a[1])} {fmt(b[0])} {fmt(b[1])} {fmt(c[0])} {fmt(c[1])}"
        )

    def _qCurveToOne(self, p1, p2):
        a, b = self._pt(p1), self._pt(p2)
        start = self.current[-1]
        steps = 12
        for i in range(1, steps + 1):
            t = i / steps
            u = 1 - t
            self.current.append(
                (u * u * start[0] + 2 * u * t * a[0] + t * t * b[0],
                 u * u * start[1] + 2 * u * t * a[1] + t * t * b[1])
            )
        self.d.append(f"Q{fmt(a[0])} {fmt(a[1])} {fmt(b[0])} {fmt(b[1])}")

    def _closePath(self):
        self._close()

    def _close(self):
        if self.current:
            self.contours.append(self.current)
            self.d.append("Z")
            self.current = []

    def finish(self):
        self._close()
        return self.contours, " ".join(self.d)


class Face:
    def __init__(self, path):
        self.font = TTFont(path)
        self.glyphs = self.font.getGlyphSet()
        self.cmap = self.font.getBestCmap()
        self.hmtx = self.font["hmtx"]
        self.cap_height = self.font["OS/2"].sCapHeight / UPM
        self.descender = -self.font["hhea"].descent / UPM

    def advance(self, ch, size):
        name = self.cmap[ord(ch)]
        return self.hmtx[name][0] / UPM * size

    def run(self, text, size, x, baseline, fill):
        """Returns (shapes, width) for a run of text set at `size`."""
        shapes = []
        contours = []
        d = []
        pen_x = x
        for i, ch in enumerate(text):
            name = self.cmap[ord(ch)]
            pen = OutlinePen(self.glyphs, size / UPM, pen_x, baseline)
            self.glyphs[name].draw(pen)
            glyph_contours, glyph_d = pen.finish()
            contours.extend(glyph_contours)
            if glyph_d:
                d.append(glyph_d)
            pen_x += self.advance(ch, size)
            if i < len(text) - 1:
                pen_x += TRACKING * size
        if d:
            shapes.append(Shape(f'<path d="{" ".join(d)}" fill="{fill}"/>', contours, fill))
        return shapes, pen_x - x


# ---------------------------------------------------------------- the mark


def mark(x, y, size, cpp=CPP_LIGHT):
    """The Twin Leg A, drawn on its 120-unit grid, scaled into `size`."""
    s = size / 120.0

    def p(ux, uy):
        return (x + ux * s, y + uy * s)

    return [
        polygon([p(11, 108), p(33, 108), p(58, 22), p(48, 12)], RUST),
        polygon([p(109, 108), p(87, 108), p(62, 22), p(72, 12)], cpp),
        circle(*p(60, 76), 15 * s, ARIL),
        circle(*p(60, 76), 9.5 * s, SEED),
        ellipse(*p(56.5, 72.5), 2.8 * s, 1.8 * s, -35, WHITE, 0.85),
    ]


# ---------------------------------------------------------------- lockups


def side_by_side(bold, regular, mark_size=120.0, pad=16.0, ink=INK_ON_LIGHT, sub=SUB_ON_LIGHT,
                 cpp=CPP_LIGHT):
    """Mark and wordmark on one line, the way the logo is normally used."""
    size = mark_size * 0.4286  # the wordmark is set at 42.86% of the mark's height
    gap = mark_size * 0.19
    cap = bold.cap_height * size
    baseline = pad + mark_size / 2 + cap / 2

    x = pad + mark_size + gap
    ackee, w1 = bold.run("Ackee", size, x, baseline, ink)
    x += w1 + TRACKING * size + regular.advance(" ", size) + TRACKING * size
    engine, w2 = regular.run("Engine", size, x, baseline, sub)

    shapes = mark(pad, pad, mark_size, cpp) + ackee + engine
    width = x + w2 + pad
    height = pad * 2 + mark_size
    return shapes, width, height


def stacked(bold, regular, mark_size=120.0, background=None, ink=INK_ON_SEED, sub=SUB_ON_SEED,
            cpp=CPP_DARK, pad=48.0, radius=16.0):
    """Mark above the wordmark, on a solid background."""
    size = mark_size * 0.3409  # 30/88, the proportion used on the stacked lockup
    gap = mark_size * 0.20
    cap = bold.cap_height * size
    desc = regular.descender * size

    ackee, w1 = bold.run("Ackee", size, 0, 0, ink)
    space = TRACKING * size + regular.advance(" ", size) + TRACKING * size
    _, w2 = regular.run("Engine", size, 0, 0, sub)
    text_width = w1 + space + w2

    content = max(mark_size, text_width)
    width = content + pad * 2
    baseline = pad + mark_size + gap + cap
    height = baseline + desc + pad * 0.82

    x_text = (width - text_width) / 2
    ackee, _ = bold.run("Ackee", size, x_text, baseline, ink)
    engine, _ = regular.run("Engine", size, x_text + w1 + space, baseline, sub)

    shapes = []
    if background:
        shapes.append(rounded_rect(0, 0, width, height, radius, background))
    shapes += mark((width - mark_size) / 2, pad, mark_size, cpp) + ackee + engine
    return shapes, width, height


def icon(size=1024.0):
    """The mark alone on a rounded seed-black tile, for app and file icons."""
    radius = size * 0.18
    inset = size * 0.09
    shapes = [rounded_rect(0, 0, size, size, radius, SEED)]
    shapes += mark(inset, inset, size - inset * 2, CPP_DARK)
    return shapes, size, size


# ---------------------------------------------------------------- SVG out


def write_svg(path, shapes, width, height, title):
    body = "\n  ".join(s.svg for s in shapes)
    svg = (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{fmt(width)}" height="{fmt(height)}" '
        f'viewBox="0 0 {fmt(width)} {fmt(height)}" role="img" aria-label="{title}">\n'
        f"  <title>{title}</title>\n  {body}\n</svg>\n"
    )
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write(svg)
    print("svg ", os.path.relpath(path, OUT), f"{width:.0f}x{height:.0f}")


# ---------------------------------------------------------------- raster out

SUBSAMPLES = 4


def rasterize(shapes, width, height, out_w, out_h):
    """Scanline rasteriser: exact coverage across a row, SUBSAMPLES rows deep."""
    sx = out_w / width
    sy = out_h / height
    buf = array("f", bytes(4 * out_w * out_h * 4))  # premultiplied RGBA

    for shape in shapes:
        edges = []
        min_y = min_x = float("inf")
        max_y = max_x = float("-inf")
        for contour in shape.contours:
            pts = [(x * sx, y * sy) for x, y in contour]
            for i, (x0, y0) in enumerate(pts):
                x1, y1 = pts[(i + 1) % len(pts)]
                if y0 != y1:
                    edges.append((x0, y0, x1, y1))
                min_y, max_y = min(min_y, y0), max(max_y, y0)
                min_x, max_x = min(min_x, x0), max(max_x, x0)
        if not edges:
            continue
        row0 = max(0, int(min_y))
        row1 = min(out_h - 1, int(max_y) + 1)
        col0 = max(0, int(min_x))
        col1 = min(out_w - 1, int(max_x) + 1)
        if row1 < row0 or col1 < col0:
            continue

        r, g, b = shape.rgb
        alpha = shape.opacity
        span = col1 - col0 + 1
        weight = 1.0 / SUBSAMPLES

        for row in range(row0, row1 + 1):
            cov = [0.0] * span
            hit = False
            for k in range(SUBSAMPLES):
                y = row + (k + 0.5) / SUBSAMPLES
                crossings = []
                for x0, y0, x1, y1 in edges:
                    if (y0 <= y < y1) or (y1 <= y < y0):
                        t = (y - y0) / (y1 - y0)
                        crossings.append((x0 + t * (x1 - x0), 1 if y1 > y0 else -1))
                if not crossings:
                    continue
                crossings.sort()
                winding = 0
                start = 0.0
                for x, direction in crossings:
                    if winding == 0:
                        start = x
                    winding += direction
                    if winding == 0 and x > start:
                        hit = True
                        xa = max(start, col0) - col0
                        xb = min(x, col1 + 1.0) - col0
                        if xb <= xa:
                            continue
                        ia, ib = int(xa), int(xb)
                        if ia == ib:
                            cov[ia] += (xb - xa) * weight
                        else:
                            cov[ia] += (ia + 1 - xa) * weight
                            for i in range(ia + 1, ib):
                                cov[i] += weight
                            if ib < span:
                                cov[ib] += (xb - ib) * weight
            if not hit:
                continue
            base = (row * out_w + col0) * 4
            for i in range(span):
                c = cov[i]
                if c <= 0.0:
                    continue
                a = alpha * (c if c < 1.0 else 1.0)
                j = base + i * 4
                inv = 1.0 - a
                buf[j] = r * a + buf[j] * inv
                buf[j + 1] = g * a + buf[j + 1] * inv
                buf[j + 2] = b * a + buf[j + 2] * inv
                buf[j + 3] = a + buf[j + 3] * inv
    return buf


def png_bytes(buf, w, h):
    raw = bytearray()
    for row in range(h):
        raw.append(0)
        base = row * w * 4
        for i in range(w):
            j = base + i * 4
            a = buf[j + 3]
            if a <= 0.0:
                raw += b"\0\0\0\0"
                continue
            inv = 1.0 / a
            raw += bytes(
                (
                    max(0, min(255, int(buf[j] * inv * 255 + 0.5))),
                    max(0, min(255, int(buf[j + 1] * inv * 255 + 0.5))),
                    max(0, min(255, int(buf[j + 2] * inv * 255 + 0.5))),
                    max(0, min(255, int(a * 255 + 0.5))),
                )
            )

    def chunk(tag, data):
        return (
            struct.pack(">I", len(data))
            + tag
            + data
            + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
        )

    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )


def write_png(path, shapes, width, height, out_w=None, out_h=None):
    out_w = out_w or int(round(width))
    out_h = out_h or int(round(out_w * height / width))
    buf = rasterize(shapes, width, height, out_w, out_h)
    data = png_bytes(buf, out_w, out_h)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(data)
    print("png ", os.path.relpath(path, OUT), f"{out_w}x{out_h}", f"{len(data)/1024:.1f} KB")
    return data


def write_ico(path, pngs):
    """A Windows .ico holding PNG-compressed images (Vista and newer)."""
    header = struct.pack("<HHH", 0, 1, len(pngs))
    offset = 6 + 16 * len(pngs)
    entries, blobs = b"", b""
    for size, data in pngs:
        entries += struct.pack(
            "<BBBBHHII", size if size < 256 else 0, size if size < 256 else 0, 0, 0, 1, 32,
            len(data), offset
        )
        blobs += data
        offset += len(data)
    with open(path, "wb") as f:
        f.write(header + entries + blobs)
    print("ico ", os.path.relpath(path, OUT), f"{len(header + entries + blobs)/1024:.1f} KB")


# ---------------------------------------------------------------- run

def main():
    bold = Face(os.path.join(FONTS, "AzeretMono-700.ttf"))
    regular = Face(os.path.join(FONTS, "AzeretMono-400.ttf"))

    brand = os.path.join(OUT, "docs", "branding")
    png_dir = os.path.join(brand, "png")

    # 1. Side by side, for light backgrounds (primary).
    shapes, w, h = side_by_side(bold, regular)
    write_svg(os.path.join(brand, "ackee-engine-logo.svg"), shapes, w, h, "Ackee Engine")
    write_png(os.path.join(png_dir, "ackee-engine-logo.png"), shapes, w, h, out_w=880)
    write_png(os.path.join(png_dir, "ackee-engine-logo@2x.png"), shapes, w, h, out_w=1760)

    # The book can only use files under its own src directory.
    book_images = os.path.join(OUT, "docs", "book", "src", "images")
    write_svg(os.path.join(book_images, "ackee-engine-logo.svg"), shapes, w, h, "Ackee Engine")

    # 2. Stacked on seed black (primary).
    shapes, w, h = stacked(bold, regular, background=SEED)
    write_svg(os.path.join(brand, "ackee-engine-logo-dark.svg"), shapes, w, h,
              "Ackee Engine")
    write_svg(os.path.join(book_images, "ackee-engine-logo-dark.svg"), shapes, w, h,
              "Ackee Engine")
    write_png(os.path.join(png_dir, "ackee-engine-logo-dark.png"), shapes, w, h, out_w=560)
    write_png(os.path.join(png_dir, "ackee-engine-logo-dark@2x.png"), shapes, w, h, out_w=1120)

    # 3. Stacked on aril yellow (secondary).
    shapes, w, h = stacked(bold, regular, background=ARIL, ink=INK_ON_ARIL, sub=SUB_ON_ARIL,
                           cpp=CPP_LIGHT)
    write_svg(os.path.join(brand, "ackee-engine-logo-aril.svg"), shapes, w, h, "Ackee Engine")
    write_png(os.path.join(png_dir, "ackee-engine-logo-aril.png"), shapes, w, h, out_w=560)

    # The mark on its own.
    write_svg(os.path.join(brand, "ackee-engine-mark.svg"), mark(0, 0, 120), 120, 120,
              "Ackee Engine mark")
    write_svg(os.path.join(brand, "ackee-engine-mark-dark.svg"), mark(0, 0, 120, CPP_DARK),
              120, 120, "Ackee Engine mark")

    # The app icon: the mark on a rounded seed-black tile.
    shapes, w, h = icon()
    write_svg(os.path.join(brand, "ackee-engine-icon.svg"), shapes, w, h, "Ackee Engine")
    ico_sizes = (16, 32, 48, 64, 128, 256)
    icons = {}
    for size in (16, 32, 48, 64, 128, 256, 512, 1024):
        icons[size] = write_png(
            os.path.join(png_dir, f"ackee-engine-icon-{size}.png"), shapes, w, h, out_w=size
        )
    write_ico(os.path.join(brand, "ackee-engine.ico"), [(s, icons[s]) for s in ico_sizes])

    # The window icon of the editor and the launcher lives with the crate that loads it.
    editor = os.path.join(OUT, "crates", "ackee_ui_kit", "icons")
    os.makedirs(editor, exist_ok=True)
    with open(os.path.join(editor, "window-icon-64.png"), "wb") as f:
        f.write(icons[64])
    print("png ", os.path.relpath(os.path.join(editor, "window-icon-64.png"), OUT), "64x64")

    # The book's favicon.
    theme = os.path.join(OUT, "docs", "book", "theme")
    os.makedirs(theme, exist_ok=True)
    write_svg(os.path.join(theme, "favicon.svg"), shapes, w, h, "Ackee Engine")
    with open(os.path.join(theme, "favicon.png"), "wb") as f:
        f.write(icons[32])
    print("png ", os.path.relpath(os.path.join(theme, "favicon.png"), OUT), "32x32")


if __name__ == "__main__":
    main()
