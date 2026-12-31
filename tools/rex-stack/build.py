"""Build a private-use font for the macOS tab label experiment."""
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen

# Each octal digit describes one row of a three-pixel-wide numeral.
DIGITS = [
    "75557", "26227", "71747", "71717", "55711",
    "74717", "74757", "71122", "75757", "75717", "00000",
]
BASE = 0x10F000
WIDTH = 446
glyphs = {".notdef": TTGlyphPen(None).glyph()}
metrics = {".notdef": (WIDTH, 0)}
cmap = {}


def draw(pen, digit, y):
    for row, bits in enumerate(DIGITS[digit]):
        for column in range(3):
            if int(bits) & (4 >> column):
                x = 55 + column * 112
                bottom = y + (4 - row) * 74
                pen.moveTo((x, bottom))
                pen.lineTo((x, bottom + 74))
                pen.lineTo((x + 112, bottom + 74))
                pen.lineTo((x + 112, bottom))
                pen.closePath()


# 10 means blank in either position. Skip the final all-blank pair.
for i in range(120):
    name = f"pair{i}"
    pen = TTGlyphPen(None)
    draw(pen, i // 11, 405)
    draw(pen, i % 11, -145)
    # A zero-area line anchors the empty row without painting a pixel.
    if i % 11 == 10 or i // 11 == 10:
        edge = -145 if i % 11 == 10 else 775
        pen.moveTo((220, edge))
        pen.lineTo((221, edge))
        pen.closePath()
    glyphs[name] = pen.glyph()
    metrics[name] = (WIDTH, 55)
    cmap[BASE + i] = name

fb = FontBuilder(1000, isTTF=True)
fb.setupGlyphOrder(list(glyphs))
fb.setupCharacterMap(cmap)
fb.setupGlyf(glyphs)
fb.setupHorizontalMetrics(metrics)
fb.setupHorizontalHeader(ascent=850, descent=-200)
fb.setupNameTable(dict(familyName="Rex Stack", styleName="Regular",
                       psName="RexStack-Regular", fullName="Rex Stack Regular"))
fb.setupOS2(sTypoAscender=850, sTypoDescender=-200, usWinAscent=850, usWinDescent=200)
fb.font["head"].fontRevision = 1.3
fb.setupPost()
fb.save("RexStack.ttf")
