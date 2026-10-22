"""Writes AckeeRtlTest.ttf, the font the right-to-left text tests draw with (Phase 59d).

The engine ships no Hebrew or Arabic font, and a free one is several hundred kilobytes, so the
tests use this one: made here, from nothing, by fontTools. Its glyphs are plain shapes, not
letters, made to be told apart in a picture:

- Latin capitals A, B, C and digits 1, 2, 3, for mixed runs;
- the Hebrew letters alef to tav, each a frame with its own count of bars, so their order
  shows;
- five Arabic letters (alef, beh, lam, meem, seen) with isolated, initial, medial and final
  forms that reach the glyph's edges where they join, and a lam-alef ligature, behind the
  `init`, `medi`, `fina` and `rlig` features a shaper applies.

It is the engine's own and carries the repository's licence. Run it with fontTools 4 to write
the font beside this file: `python make_rtl_test_font.py`.
"""

from pathlib import Path

from fontTools.feaLib.builder import addOpenTypeFeaturesFromString
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen

UPEM = 1000
ASCENT = 800
DESCENT = -200


def rect(pen, x0, y0, x1, y1):
    pen.moveTo((x0, y0))
    pen.lineTo((x0, y1))
    pen.lineTo((x1, y1))
    pen.lineTo((x1, y0))
    pen.closePath()


def glyph(draw):
    pen = TTGlyphPen(None)
    draw(pen)
    return pen.glyph()


def empty():
    return TTGlyphPen(None).glyph()


glyphs = {".notdef": glyph(lambda p: rect(p, 50, 0, 450, 700)), "space": empty()}
advances = {".notdef": 500, "space": 300}
cmap = {0x20: "space"}

# Latin capitals and digits: a block with a count of notches.
for index, (name, code) in enumerate(
    [("A", 0x41), ("B", 0x42), ("C", 0x43), ("one", 0x31), ("two", 0x32), ("three", 0x33)]
):
    def draw(pen, n=index + 1):
        rect(pen, 60, 0, 120, 700)
        for k in range(n):
            rect(pen, 120, 80 + k * 100, 420, 120 + k * 100)

    glyphs[name] = glyph(draw)
    advances[name] = 500
    cmap[code] = name

# Hebrew alef..tav (U+05D0 to U+05EA): a frame with as many bars as its place, mod 6.
for code in range(0x05D0, 0x05EB):
    name = f"uni{code:04X}"
    n = (code - 0x05D0) % 6 + 1

    def draw(pen, n=n):
        rect(pen, 40, 0, 460, 60)
        rect(pen, 40, 640, 460, 700)
        for k in range(n):
            x = 60 + k * 64
            rect(pen, x, 60, x + 30, 640)

    glyphs[name] = glyph(draw)
    advances[name] = 500
    cmap[code] = name

# Arabic: a body for each letter (its count of teeth tells them apart) and a joining stroke on
# the baseline that reaches the right edge when it joins the letter before (the final and
# medial forms; Arabic runs right to left) and the left edge when it joins the one after (the
# initial and medial forms).
ARABIC = [("alef", 0x0627, False), ("beh", 0x0628, True), ("lam", 0x0644, True),
          ("meem", 0x0645, True), ("seen", 0x0633, True)]
for place, (name, code, dual) in enumerate(ARABIC):
    teeth = place + 1
    forms = ["isol", "fina"] + (["init", "medi"] if dual else [])
    for form in forms:
        joins_right = form in ("fina", "medi")
        joins_left = form in ("init", "medi")

        def draw(pen, teeth=teeth, joins_right=joins_right, joins_left=joins_left):
            for k in range(teeth):
                x = 140 + k * 70
                rect(pen, x, 100, x + 40, 300 + 60 * k)
            left = 0 if joins_left else 120
            right = 500 if joins_right else 120 + teeth * 70
            rect(pen, left, 100, max(right, left + 40), 160)

        glyph_name = f"{name}.{form}"
        glyphs[glyph_name] = glyph(draw)
        advances[glyph_name] = 500
    cmap[code] = f"{name}.isol"

# Lam-alef, the ligature every Arabic font has: one wide glyph in place of two.
for form, joins_right in (("isol", False), ("fina", True)):
    def draw(pen, joins_right=joins_right):
        rect(pen, 120, 100, 160, 700)
        rect(pen, 360, 100, 400, 700)
        rect(pen, 120, 100, 400, 160)
        if joins_right:
            rect(pen, 400, 100, 600, 160)

    glyphs[f"lam_alef.{form}"] = glyph(draw)
    advances[f"lam_alef.{form}"] = 600

order = list(glyphs)
builder = FontBuilder(UPEM, isTTF=True)
builder.setupGlyphOrder(order)
builder.setupCharacterMap(cmap)
builder.setupGlyf(glyphs)
metrics = {}
for name in order:
    bounds = glyphs[name]
    bounds.recalcBounds(builder.font["glyf"])
    metrics[name] = (advances[name], getattr(bounds, "xMin", 0))
builder.setupHorizontalMetrics(metrics)
builder.setupHorizontalHeader(ascent=ASCENT, descent=DESCENT)
builder.setupNameTable({"familyName": "Ackee RTL Test", "styleName": "Regular"})
builder.setupOS2(sTypoAscender=ASCENT, sTypoDescender=DESCENT, usWinAscent=ASCENT,
                 usWinDescent=-DESCENT)
builder.setupPost()

dual = " ".join(name for name, _, d in ARABIC if d)
features = f"""
languagesystem DFLT dflt;
languagesystem arab dflt;
languagesystem hebr dflt;

feature init {{
    script arab;
{chr(10).join(f"    sub {n}.isol by {n}.init;" for n, _, d in ARABIC if d)}
}} init;

feature medi {{
    script arab;
{chr(10).join(f"    sub {n}.isol by {n}.medi;" for n, _, d in ARABIC if d)}
}} medi;

feature fina {{
    script arab;
{chr(10).join(f"    sub {n}.isol by {n}.fina;" for n, _, _ in ARABIC)}
}} fina;

feature rlig {{
    script arab;
    sub lam.init alef.fina by lam_alef.isol;
    sub lam.medi alef.fina by lam_alef.fina;
}} rlig;
"""
addOpenTypeFeaturesFromString(builder.font, features)
out = Path(__file__).with_name("AckeeRtlTest.ttf")
builder.save(out)
print(f"wrote {out} ({out.stat().st_size} bytes, {len(order)} glyphs; dual-joining: {dual})")
