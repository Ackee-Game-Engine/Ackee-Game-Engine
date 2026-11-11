"""Cuts the Noto fonts Phase 70's reference images draw with down to the characters they draw.

Every font here is SIL Open Font License 1.1 (see the *-OFL.txt beside each). The subsets are
Modified Versions under that licence, renamed so that they are never mistaken for the fonts
themselves: each keeps every character of `../text/every_script.txt` that the font has
(outside ASCII, which Hack draws), with all of its OpenType layout features so that rustybuzz
shapes them as it would the whole font, and no hinting.

    python -I make_script_subsets.py <directory of the downloaded fonts>

The fonts were downloaded on 2026-10-26 from:

- https://github.com/notofonts/noto-cjk (Sans/SubsetOTF/{JP,SC,TC,KR}/NotoSans*-Regular.otf)
- https://github.com/google/fonts (ofl/notosans{devanagari,bengali,thai,arabic}), variable
  fonts instanced here at weight 400 and width 100.

Needs fontTools (`pip install fonttools`).
"""

import os
import sys
import unicodedata

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

HERE = os.path.dirname(os.path.abspath(__file__))
TEXT = os.path.join(HERE, "..", "text", "every_script.txt")

# (downloaded file, subset written here, instanced from a variable font)
FONTS = [
    ("NotoSansJP-Regular.otf", "NotoSansJP-subset.otf", False),
    ("NotoSansSC-Regular.otf", "NotoSansSC-menus-subset.otf", False),
    ("NotoSansTC-Regular.otf", "NotoSansTC-subset.otf", False),
    ("NotoSansKR-Regular.otf", "NotoSansKR-subset.otf", False),
    ("NotoSansDevanagari.ttf", "NotoSansDevanagari-subset.ttf", True),
    ("NotoSansBengali.ttf", "NotoSansBengali-subset.ttf", True),
    ("NotoSansThai.ttf", "NotoSansThai-subset.ttf", True),
    ("NotoSansArabic.ttf", "NotoSansArabic-subset.ttf", True),
]


def main():
    source = sys.argv[1]
    text = open(TEXT, encoding="utf-8").read()
    # Outside ASCII, with what each character decomposes into (a shaper splits Bengali's
    # two-part vowels and Thai's sara am, and needs their halves), and the dotted circle a
    # shaper puts under a mark with nothing to sit on.
    wanted = {ord(c) for c in text if ord(c) > 0x7E} | {0x25CC}
    for c in list(wanted):
        parts = unicodedata.decomposition(chr(c)).split()
        wanted |= {int(part, 16) for part in parts if not part.startswith("<")}
    wanted = sorted(wanted)
    for name, out, variable in FONTS:
        font = TTFont(os.path.join(source, name))
        if variable:
            font = instancer.instantiateVariableFont(font, {"wght": 400, "wdth": 100})
        cmap = font.getBestCmap()
        has = [c for c in wanted if c in cmap]
        options = subset.Options()
        options.layout_features = ["*"]
        options.hinting = False
        options.notdef_outline = True
        options.name_IDs = ["*"]
        options.name_languages = ["*"]
        options.drop_tables += ["DSIG"]
        subsetter = subset.Subsetter(options)
        subsetter.populate(unicodes=has)
        subsetter.subset(font)
        path = os.path.join(HERE, out)
        font.save(path)
        print(f"{out}: {len(has)} characters, {os.path.getsize(path)} bytes")


if __name__ == "__main__":
    main()
